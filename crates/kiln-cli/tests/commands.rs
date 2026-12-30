//! `kiln` as people run it, on real processes: a registry in a folder, and
//! `kiln-update-test-app` in folders of the test's own.
#![cfg(target_os = "macos")]

use kiln_core::single::InstanceLock;
use kiln_registry::packed_folder::Compression;
use kiln_registry::testing::{FolderServer, TestRegistry};
use kiln_registry::{this_target, PackedBuild, Registry, APPS_FILE};
use kiln_update::processes::running_from;
use kiln_update_test_app::{layout, open_notes, read_notes, write_app, Build, Event, Fault, TestFolders, TEST_FOLDER};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// A home folder with two notes, and nothing installed
struct Mac {
    folders: TestFolders,
    registry: TestRegistry,
    /// Which registry `kiln` asks
    asks: Registry,
    /// In seconds. Long: macOS checks a program when it is first started, which takes a while
    /// when many are. Tests that wait for it to be over have a shorter one.
    time_limit: u64,
    /// Events already looked at
    seen: usize,
    dir: tempfile::TempDir,
}

/// What a command printed, and its exit status
#[derive(Debug, PartialEq)]
struct Answer {
    said: String,
    complained: String,
    status: i32,
}

fn said(text: &str) -> Answer {
    Answer { said: text.into(), complained: String::new(), status: 0 }
}

fn build(build: u64, data_version: u32, fault: Fault) -> Build {
    Build { build, data_version, fault }
}

/// Without its symbols, which are most of it
fn small(program: &Path, name: &str) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    // Renamed when done, for another run of the tests may be using it
    let unfinished = folder.join(format!("{name}-{}", std::process::id()));
    fs::copy(program, &unfinished).unwrap();
    assert!(Command::new("strip").arg(&unfinished).output().unwrap().status.success());
    fs::rename(&unfinished, folder.join(name)).unwrap();
    folder.join(name)
}

fn notes_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        // Of another package, so cargo builds it only if asked
        let programs = Path::new(env!("CARGO_BIN_EXE_kiln")).parent().unwrap();
        let mut cargo = Command::new(env!("CARGO"));
        cargo.args(["build", "--quiet", "--package", "kiln-update-test-app", "--target-dir"]);
        let built = cargo.arg(programs.parent().unwrap()).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        small(&programs.join("kiln-update-test-app"), "notes")
    })
}

fn kiln_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| small(Path::new(env!("CARGO_BIN_EXE_kiln")), "kiln"))
}

/// One that starts and never says a word. (A copy of one of macOS's own is ended at once.)
fn hanging_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let (source, program) = (dir.path().join("hangs.c"), dir.path().join("hangs"));
        fs::write(&source, "int pause(void); int main(void) { for (;;) pause(); }").unwrap();
        assert!(Command::new("cc").arg(&source).arg("-o").arg(&program).status().unwrap().success());
        small(&program, "hangs")
    })
}

impl Mac {
    fn new() -> Mac {
        let dir = tempfile::tempdir().unwrap();
        let folders = TestFolders(dir.path().canonicalize().unwrap());
        let registry = TestRegistry::new(folders.registry());
        let asks = registry.registry();
        let mac = Mac { folders, registry, asks, time_limit: 20, seen: 0, dir };
        // Where Kiln's apps keep their data, and where the test app has its own
        fs::create_dir_all(mac.home().join("Library/Application Support")).unwrap();
        fs::create_dir(mac.folders.data()).unwrap();
        std::os::unix::fs::symlink(mac.folders.data(), mac.home().join("Library/Application Support/notes")).unwrap();
        let notes = open_notes(&mac.folders.data(), &build(1, 1, Fault::None)).unwrap();
        notes.execute_batch("INSERT INTO note(text) VALUES ('milk'), ('bread')").unwrap();
        let Registry { address, public_key } = mac.registry.registry();
        fs::write(mac.folders.registry_to_ask(), format!("{address}\n{public_key}\n")).unwrap();
        mac.has_no_certificate();
        mac
    }

    /// With this build of the app installed, and a newer one released
    fn with_apps(installed: Build, released: Build) -> Mac {
        let mac = Mac::new();
        write_app(notes_program(), &mac.folders.installed(), &installed);
        mac.publish(&released);
        mac
    }

    /// `kiln` signs with what this lists. Those of whoever runs the tests are
    /// not for tests: in this home there must be none.
    fn has_no_certificate(&self) {
        let mut security = Command::new("/usr/bin/security");
        let list = security.args(["find-identity", "-v", "-p", "codesigning"]).env("HOME", self.home()).output();
        // Without printing it: it may have names
        assert!(!list.unwrap().stdout.contains(&b'"'), "the test's home shows this Mac's certificates");
    }

