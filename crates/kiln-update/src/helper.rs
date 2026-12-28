//! The helper: moves the app to a new build once it has quit, and back if the
//! new build doesn't come up. It is a copy of the old build's program (on macOS,
//! of its whole bundle), started by the old build, that outlives it.

use crate::data_copy::DataCopy;
use crate::disk::{copy_all, exchange, remove_all};
use crate::updates_folder::{FailedUpdate, UpdatesFolder};
use kiln_core::single::InstanceLock;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Makes the program the helper; the [`Move`] follows, as JSON
pub(crate) const ARGUMENT: &str = "--kiln-update-helper";
/// Set for the new build the helper opens: it is to say when it is up
pub(crate) const OPENED_BY_HELPER: &str = "KILN_UPDATE_OPENED_BY_HELPER";
/// The helper's one line to the app: the app can quit now
const WAITING: &str = "waiting";

/// What the helper has to do
#[derive(Serialize, Deserialize)]
pub(crate) struct Move {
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
    let mut helper = Command::new(program)
        .arg(ARGUMENT)
        .arg(serde_json::to_string(to_do)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // So what ends the app (Ctrl-C in a terminal) doesn't end it too
        .process_group(0)
        .spawn()?;
    // Its input closes when this process ends, however that happens, and must
    // not before
    std::mem::forget(helper.stdin.take());
    let mut answer = String::new();
    BufReader::new(helper.stdout.take().expect("piped")).read_line(&mut answer)?;
    if answer.trim() != WAITING {
        let _ = helper.wait();
        return Err(io::Error::other("the helper that installs the update did not start"));
    }
    Ok(helper)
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
    let Err(failure) = move_to_new_build(&to_do, &updates) else {
        updates.log(&format!("build {} is up", to_do.new_build));
        // Before the lock goes: should this start a second copy, that one exits at once
        if cfg!(target_os = "macos") {
            open_like_a_user(&to_do, &[]);
        }
        return;
    };
    updates.log(&format!("build {} was not installed: {}", to_do.new_build, failure.reason));
    let mut record = updates.read_record();
    if failure.is_the_builds {
        record.failed_builds.push(to_do.new_build);
        record.ready = None;
    }
    record.unshown_failure =
        Some(FailedUpdate { build: to_do.new_build, version: to_do.new_version.clone(), reason: failure.reason });
    updates.write_record(&record);
    // Else the app would take it that the helper is still at work, and quit
    drop(lock);
    // `-n`: macOS may not have noticed yet that the new build has ended
    if cfg!(target_os = "macos") && open_like_a_user(&to_do, &["-n"]) {
        return;
    }
    if let Err(err) = app_command(&to_do).spawn() {
        updates.log(&format!("cannot open the app: {err}"));
    }
}

struct Failure {
    reason: String,
    /// The new build is at fault, not this machine: it isn't offered again
    is_the_builds: bool,
}

/// When this fails, the old build is installed, with its data
fn move_to_new_build(to_do: &Move, updates: &UpdatesFolder) -> Result<(), Failure> {
    let machines_failure = |reason: String| Failure { reason, is_the_builds: false };
    let standby = updates.standby().join(to_do.installed.file_name().unwrap_or_default());
    let data = if to_do.changes_data { copy_data(to_do, updates).map_err(machines_failure)? } else { None };
    let _ = remove_all(&updates.build_that_is_up());
    if let Err(err) = exchange(&to_do.installed, &standby) {
        discard(data);
        return Err(machines_failure(format!("the app's folder could not be replaced: {err}")));
    }
    let Err(mut reason) = open_new_build(to_do, updates) else {
        discard(data);
        return Ok(());
    };
    // The data first: cut short between the two, the new build finds data it
    // can bring up to date, where the old one might find data too new for it
    if let Some(Err(err)) = data.map(DataCopy::put_back) {
        reason = format!("{reason}; {err}");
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
fn open_new_build(to_do: &Move, updates: &UpdatesFolder) -> Result<(), String> {
    let mut app = app_command(to_do)
        .env(OPENED_BY_HELPER, "1")
        .spawn()
        .map_err(|err| format!("it could not be opened: {err}"))?;
    let give_up = Instant::now() + to_do.start_limit;
    let reason = loop {
        // Before the other two: it may have come up and quit since the last look
        let ended = app.try_wait().map_err(|err| err.to_string())?;
        if let Some(build) = read_build(&updates.build_that_is_up()) {
            if build == to_do.new_build {
                return Ok(());
            }
            break format!("it says it is build {build}");
        }
        if let Some(status) = ended {
            break format!("it ended before it was up ({status})");
        }
        if Instant::now() >= give_up {
            break format!("it was not up after {} seconds", to_do.start_limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // With the processes it started, which may have the data open too.
    // SAFETY: only sends a signal, to the group `app_command` gave it
    unsafe { libc::kill(-(app.id() as libc::pid_t), libc::SIGKILL) };
    let _ = app.wait();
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

/// Wait for this process's input to close, which it does when the app ends
fn app_quits_within(limit: Duration) -> bool {
    let (quit, app_quit) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = io::stdin().read_to_end(&mut Vec::new());
        let _ = quit.send(());
    });
    app_quit.recv_timeout(limit).is_ok()
}
