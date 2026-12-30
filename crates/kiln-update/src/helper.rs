//! The helper: moves the app to a new build once it has quit, and back if the
//! new build doesn't come up. It is a copy of the program that starts it, which
//! it outlives: the old build (on macOS, its whole bundle), or another program
//! that manages the app.

use crate::data_copy::DataCopy;
use crate::disk::{copy_all, exchange, remove_all};
use crate::processes;
use crate::updates_folder::{FailedUpdate, UpdatesFolder};
use kiln_core::single::InstanceLock;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// Makes the program the helper; the [`Move`] follows, as JSON
pub(crate) const ARGUMENT: &str = "--kiln-update-helper";
/// Set for the new build the helper opens: it is to say when it is up
pub(crate) const OPENED_BY_HELPER: &str = "KILN_UPDATE_OPENED_BY_HELPER";
/// The helper's first line to who started it: the app can quit now
const WAITING: &str = "waiting";

/// What the helper has to do
#[derive(Serialize, Deserialize)]
pub(crate) struct Move {
    pub started_by: StartedBy,
    pub installed: PathBuf,
    /// The app's program, within its folder
    pub program: PathBuf,
    pub new_build: u64,
    pub new_version: String,
    /// The new build changes the shape of the data
    pub changes_data: bool,
    pub data_paths: Vec<PathBuf>,
    /// For the app to quit
    pub quit_limit: Duration,
    /// For the new build to be up
    pub start_limit: Duration,
}

impl Move {
    fn is_bundle(&self) -> bool {
        is_bundle(&self.installed)
    }
}

/// Is it an app to macOS, or a folder with a program?
pub(crate) fn is_bundle(folder: &Path) -> bool {
    folder.extension().is_some_and(|extension| extension == "app")
}

/// Who started the helper
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum StartedBy {
    /// The app itself, which quits and is opened again
    App,
    /// Another program, once it saw to it that the app is closed
    OtherProgram {
        /// Open the new build and see that it comes up
        open: bool,
    },
}

/// Start the helper, from the app. It goes to work when this process ends.
pub(crate) fn start(to_do: &Move) -> io::Result<Child> {
    let updates = UpdatesFolder::beside(&to_do.installed);
    // One of its own: nothing in the folder being exchanged should be running
    remove_all(&updates.helper())?;
    fs::create_dir_all(updates.helper())?;
    let program = if cfg!(target_os = "macos") {
        // With its bundle: macOS ends a program that a certificate signed as
        // part of one when it isn't there. A clone, so it takes no space.
        let bundle = updates.helper().join(to_do.installed.file_name().unwrap_or_default());
        copy_all(&to_do.installed, &bundle)?;
        // Else it could not be removed when the installed one can't be written
        fs::set_permissions(&bundle, fs::Permissions::from_mode(0o755))?;
        bundle.join(&to_do.program)
    } else {
        let program = updates.helper().join(to_do.program.file_name().unwrap_or_default());
        fs::copy(to_do.installed.join(&to_do.program), &program)?;
        program
    };
    let (mut helper, _) = spawn(&program, to_do)?;
    // Its input closes when this process ends, however that happens, and must
    // not before
    std::mem::forget(helper.stdin.take());
    Ok(helper)
}

/// Start the helper from another program than the app, once the app is
/// closed, and wait until it is done: whether the app was moved, or why not.
/// It finishes also when this process ends before.
pub(crate) fn run_from_other_program(to_do: &Move) -> io::Result<Result<(), String>> {
    let updates = UpdatesFolder::beside(&to_do.installed);
    if updates.helper_is_at_work() {
        return Err(io::Error::other("the app is being updated already"));
    }
    remove_all(&updates.helper())?;
    fs::create_dir_all(updates.helper())?;
    // A copy here too: this program may be what is moved to a new build
    let this_program = std::env::current_exe()?.canonicalize()?;
    let program = updates.helper().join(this_program.file_name().unwrap_or_default());
    fs::copy(this_program, &program)?;
    let (mut helper, mut answers) = spawn(&program, to_do)?;
    drop(helper.stdin.take());
    let mut outcome = String::new();
    answers.read_line(&mut outcome)?;
    let _ = helper.wait();
    let _ = remove_all(&updates.helper());
    serde_json::from_str(&outcome).map_err(|_| io::Error::other("the helper that installs the update was ended"))
}