    fn home(&self) -> PathBuf {
        self.folders.0.join("home")
    }

    fn publish(&self, new: &Build) -> PathBuf {
        let folder = self.dir.path().join(format!("built/{}", new.build));
        write_app(notes_program(), &folder, new);
        let packed = packed("notes", new, Compression::Zstd);
        self.registry.publish("Notes", &packed, &["Nicer"], &folder);
        self.registry.folder.join(packed.file_name())
    }

    /// `kiln` itself, or another program in its place
    fn publish_kiln(&self, number: u64, program: &Path) {
        let folder = self.dir.path().join(format!("built/kiln-{number}"));
        fs::create_dir_all(&folder).unwrap();
        fs::copy(program, folder.join("kiln")).unwrap();
        let info =
            format!(r#"{{"app":"kiln","build":{number},"version":"0.1.0","data_version":0,"oldest_data_version":0}}"#);
        fs::write(folder.join("build-info.json"), info).unwrap();
        let packed = packed("kiln", &build(number, 0, Fault::None), Compression::None);
        self.registry.publish("kiln", &PackedBuild { oldest_data_version: 0, ..packed }, &[], &folder);
    }

    /// As `script/install-kiln` leaves it
    fn install_kiln(&self, number: u64) {
        self.publish_kiln(number, kiln_program());
        fs::create_dir_all(self.kilns_folder().parent().unwrap()).unwrap();
        fs::rename(self.dir.path().join(format!("built/kiln-{number}")), self.kilns_folder()).unwrap();
    }

    fn kilns_folder(&self) -> PathBuf {
        self.home().join(".local/lib/kiln")
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env("HOME", self.home())
            .env("KILN_APPLICATIONS", self.programs())
            .env("KILN_TIME_LIMIT", self.time_limit.to_string())
            .env("KILN_REGISTRY_ADDRESS", self.asks.address.as_ref())
            .env("KILN_REGISTRY_PUBLIC_KEY", self.asks.public_key.as_ref())
            .stdin(Stdio::null());
        command
    }

    fn kiln(&self, args: &[&str]) -> Answer {
        self.answer(self.command(Path::new(env!("CARGO_BIN_EXE_kiln"))).args(args))
    }

    fn answer(&self, command: &mut Command) -> Answer {
        let output = command.output().unwrap();
        // The test's own folder has another name each time
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap().replace(&*self.folders.0.to_string_lossy(), "…");
        Answer { said: text(output.stdout), complained: text(output.stderr), status: output.status.code().unwrap() }
    }

    fn programs(&self) -> PathBuf {
        self.folders.0.join("programs")
    }

    fn updates(&self) -> PathBuf {
        self.programs().join(format!(".{}-updates", layout::FOLDER))
    }

    /// Open the installed app, and wait until it is up
    fn open(&mut self) {
        let mut app = Command::new(self.folders.installed().join(layout::PROGRAM))
            .env(TEST_FOLDER, &self.folders.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::spawn(move || app.wait());
        self.starting();
        self.is_up();
    }

    fn tell(&self, command: &str) {
        let mut commands = fs::OpenOptions::new().create(true).append(true).open(self.folders.commands()).unwrap();
        commands.write_all(format!("{command}\n").as_bytes()).unwrap();
    }

    fn next_event(&mut self) -> Event {
        let give_up = Instant::now() + Duration::from_secs(30);
        loop {
            let events = fs::read_to_string(self.folders.events()).unwrap_or_default();
            if let Some(line) = events.split_inclusive('\n').nth(self.seen).filter(|line| line.ends_with('\n')) {
                self.seen += 1;
                return serde_json::from_str(line).unwrap();
            }
            assert!(Instant::now() < give_up, "nothing happened after:\n{events}\n{}", self.log());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn nothing_more_happened(&self) {
        let events = fs::read_to_string(self.folders.events()).unwrap_or_default();
        assert_eq!(events.lines().count(), self.seen, "{events}");
    }

    fn log(&self) -> String {
        fs::read_to_string(self.updates().join("log")).unwrap_or_default()
    }

    fn starting(&mut self) -> u64 {
        match self.next_event() {
            Event::Starting { build, .. } => build,
            other => panic!("not starting but {other:?}\n{}", self.log()),
        }
    }

    fn is_up(&mut self) -> (u64, String) {
        match self.next_event() {
            Event::Up { build, notes, .. } => (build, notes.join(", ")),
            other => panic!("not up but {other:?}\n{}", self.log()),
        }
    }

    /// As it does when macOS asks it to
    fn quits_when_asked(&mut self) {
        assert_eq!(self.next_event(), Event::AskedToQuit);
        assert!(matches!(self.next_event(), Event::Quit { .. }));
    }

    fn quit(&mut self) {
        self.tell("quit");
        assert!(matches!(self.next_event(), Event::Quit { .. }));
    }

    fn is_closed(&self) {
        wait_until(|| running_from(&self.folders.installed()).is_empty());
    }

    fn installed_build(&self) -> u64 {
        build_in(&self.folders.installed())
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        // Every process of this test has its folder in its command line
        while Command::new("pkill").args(["-KILL", "-f"]).arg(&self.folders.0).status().unwrap().success() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn wait_until(done: impl Fn() -> bool) {
    let give_up = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < give_up, "it takes too long");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn packed(app: &str, new: &Build, compression: Compression) -> PackedBuild {
    PackedBuild {
        app: app.into(),
        build: new.build,
        version: format!("0.{}", new.build),
        data_version: new.data_version,
        oldest_data_version: 1,
        target: this_target(),
        compression,
    }
}

fn build_in(app: &Path) -> u64 {
    let json = fs::read(app.join(layout::BUILD)).unwrap();
    serde_json::from_slice::<Build>(&json).unwrap().build
}

const OLD_NOTES: &str = "1 milk, 2 bread";
const NEW_NOTES: &str = "1 MILK 4, 2 BREAD 5";

#[test]
fn an_app_from_install_to_uninstall() {
    let mut mac = Mac::new();
    mac.publish(&build(1, 1, Fault::None));
    assert_eq!(mac.kiln(&["list"]), said("No apps are installed.\n"));
    let info = mac.kiln(&["info", "notes"]).said;
    assert!(info.contains("installed  no\n") && info.contains("newest     1 (0.1) of 20"), "{info}");

    let answer = mac.kiln(&["install", "Notes"]);
    assert_eq!((answer.status, answer.complained.as_str()), (0, ""));
    let lines: Vec<_> = answer.said.lines().collect();
    assert!(lines[0].starts_with("Notes: downloading 1 ("), "{lines:?}");
    assert_eq!(lines[1], "Notes 1 is in …/programs/Notes.app.");
    assert!(lines[2].starts_with("This Mac has no Apple Development certificate"), "{lines:?}");
    assert_eq!(mac.kiln(&["install", "notes"]), said("Notes is installed already: 1.\n"));
    assert_eq!(mac.kiln(&["list"]), said("Notes  1\n"));
    assert_eq!(mac.kiln(&["outdated"]), said(""));
    assert_eq!(mac.kiln(&["upgrade"]), said("Everything is up to date.\n"));
    assert_eq!(mac.kiln(&["upgrade", "notes"]), said("Notes is up to date: 1.\n"));

    mac.publish(&build(2, 2, Fault::None));
    assert_eq!(mac.kiln(&["list"]), said("Notes  1 → 2\n"));
    assert_eq!(mac.kiln(&["outdated"]), said("Notes  1 → 2\n"));
    let answer = mac.kiln(&["update"]);
    assert!(answer.said.ends_with("\nNotes 1 → 2\n") && answer.status == 0, "{answer:?}");
    assert_eq!(mac.installed_build(), 2);
    assert_eq!(mac.kiln(&["outdated"]), said(""));
    let info = mac.kiln(&["info", "notes"]).said;
    assert!(info.contains("  installed  2 (0.2) in …/programs/Notes.app\n"), "{info}");
    assert!(info.contains("  data       ~/Library/Application Support/notes\n"), "{info}");

    // It was closed and stays so. The build before and its data are kept until the new one is up.
    mac.nothing_more_happened();
    assert_eq!(build_in(&mac.updates().join("previous").join(layout::FOLDER)), 1);
    assert!(mac.updates().join("data-copy").exists() && !mac.updates().join("standby").exists());
    mac.open();
    wait_until(|| !mac.updates().join("data-copy").exists());

    let answer = mac.kiln(&["uninstall", "notes"]);
    mac.quits_when_asked();
    let expected = "Notes: asking it to quit\nNotes is in the Trash.\n\
        Its data is still in ~/Library/Application Support/notes.\n";
    assert_eq!(answer, said(expected));
    assert_eq!(build_in(&mac.home().join(".Trash/Notes.app")), 2);
    assert!(mac.folders.data().join("notes.db").exists());
    assert_eq!(fs::read_dir(mac.programs()).unwrap().count(), 0, "nothing of the updater's stays");

    // Once more: on the data there is, and into a Trash that has one
    assert_eq!(mac.kiln(&["install", "notes"]).status, 0);
    assert_eq!(mac.kiln(&["uninstall", "notes", "nonsense"]).complained, "nonsense isn't installed.\n");
    assert!(mac.home().join(".Trash/Notes 2.app").exists());
    assert!(mac.updates().join("data-copy").exists(), "no copy of the user's data is deleted");
}

#[test]
fn an_open_app_is_closed_and_opened_again() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 2, Fault::None));
    mac.open();
    let answer = mac.kiln(&["upgrade", "notes"]);
    assert_eq!(answer.status, 0, "{answer:?}\n{}", mac.log());
    assert!(answer.said.ends_with("Notes: asking it to quit\nNotes: opening 2\nNotes 1 → 2\n"), "{answer:?}");
    mac.quits_when_asked();
    assert_eq!(mac.starting(), 2);
    assert_eq!(mac.is_up(), (2, NEW_NOTES.into()));
    assert_eq!(running_from(&mac.folders.installed()).len(), 1);
    // It is an app like any other now, with the build before it kept
    mac.tell("check");
    assert_eq!(mac.next_event(), Event::Checked { result: "nothing".into() });
    assert!(!mac.updates().join("data-copy").exists());
    assert_eq!(build_in(&mac.updates().join("previous").join(layout::FOLDER)), 1);
}

#[test]
fn an_app_that_refuses_to_quit_stays_as_it_is() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::RefusesToQuit), build(2, 1, Fault::None));
    mac.time_limit = 3;
    mac.open();
    let process = running_from(&mac.folders.installed());
    let answer = mac.kiln(&["upgrade"]);
    assert_eq!(answer.status, 1);
    assert_eq!(answer.complained, "Notes stays on 1: it is open and didn't quit. Quit it, then try again.\n");
    assert_eq!(mac.next_event(), Event::AskedToQuit);
    assert_eq!((running_from(&mac.folders.installed()), mac.installed_build()), (process, 1));
    assert_eq!(mac.kiln(&["uninstall", "notes"]).status, 1);
    assert_eq!(mac.next_event(), Event::AskedToQuit);
    assert_eq!(mac.installed_build(), 1);
    // What was downloaded is still there
    mac.quit();
    mac.is_closed();
    assert_eq!(mac.kiln(&["upgrade"]), said("Notes 1 → 2\n"));
}

#[test]
fn a_build_that_does_not_come_up_is_undone_with_its_data() {
    for (fault, time_limit, reason) in [
        (Fault::CrashesAtStart, 20, "it ended before it was up"),
        (Fault::HangsAtStart, 8, "it was not up after 8 seconds"),
    ] {
        let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 2, fault));
        mac.time_limit = time_limit;
        mac.open();
        let answer = mac.kiln(&["upgrade"]);
        let (said, replaced) = answer.complained.trim_end().rsplit_once(' ').unwrap();
        assert_eq!(said, format!("Notes stays on 1. 2 was not installed: {reason}; the data as it left it is in"));
        assert_eq!(answer.status, 1);
        // What the new build had written isn't lost
        let replaced = PathBuf::from(replaced.replace('…', &mac.folders.0.to_string_lossy()));
        let data = replaced.join(mac.folders.data().strip_prefix("/").unwrap());
        let notes = open_notes(&data, &build(2, 2, Fault::None)).unwrap();
        assert_eq!(read_notes(&notes, 2).unwrap().join(", "), NEW_NOTES);
        mac.quits_when_asked();
        assert_eq!(mac.starting(), 2);
        // Opened again, with nothing to tell that `kiln` told already
        assert_eq!(mac.starting(), 1);
        let notes = OLD_NOTES.split(", ").map(String::from).collect();
        assert_eq!(mac.next_event(), Event::Up { build: 1, notes, update: "nothing".into() });
        let answer = mac.kiln(&["upgrade"]);
        assert_eq!(answer.complained, "Notes stays on 1: 2 didn't come up when it was installed before.\n");
        assert_eq!(answer.status, 1);
        // Unless the app is installed anew, or a newer one is there
        mac.tell("quit");
        mac.next_event();
        mac.is_closed();
        fs::remove_dir_all(mac.folders.installed()).unwrap();
        assert_eq!(mac.kiln(&["install", "notes"]).status, 0);
        assert_eq!(mac.installed_build(), 2);
        mac.publish(&build(3, 2, Fault::None));
        assert_eq!(mac.kiln(&["upgrade"]).status, 0);
        assert_eq!(mac.installed_build(), 3);
        let answer = mac.kiln(&["uninstall", "notes"]);
        assert!(answer.said.ends_with("\nCopies of its data are in …/programs/.Notes.app-updates.\n"), "{answer:?}");
        assert!(data.join("notes.db").exists());
    }
}