/// Start `program` as the helper; it is waiting for its input to close when
/// this returns
fn spawn(program: &Path, to_do: &Move) -> io::Result<(Child, BufReader<ChildStdout>)> {
    let mut helper = Command::new(program);
    if to_do.started_by != StartedBy::App {
        // A terminal that may be gone before the app is
        helper.stderr(Stdio::null());
    }
    let mut helper = helper
        .arg(ARGUMENT)
        .arg(serde_json::to_string(to_do)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // So what ends the app (Ctrl-C in a terminal) doesn't end it too
        .process_group(0)
        .spawn()?;
    let mut answers = BufReader::new(helper.stdout.take().expect("piped"));
    let mut answer = String::new();
    answers.read_line(&mut answer)?;
    if answer.trim() != WAITING {
        let _ = helper.wait();
        return Err(io::Error::other("the helper that installs the update did not start"));
    }
    Ok((helper, answers))
}

/// The helper's whole life
pub(crate) fn run(to_do: &OsStr) {
    let Ok(to_do) = serde_json::from_slice::<Move>(to_do.as_encoded_bytes()) else {
        return;
    };
    let updates = UpdatesFolder::beside(&to_do.installed);
    let Ok(lock) = InstanceLock::acquire(&updates.helper_lock()) else {
        return;
    };
    let _ = writeln!(io::stdout(), "{WAITING}");
    if !app_quits_within(to_do.quit_limit) {
        updates.log("the app didn't quit: nothing was changed");
        return;
    }
    updates.log(&format!("moving to build {}", to_do.new_build));
    let result = move_to_new_build(&to_do, &updates);
    match &result {
        Ok(new_build) => {
            updates.log(&format!("build {} is installed", to_do.new_build));
            // Before the lock goes: should this start a second copy, that one exits at once
            let is_open = *new_build == NewBuild::Open;
            if is_open && to_do.started_by == StartedBy::App && cfg!(target_os = "macos") {
                open_like_a_user(&to_do, &[]);
            }
        }
        Err(failure) => record_failure(failure, &to_do, &updates),
    }
    // Else the app would take it that the helper is still at work, and quit
    drop(lock);
    if matches!(result, Err(_) | Ok(NewBuild::EndedAfterAll)) {
        reopen(&to_do, &updates);
    }
    if to_do.started_by != StartedBy::App {
        let outcome = result.map(|_| ()).map_err(|failure| failure.reason);
        let _ = writeln!(io::stdout(), "{}", serde_json::json!(outcome));
    }
}

fn record_failure(failure: &Failure, to_do: &Move, updates: &UpdatesFolder) {
    updates.log(&format!("build {} was not installed: {}", to_do.new_build, failure.reason));
    let mut record = updates.read_record();
    if failure.is_the_builds {
        record.failed_builds.push(to_do.new_build);
        record.ready = None;
    }
    // Another program tells the user itself
    if to_do.started_by == StartedBy::App {
        record.unshown_failure = Some(FailedUpdate {
            build: to_do.new_build,
            version: to_do.new_version.clone(),
            reason: failure.reason.clone(),
        });
    }
    updates.write_record(&record);
}

/// Open the build that is installed now, after the new one was ended
fn reopen(to_do: &Move, updates: &UpdatesFolder) {
    // `-n`: macOS may not have noticed yet that the new build has ended
    let reopened = match to_do.started_by {
        StartedBy::App if cfg!(target_os = "macos") => open_like_a_user(to_do, &["-n"]),
        StartedBy::App => false,
        StartedBy::OtherProgram { open } => {
            // It runs already if that is why nothing was changed
            if !open || !to_do.is_bundle() || !processes::running_from(&to_do.installed).is_empty() {
                return;
            }
            open_from_other_program(to_do, &[]).status().is_ok_and(|status| status.success())
        }
    };
    if reopened {
        return;
    }
    if let Err(err) = app_command(to_do).spawn() {
        updates.log(&format!("cannot open the app: {err}"));
    }
}

/// What became of a new build that is there to stay
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewBuild {
    Open,
    /// It said that it was up just as its time ran out, and was ended
    EndedAfterAll,
    /// It wasn't to be opened
    Closed,
}

struct Failure {
    reason: String,
    /// The new build is at fault, not this machine: it isn't offered again
    is_the_builds: bool,
}

/// When this fails, the old build is installed, with its data
fn move_to_new_build(to_do: &Move, updates: &UpdatesFolder) -> Result<NewBuild, Failure> {
    let machines_failure = |reason: String| Failure { reason, is_the_builds: false };
    let see_that_it_is_closed = || {
        // The app itself has just ended, and exits at once if it is opened while the helper is at
        // work. Anything but a bundle may be the very program that asked for this.
        let may_be_open = to_do.started_by != StartedBy::App && to_do.is_bundle();
        if may_be_open && !processes::running_from(&to_do.installed).is_empty() {
            return Err(machines_failure("the app was opened again".into()));
        }
        Ok(())
    };
    see_that_it_is_closed()?;
    if to_do.started_by != StartedBy::App {
        // As the app does when it is opened: the copy of the data is about to be replaced
        let _ = crate::finish_putting_data_back(updates);
    }
    let standby = updates.standby().join(to_do.installed.file_name().unwrap_or_default());
    let data = if to_do.changes_data { copy_data(to_do, updates).map_err(machines_failure)? } else { None };
    let _ = remove_all(&updates.build_that_is_up());
    // Copying may have taken long enough for somebody to open it
    if let Err(failure) = see_that_it_is_closed() {
        discard(data);
        return Err(failure);
    }
    let put_in_place = match fs::symlink_metadata(&to_do.installed) {
        // A first install
        Err(err) if err.kind() == io::ErrorKind::NotFound => fs::rename(&standby, &to_do.installed),
        _ => exchange(&to_do.installed, &standby),
    };
    if let Err(err) = put_in_place {
        discard(data);
        return Err(machines_failure(format!("the app's folder could not be replaced: {err}")));
    }
    if to_do.started_by == (StartedBy::OtherProgram { open: false }) {
        // The copy of the data stays until the new build has come up
        discard(data.filter(DataCopy::is_empty));
        settle(updates);
        return Ok(NewBuild::Closed);
    }
    let mut reason = match open_new_build(to_do, updates) {
        Ok(new_build) => {
            discard(data);
            return Ok(new_build);
        }
        Err(reason) => reason,
    };
    // The data first: cut short between the two, the new build finds data it
    // can bring up to date, where the old one might find data too new for it
    match data.map(DataCopy::put_back) {
        Some(Ok(Some(replaced))) => reason = format!("{reason}; the data as it left it is in {}", replaced.display()),
        Some(Err(err)) => reason = format!("{reason}; {err}"),
        Some(Ok(None)) | None => {}
    }
    match exchange(&to_do.installed, &standby) {
        Ok(()) => {
            let _ = remove_all(&updates.standby());
        }
        // `standby` stays: the old build is in it
        Err(err) => reason = format!("{reason}; the old build could not be put back: {err}"),
    }
    Err(Failure { reason, is_the_builds: true })
}

/// What a new build does itself once it is up
fn settle(updates: &UpdatesFolder) {
    if let Err(err) = updates.keep_replaced_app() {
        updates.log(&format!("the build before this one was not kept: {err}"));
    }
    let mut record = updates.read_record();
    record.ready = None;
    updates.write_record(&record);
}

fn discard(data: Option<DataCopy>) {
    if let Some(data) = data {
        data.discard();
    }
}

/// `None` when there isn't room. The update goes on: a migration that fails
/// undoes itself, so the copy only covers one that works in a build that doesn't.
fn copy_data(to_do: &Move, updates: &UpdatesFolder) -> Result<Option<DataCopy>, String> {
    match DataCopy::make(&to_do.data_paths, updates.data_copy()) {
        Ok(copy) => Ok(Some(copy)),
        Err(err) if err.kind() == io::ErrorKind::StorageFull => {
            updates.log("no room to copy the data: going on without a copy");
            Ok(None)
        }
        Err(err) => Err(format!("the data could not be copied: {err}")),
    }
}

/// Open the new build and wait until it is up. When it isn't, it has ended.
fn open_new_build(to_do: &Move, updates: &UpdatesFolder) -> Result<NewBuild, String> {
    let through_macos = to_do.started_by != StartedBy::App && to_do.is_bundle();
    let mut command = if through_macos {
        // `open` then ends when the app does
        open_from_other_program(to_do, &["-W"])
    } else {
        app_command(to_do)
    };
    let mut app = command.env(OPENED_BY_HELPER, "1").spawn().map_err(|err| format!("it could not be opened: {err}"))?;
    let started = Instant::now();
    let reason = loop {
        // Before the other two: it may have come up and quit since the last look
        let ended = app.try_wait().map_err(|err| err.to_string())?;
        match read_build(&updates.build_that_is_up()) {
            Some(build) if build == to_do.new_build => {
                if through_macos {
                    // Only `open`, which would wait for as long as the app runs
                    let _ = app.kill();
                    let _ = app.wait();
                }
                return Ok(NewBuild::Open);
            }
            Some(build) => break format!("it says it is build {build}"),
            None => {}
        }
        if let Some(status) = ended {
            break if through_macos {
                "it ended before it was up".into()
            } else {
                format!("it ended before it was up ({status})")
            };
        }
        if started.elapsed() >= to_do.start_limit {
            break format!("it was not up after {} seconds", to_do.start_limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // With the processes it started, which may have the data open too.
    // SAFETY: only sends a signal, to the group it was started in
    unsafe { libc::kill(-(app.id() as libc::pid_t), libc::SIGKILL) };
    let _ = app.wait();
    if through_macos {
        processes::end_all_from(&to_do.installed);
    }
    // It may have said so since the last look, and then counts on it: it may have deleted the
    // build before it already
    if read_build(&updates.build_that_is_up()) == Some(to_do.new_build) {
        return Ok(NewBuild::EndedAfterAll);
    }
    Err(reason)
}

fn read_build(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.parse().ok()
}

fn app_command(to_do: &Move) -> Command {
    let mut command = Command::new(to_do.installed.join(&to_do.program));
    command.stdin(Stdio::null()).stdout(Stdio::null()).process_group(0);
    command
}

/// Have macOS open the app: whether it did. It brings the app to the front,
/// the copy that is running if there is one; one that a background process
/// like this starts by itself stays behind the other windows.
fn open_like_a_user(to_do: &Move, options: &[&str]) -> bool {
    let mut open = Command::new("/usr/bin/open");
    open.args(options).arg(&to_do.installed).stdin(Stdio::null()).stdout(Stdio::null());
    open.status().is_ok_and(|status| status.success())
}

/// The command by which macOS opens the app for another program: in the
/// background and as a click in the Dock does, so with nothing of the
/// terminal's environment, and answering for its own permissions
fn open_from_other_program(to_do: &Move, options: &[&str]) -> Command {
    let mut open = Command::new("/usr/bin/open");
    open.env_clear().args(["-n", "-g"]).args(options).arg(&to_do.installed);
    open.stdin(Stdio::null()).stdout(Stdio::null()).process_group(0);
    open
}

/// Wait for this process's input to close, which it does when the app ends
fn app_quits_within(limit: Duration) -> bool {
    let (quit, app_quit) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = io::stdin().read_to_end(&mut Vec::new());
        let _ = quit.send(());
    });
    app_quit.recv_timeout(limit).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file that says so is a pipe here: each look at it waits for what this test answers
    #[test]
    fn a_build_that_is_up_in_the_last_moment_counts() {
        for (last_word, outcome) in [("2", Ok(NewBuild::EndedAfterAll)), ("", Err("it was not up after 0 seconds".into()))] {
            let dir = tempfile::tempdir().unwrap();
            let to_do = Move {
                started_by: StartedBy::App,
                installed: dir.path().join("notes"),
                program: "notes".into(),
                new_build: 2,
                new_version: "0.2".into(),
                changes_data: false,
                data_paths: vec![],
                quit_limit: Duration::ZERO,
                start_limit: Duration::ZERO,
            };
            fs::create_dir(&to_do.installed).unwrap();
            let (program, started) = (to_do.installed.join("notes"), dir.path().join("process"));
            let script = format!("#!/bin/sh\necho $$ >'{0}-'; mv '{0}-' '{0}'\nexec sleep 60\n", started.display());
            fs::write(&program, script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let updates = UpdatesFolder::beside(&to_do.installed);
            fs::create_dir(&updates.0).unwrap();
            let pipe = updates.build_that_is_up();
            assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());

            let answers = std::thread::spawn(move || {
                let wait_until = |done: &dyn Fn() -> bool| {
                    let started = Instant::now();
                    while !done() {
                        assert!(started.elapsed() < Duration::from_secs(20), "it takes too long");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                };
                wait_until(&|| started.exists());
                let process: i32 = fs::read_to_string(&started).unwrap().trim().parse().unwrap();
                fs::write(&pipe, "").unwrap();
                // SAFETY: signal 0 only asks whether the process is there
                wait_until(&|| unsafe { libc::kill(process, 0) } != 0);
                fs::write(&pipe, last_word).unwrap();
            });
            assert_eq!(open_new_build(&to_do, &updates), outcome);
            answers.join().unwrap();
        }
    }
}