/// Ctrl-C, or a terminal that is closed
#[test]
fn a_command_that_is_ended_leaves_an_app_that_works() {
    let end_when = |mac: &mut Mac, event: fn(&Event) -> bool| {
        let mut kiln = mac.command(Path::new(env!("CARGO_BIN_EXE_kiln")));
        let mut kiln = kiln.arg("upgrade").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        while !event(&mac.next_event()) {}
        kiln.kill().unwrap();
        kiln.wait().unwrap();
    };
    // While it waits for the app to quit: nothing happens when that does quit
    let mut mac = Mac::with_apps(build(1, 1, Fault::RefusesToQuit), build(2, 1, Fault::None));
    mac.time_limit = 10;
    mac.open();
    end_when(&mut mac, |event| *event == Event::AskedToQuit);
    mac.quit();
    mac.is_closed();
    assert_eq!(mac.installed_build(), 1);

    // While the new build starts: that is seen through without it
    let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 2, Fault::HangsAtStart));
    mac.time_limit = 8;
    mac.open();
    end_when(&mut mac, |event| matches!(event, Event::Starting { build: 2, .. }));
    assert_eq!(mac.starting(), 1);
    assert_eq!(mac.is_up(), (1, OLD_NOTES.into()));
    assert_eq!(mac.installed_build(), 1);
}

/// As the builds people have now. Asked for its build info one would open, on
/// the real data; and which data it has nobody knows, so that is copied.
/// None is ever installed: it could not say that it is up.
#[test]
fn builds_from_before_the_updater() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::FromBeforeTheUpdater), build(2, 1, Fault::FromBeforeTheUpdater));
    assert_eq!(mac.kiln(&["list"]), said("Notes  1 → 2\n"));
    mac.open();
    let answer = mac.kiln(&["upgrade"]);
    let reason = "2 is from before Kiln's updater, so kiln can't install it.\n";
    assert_eq!((answer.complained, answer.status), (format!("Notes stays on 1: {reason}"), 1));
    // It wasn't even asked to quit
    mac.nothing_more_happened();
    assert_eq!((mac.installed_build(), running_from(&mac.folders.installed()).len()), (1, 1));
    mac.quit();
    mac.is_closed();

    mac.publish(&build(3, 1, Fault::None));
    assert_eq!(mac.kiln(&["upgrade"]).status, 0);
    mac.nothing_more_happened();
    assert_eq!(mac.installed_build(), 3);
    assert!(mac.updates().join("data-copy").exists());

    let mac = Mac::new();
    mac.publish(&build(2, 1, Fault::FromBeforeTheUpdater));
    let answer = mac.kiln(&["install", "notes"]);
    assert_eq!((answer.complained, answer.status), (format!("Notes was not installed: {reason}"), 1));
    assert!(!mac.folders.installed().exists());
}

/// It is on the new build then, which may yet be undone
#[test]
fn an_app_on_trial_is_not_up_to_date() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 2, Fault::HangsAtStart));
    mac.time_limit = 8;
    mac.open();
    let mut first = mac.command(Path::new(env!("CARGO_BIN_EXE_kiln")));
    let mut first = first.arg("upgrade").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    while !matches!(mac.next_event(), Event::Starting { build: 2, .. }) {}
    for command in [&["upgrade"][..], &["upgrade", "notes"]] {
        let answer = mac.kiln(command);
        assert_eq!(answer.complained, "Notes is moving to a new build right now. Try again in a moment.\n");
        assert_eq!((answer.said.as_str(), answer.status), ("", 1));
    }
    assert!(!first.wait().unwrap().success());
    assert_eq!(mac.installed_build(), 1);
}

/// Its new build is started without a word to the user, so nobody else would notice
#[test]
fn a_new_kiln_that_hangs_is_undone() {
    let mut mac = Mac::new();
    mac.time_limit = 12;
    mac.install_kiln(5);
    // It runs until it is ended
    mac.publish_kiln(6, hanging_program());
    let answer = mac.kiln(&["upgrade"]);
    assert_eq!(answer.complained, "kiln stays on 5. 6 was not installed: it was not up after 12 seconds\n");
    assert!(mac.kiln(&["list"]).said.contains("kiln  5 → 6\n"));
}

/// The data is copied while it is closed, which takes a while when it is a lot
#[test]
fn an_app_that_is_opened_while_its_data_is_copied_stays() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::FromBeforeTheUpdater), build(2, 1, Fault::None));
    mac.time_limit = 10;
    fs::create_dir(mac.folders.data().join("files")).unwrap();
    for number in 0..15_000 {
        fs::write(mac.folders.data().join(format!("files/{number}")), "x").unwrap();
    }
    let mut kiln = mac.command(Path::new(env!("CARGO_BIN_EXE_kiln")));
    let kiln = kiln.arg("upgrade").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    wait_until(|| mac.updates().join("data-copy").exists());
    mac.open();
    let answer = kiln.wait_with_output().unwrap();
    let complained = String::from_utf8(answer.stderr).unwrap();
    assert_eq!(complained, "Notes stays on 1. 2 was not installed: the app was opened again\n");
    assert_eq!((mac.installed_build(), running_from(&mac.folders.installed()).len()), (1, 1));
    assert!(!mac.updates().join("data-copy").exists());
    // The update is still there for when it is closed
    mac.quit();
    mac.is_closed();
    assert_eq!(mac.kiln(&["upgrade"]), said("Notes 1 → 2\n"));
}

#[test]
fn two_upgrades_at_once() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 1, Fault::None));
    mac.time_limit = 6;
    mac.install_kiln(5);
    mac.publish_kiln(6, hanging_program());
    let start = |mac: &Mac, apps: &[&str]| {
        let mut kiln = mac.command(Path::new(env!("CARGO_BIN_EXE_kiln")));
        kiln.arg("upgrade").args(apps).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    };
    // The first is busy with a kiln that hangs while the second upgrades the app
    let first = start(&mac, &["kiln", "notes"]);
    wait_until(|| !running_from(&mac.kilns_folder()).is_empty());
    assert_eq!(mac.kiln(&["upgrade", "notes"]).status, 0);
    let first = String::from_utf8(first.wait_with_output().unwrap().stdout).unwrap();
    assert!(first.ends_with("\nNotes is up to date: 2.\n"), "{first}");
    assert_eq!(build_in(&mac.updates().join("previous").join(layout::FOLDER)), 1);

    // Both with the same app: the second leaves it to the first
    write_app(notes_program(), &mac.folders.installed(), &build(2, 1, Fault::RefusesToQuit));
    mac.publish(&build(3, 1, Fault::None));
    mac.open();
    let first = start(&mac, &["notes"]);
    assert_eq!(mac.next_event(), Event::AskedToQuit);
    let answer = mac.kiln(&["upgrade", "notes"]);
    assert_eq!(answer.complained, "Notes stays on 2: it is being updated already. Try again in a moment.\n");
    mac.quit();
    assert!(first.wait_with_output().unwrap().status.success());
    assert_eq!(mac.starting(), 3);
}

/// The power goes when the new build is in place but not up, and the app is then deleted by hand:
/// what stands ready is the old build by now
#[test]
fn an_app_deleted_after_an_upgrade_that_was_cut_short() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 2, Fault::HangsAtStart));
    mac.time_limit = 30;
    mac.open();
    let mut kiln = mac.command(Path::new(env!("CARGO_BIN_EXE_kiln")));
    let mut kiln = kiln.arg("upgrade").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    while !matches!(mac.next_event(), Event::Starting { build: 2, .. }) {}
    for folder in [mac.updates().join("helper"), mac.folders.installed()] {
        Command::new("pkill").args(["-KILL", "-f"]).arg(folder).status().unwrap();
    }
    kiln.wait().unwrap();
    mac.is_closed();
    fs::remove_dir_all(mac.folders.installed()).unwrap();
    let answer = mac.kiln(&["install", "notes"]);
    assert!(answer.said.contains("Notes 2 is in") && answer.status == 0, "{answer:?}");
    assert_eq!(mac.installed_build(), 2);
}

/// The installed app has a signature this Mac can't give: a program of Apple's
/// is in it. (Never one of whoever runs the tests.)
#[test]
fn an_app_that_cannot_be_signed_stays() {
    let mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 1, Fault::None));
    fs::copy("/usr/bin/true", mac.folders.installed().join(layout::PROGRAM)).unwrap();
    let answer = mac.kiln(&["upgrade"]);
    let reason = "Notes stays on 1: this Mac can't sign 2: there is no certificate on this Mac to sign it with.\n";
    assert_eq!((answer.complained.as_str(), answer.status), (reason, 1));
    assert_eq!(mac.installed_build(), 1);
}

#[test]
fn a_registry_that_is_down_or_altered() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 1, Fault::None));
    let server = FolderServer::start(mac.folders.registry());
    mac.asks = mac.registry.at(&server.url);
    assert_eq!(mac.kiln(&["outdated"]), said("Notes  1 → 2\n"));
    drop(server);
    let nothing_works = |mac: &Mac, reason: &str| {
        for command in [&["outdated"][..], &["upgrade"], &["install", "notes"]] {
            let answer = mac.kiln(command);
            assert!(answer.complained.contains(reason) && answer.said.is_empty(), "{answer:?}");
            assert_eq!(answer.status, 1);
        }
        // What is installed is known all the same
        let answer = mac.kiln(&["list"]);
        assert_eq!((answer.said.as_str(), answer.status), ("Notes  1\n", 0));
        assert!(answer.complained.contains(reason));
        assert_eq!(mac.installed_build(), 1);
    };
    nothing_works(&mac, "cannot reach the registry");

    mac.asks = mac.registry.registry();
    let apps_file = mac.folders.registry().join(APPS_FILE);
    let good = fs::read_to_string(&apps_file).unwrap();
    fs::write(&apps_file, good.replace("Nicer", "Nastier")).unwrap();
    nothing_works(&mac, "not signed with the registry's key");
    fs::write(&apps_file, good).unwrap();

    // The list is fine, the download isn't
    let packed_file = mac.publish(&build(3, 1, Fault::None));
    let mut altered = fs::read(&packed_file).unwrap();
    let middle = altered.len() / 2;
    altered[middle] ^= 1;
    fs::write(&packed_file, altered).unwrap();
    let answer = mac.kiln(&["upgrade"]);
    assert_eq!(answer.complained, "Notes stays on 1: bad download: its SHA-256 is another one\n");
}

#[test]
fn what_the_apps_own_updater_does_is_used_and_not_disturbed() {
    let mut mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 1, Fault::None));
    mac.open();
    mac.tell("check");
    assert_eq!(mac.next_event(), Event::Checked { result: "ready 2 Nicer".into() });

    // While it makes a release ready
    mac.publish(&build(3, 1, Fault::None));
    let lock = InstanceLock::acquire(&mac.updates().join("preparing.lock")).unwrap();
    let answer = mac.kiln(&["upgrade"]);
    assert_eq!(answer.complained, "Notes stays on 1: it is being updated already. Try again in a moment.\n");
    drop(lock);

    // While it waits for the app to quit
    mac.tell("restart");
    assert_eq!(mac.next_event(), Event::Restarting { result: "waiting".into() });
    let answer = mac.kiln(&["upgrade"]);
    assert_eq!(answer.complained, "Notes stays on 1: it is moving to a new build right now. Try again in a moment.\n");
    mac.quit();
    assert_eq!(mac.starting(), 2);
    assert_eq!(mac.is_up().0, 2);

    // What it has ready needs no second download
    wait_until(|| InstanceLock::acquire(&mac.updates().join("helper.lock")).is_ok());
    mac.tell("check");
    assert_eq!(mac.next_event(), Event::Checked { result: "ready 3 Nicer".into() });
    fs::remove_file(mac.folders.registry().join(format!("notes-3-{}.tar.zst", this_target()))).unwrap();
    let answer = mac.kiln(&["upgrade"]);
    assert_eq!(answer, said("Notes: asking it to quit\nNotes: opening 3\nNotes 2 → 3\n"));
}

/// An app that has the name of one of Kiln's is left alone
#[test]
fn another_app_of_that_name() {
    let mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 1, Fault::None));
    let info = mac.folders.installed().join("Contents/Info.plist");
    let kilns = fs::read_to_string(&info).unwrap();
    // The second as Zed's is: `dev.zed.Zed`
    for identifier in ["com.example.Notes", "dev.notes.Notes"] {
        fs::write(&info, kilns.replace("dev.kiln.Notes", identifier)).unwrap();
        assert_eq!(mac.kiln(&["list"]), said("No apps are installed.\n"));
        assert_eq!(mac.kiln(&["uninstall", "notes"]).status, 1);
        assert_eq!(mac.kiln(&["upgrade", "notes"]).status, 1);
        let answer = mac.kiln(&["install", "notes"]);
        let reason = "…/programs/Notes.app is there already, and isn't Kiln's Notes. Nothing was changed.\n";
        assert_eq!((answer.complained.as_str(), answer.status), (reason, 1));
        assert_eq!(mac.installed_build(), 1);
    }
}

#[test]
fn what_is_not_a_command() {
    let mac = Mac::with_apps(build(1, 1, Fault::None), build(2, 1, Fault::None));
    for args in [&["remove", "notes"][..], &["install"], &["list", "notes"], &["info"], &["upgrade", "--all"]] {
        assert_eq!(mac.kiln(args).status, 2, "{args:?}");
    }
    let help = mac.kiln(&[]);
    assert!(help.said.contains("kiln upgrade [<app>...]") && help.status == 0);
    assert_eq!(mac.kiln(&["upgrade", "--help"]), help);
    assert_eq!(mac.kiln(&["info", "nonsense"]).complained, "There is no app \"nonsense\". There are: notes.\n");
    assert_eq!(mac.installed_build(), 1);
}

/// `script/install-kiln`, as `curl … | bash` runs it, and then the tool that it installed
#[test]
fn the_tool_itself() {
    let mut mac = Mac::new();
    mac.publish(&build(1, 1, Fault::None));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../script/install-kiln");
    let first_install = |mac: &Mac| {
        let mut bash = mac.command(Path::new("/bin/bash"));
        // A Mac without anything of its own, such as Homebrew's zstd
        bash.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        bash.env("KILN_REGISTRY_ADDRESS", format!("file://{}", mac.registry.folder.display()));
        mac.answer(bash.stdin(fs::File::open(&script).unwrap()))
    };
    let kiln = mac.home().join(".local/bin/kiln");
    let run = |mac: &Mac, args: &[&str]| mac.answer(mac.command(&kiln).args(args));

    assert_eq!(first_install(&mac).complained, "kiln was not installed: it isn't in the registry\n");
    mac.publish_kiln(5, kiln_program());
    // Not with a list or a download that somebody altered, or that another key signed
    let altered = |file: &str| {
        let path = mac.registry.folder.join(file);
        let good = fs::read(&path).unwrap();
        let mut bad = good.clone();
        let middle = bad.len() / 2;
        bad[middle] ^= 1;
        fs::write(&path, bad).unwrap();
        let answer = first_install(&mac);
        fs::write(&path, good).unwrap();
        assert!(answer.status == 1 && !kiln.exists(), "{answer:?}");
        answer.complained
    };
    let not_signed = "kiln was not installed: the registry's list isn't signed with its key\n";
    assert_eq!(altered(APPS_FILE), not_signed);
    assert_eq!(altered("apps.json.sig"), not_signed);
    let download = format!("kiln-5-{}.tar", this_target());
    assert_eq!(altered(&download), "kiln was not installed: the download is not the one the registry lists\n");
    let own = std::mem::replace(&mut mac.asks, TestRegistry::new("nowhere").registry());
    assert_eq!(first_install(&mac).complained, not_signed);
    mac.asks = own;

    // Nor in the place of a folder that isn't kiln's
    fs::create_dir_all(mac.kilns_folder()).unwrap();
    fs::write(mac.kilns_folder().join("mine"), "mine").unwrap();
    assert!(first_install(&mac).complained.ends_with(".local/lib/kiln is something else\n"));
    assert_eq!(fs::read(mac.kilns_folder().join("mine")).unwrap(), b"mine");
    fs::remove_dir_all(mac.kilns_folder()).unwrap();

    let answer = first_install(&mac);
    assert!(answer.said.starts_with("kiln 5 is installed.") && answer.status == 0, "{answer:?}");
    assert!(answer.said.contains("export PATH="), "{answer:?}");
    assert_eq!(run(&mac, &["list"]), said("No apps are installed.\nkiln  5\n"));
    // Over one of its own it does go, and leaves nothing else there
    assert_eq!(first_install(&mac).status, 0);
    assert_eq!(fs::read_dir(mac.home().join(".local/lib")).unwrap().count(), 1);

    // It moves itself to a newer build, after the apps
    assert_eq!(run(&mac, &["install", "notes"]).status, 0);
    mac.publish(&build(2, 1, Fault::None));
    mac.publish_kiln(6, kiln_program());
    assert_eq!(run(&mac, &["outdated"]), said("Notes  1 → 2\nkiln   5 → 6\n"));
    let answer = run(&mac, &["upgrade"]);
    assert_eq!(answer.status, 0, "{answer:?}");
    let done: Vec<_> = answer.said.lines().filter(|line| line.contains('→')).collect();
    assert_eq!(done, ["Notes 1 → 2", "kiln 5 → 6"]);
    assert_eq!(run(&mac, &["list"]), said("Notes  2\nkiln   6\n"));

    // One that doesn't work is undone
    mac.publish_kiln(7, Path::new("/usr/bin/false"));
    let answer = run(&mac, &["upgrade", "kiln"]);
    assert!(answer.complained.starts_with("kiln stays on 6. 7 was not installed: it ended before"), "{answer:?}");
    assert_eq!((run(&mac, &["list"]).said.as_str(), answer.status), ("Notes  2\nkiln   6 → 7\n", 1));

    assert_eq!(run(&mac, &["uninstall", "kiln"]), said("kiln is in the Trash.\n"));
    assert!(kiln.symlink_metadata().is_err());
    // Never over something else of that name
    fs::write(&kiln, "something else").unwrap();
    assert!(first_install(&mac).complained.contains("is something else"));
    assert_eq!(fs::read(&kiln).unwrap(), b"something else");
}

/// The script has to have the key of the registry it asks
#[test]
fn the_script_has_kilns_own_registry() {
    let script = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../script/install-kiln")).unwrap();
    let Registry { address, public_key } = kiln_registry::KILN_REGISTRY;
    assert!(script.contains(&format!(":-{address}}}")) && script.contains(&format!(":-{public_key}}}")));
}
