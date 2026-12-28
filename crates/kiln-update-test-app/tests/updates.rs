//! Updates end to end: the test app as real processes, in a temporary folder.
//! After every failure the old build has to run, on the data it left.

use kiln_core::single::{InstanceLock, LockError};
use kiln_registry::testing::{FolderServer, TestRegistry};
use kiln_registry::{this_target, PackedBuild, Registry, APPS_FILE};
use kiln_update_test_app::{layout, open_notes, Build, Event, Fault, TestFolders, TEST_FOLDER};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Build 1 of the app, installed and with two notes
struct Test {
    folders: TestFolders,
    registry: TestRegistry,
    /// Events already looked at
    seen: usize,
    dir: tempfile::TempDir,
}

const OLD_NOTES: [&str; 2] = ["1 milk", "2 bread"];
const NEW_NOTES: [&str; 2] = ["1 MILK 4", "2 BREAD 5"];

fn build(build: u64, data_version: u32, fault: Fault) -> Build {
    Build { build, data_version, fault }
}

/// The app's program without its symbols, which are most of it
fn small_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        // Renamed when done, for another run of the tests may be using it
        let unfinished = folder.join(format!("notes-{}", std::process::id()));
        fs::copy(env!("CARGO_BIN_EXE_kiln-update-test-app"), &unfinished).unwrap();
        let _ = Command::new("strip").arg(&unfinished).status();
        fs::rename(&unfinished, folder.join("notes")).unwrap();
        folder.join("notes")
    })
}

fn write_app(folder: &Path, build: &Build) {
    for file in [layout::PROGRAM, layout::BUILD] {
        fs::create_dir_all(folder.join(file).parent().unwrap()).unwrap();
    }
    fs::copy(small_program(), folder.join(layout::PROGRAM)).unwrap();
    fs::write(folder.join(layout::BUILD), serde_json::to_vec(build).unwrap()).unwrap();
    if cfg!(target_os = "macos") {
        fs::write(folder.join("Contents/Info.plist"), INFO_PLIST).unwrap();
        sign(folder, "dev.kiln.UpdateTest");
    }
}

/// `LSUIElement`: not in the Dock
const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>notes</string>
<key>CFBundleIdentifier</key><string>dev.kiln.UpdateTest</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
</dict></plist>"#;

/// Ad hoc, which needs no certificate, but with a requirement that every
/// build with this identifier meets, as a certificate's would be
fn sign(app: &Path, identifier: &str) {
    let requirement = format!("=designated => identifier \"{identifier}\"");
    let signed = Command::new("codesign")
        .args(["--force", "--sign", "-", "--identifier", identifier, "--requirements", &requirement])
        .arg(app)
        .output()
        .unwrap();
    assert!(signed.status.success(), "{signed:?}");
}

impl Test {
    fn new() -> Test {
        let dir = tempfile::tempdir().unwrap();
        let folders = TestFolders(dir.path().canonicalize().unwrap());
        let old = build(1, 1, Fault::None);
        write_app(&folders.installed(), &old);
        fs::create_dir(folders.data()).unwrap();
        let notes = open_notes(&folders.data(), &old).unwrap();
        notes.execute_batch("INSERT INTO note(text) VALUES ('milk'), ('bread')").unwrap();
        fs::write(folders.data().join("settings"), b"dark").unwrap();
        let test = Test { registry: TestRegistry::new(folders.registry()), folders, seen: 0, dir };
        test.ask(&test.registry.registry());
        test
    }

    /// Have the app ask this registry, from when it is opened next
    fn ask(&self, registry: &Registry) {
        let lines = format!("{}\n{}\n", registry.address, registry.public_key);
        fs::write(self.folders.registry_to_ask(), lines).unwrap();
    }

    /// With this release published, and build 1 up
    fn with_release(new: &Build) -> Test {
        let mut test = Test::new();
        test.publish(new);
        test.open();
        assert_eq!(test.up(), (1, notes(OLD_NOTES), "nothing".into()));
        test
    }

    fn publish(&self, new: &Build) {
        let folder = self.dir.path().join(format!("built/{}", new.build));
        write_app(&folder, new);
        self.publish_folder(new, &folder);
    }

    fn publish_folder(&self, new: &Build, folder: &Path) {
        self.registry.publish("Notes", &packed_build(new), &["Nicer"], folder);
    }

    /// Open the installed app, as a user would
    fn open(&self) {
        let mut app = Command::new(self.folders.installed().join(layout::PROGRAM))
            .env(TEST_FOLDER, &self.folders.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::spawn(move || app.wait());
    }

    fn tell(&self, command: &str) {
        let mut commands = fs::OpenOptions::new().create(true).append(true).open(self.folders.commands()).unwrap();
        commands.write_all(format!("{command}\n").as_bytes()).unwrap();
    }

    fn next_event(&mut self) -> Event {
        let give_up = Instant::now() + Duration::from_secs(10);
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

    /// The updater's own log
    fn log(&self) -> String {
        fs::read_to_string(self.updates().join("log")).unwrap_or_default()
    }

    fn updates(&self) -> PathBuf {
        self.folders.installed().with_file_name(format!(".{}-updates", layout::FOLDER))
    }

    fn starting(&mut self) -> (u64, String) {
        match self.next_event() {
            Event::Starting { build, data } => (build, data),
            other => panic!("not starting but {other:?}\n{}", self.log()),
        }
    }

    /// The next build to be up: its number, notes and update state
    fn up(&mut self) -> (u64, Vec<String>, String) {
        self.starting();
        self.is_up()
    }

    fn is_up(&mut self) -> (u64, Vec<String>, String) {
        let up = match self.next_event() {
            Event::Up { build, notes, update } => (build, notes, update),
            other => panic!("not up but {other:?}\n{}", self.log()),
        };
        // A helper that waited for this ends now; until then no other copy opens
        let give_up = Instant::now() + Duration::from_secs(10);
        while matches!(InstanceLock::acquire(&self.updates().join("helper.lock")), Err(LockError::Held)) {
            assert!(Instant::now() < give_up, "the helper stays\n{}", self.log());
            std::thread::sleep(Duration::from_millis(10));
        }
        up
    }

    fn check(&mut self) -> String {
        self.tell("check");
        match self.next_event() {
            Event::Checked { result } => result,
            other => panic!("not checked but {other:?}"),
        }
    }

    /// Quit the app: its data as it left it
    fn quit(&mut self) -> String {
        self.tell("quit");
        match self.next_event() {
            Event::Quit { data, .. } => data,
            other => panic!("not quit but {other:?}"),
        }
    }

    /// Restart into the release that is ready: the data as build 1 left it
    fn restart(&mut self) -> String {
        assert_eq!(self.check(), "ready 2 Nicer");
        self.tell("restart");
        assert_eq!(self.next_event(), Event::Restarting { result: "waiting".into() });
        self.quit()
    }

    /// Build 1 is opened, on exactly the data it left, and says the update to
    /// `failed` didn't work: the reason
    fn old_build_is_back(&mut self, data: &str, failed: u64) -> String {
        let (build, data_now) = self.starting();
        assert_eq!(build, 1, "{}", self.log());
        assert_eq!(data_now, data, "{}", self.log());
        let (build, now, update) = self.is_up();
        assert_eq!((build, now), (1, notes(OLD_NOTES)));
        let reason = update.strip_prefix(&format!("failed {failed} ")).unwrap_or_else(|| panic!("{update}"));
        assert!(!self.updates().join("data-copy").exists());
        reason.to_string()
    }

    /// Said once, and not offered again, unlike the release after it
    fn failure_is_remembered(&mut self) {
        self.tell("failure was shown");
        assert_eq!(self.check(), "nothing");
        self.quit();
        self.open();
        assert_eq!(self.up().2, "nothing");
        assert_eq!(self.check(), "nothing");
        self.publish(&build(3, 1, Fault::None));
        assert_eq!(self.check(), "ready 3 Nicer");
    }

    /// The app and the helper at once, as when the power goes
    fn kill_everything(&self) {
        // Every process of this test has its folder in its command line
        let folder = self.folders.0.join("programs");
        while Command::new("pkill").args(["-KILL", "-f"]).arg(&folder).status().unwrap().success() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn installed_build(&self) -> u64 {
        build_in(&self.folders.installed())
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.kill_everything();
    }
}

fn packed_build(new: &Build) -> PackedBuild {
    PackedBuild {
        app: "notes".into(),
        build: new.build,
        version: format!("0.{}", new.build),
        data_version: new.data_version,
        oldest_data_version: 1,
        target: this_target(),
    }
}

fn notes(notes: [&str; 2]) -> Vec<String> {
    notes.map(String::from).to_vec()
}

fn build_in(app: &Path) -> u64 {
    let json = fs::read(app.join(layout::BUILD)).unwrap();
    serde_json::from_slice::<Build>(&json).unwrap().build
}

#[test]
fn a_good_update_without_a_data_change() {
    let mut test = Test::with_release(&build(2, 1, Fault::None));
    let data = test.restart();
    assert_eq!(test.starting(), (2, data));
    assert_eq!(test.is_up(), (2, notes(OLD_NOTES), "nothing".into()));
    assert_eq!(test.check(), "nothing");
    assert_eq!(build_in(&test.updates().join("previous").join(layout::FOLDER)), 1, "the old build is kept");
    assert!(!test.updates().join("standby").exists());
    // The next one, over HTTP
    test.publish(&build(3, 1, Fault::None));
    let server = FolderServer::start(test.folders.registry());
    test.ask(&test.registry.at(&server.url));
    test.quit();
    test.open();
    assert_eq!(test.up().0, 2);
    assert_eq!(test.check(), "ready 3 Nicer");
    test.tell("restart");
    test.next_event();
    test.quit();
    assert_eq!(test.up().0, 3);
    assert_eq!(build_in(&test.updates().join("previous").join(layout::FOLDER)), 2);
}

#[test]
fn a_good_update_with_a_data_change() {
    let mut test = Test::with_release(&build(2, 2, Fault::None));
    test.restart();
    assert_eq!(test.up(), (2, notes(NEW_NOTES), "nothing".into()));
    test.quit();
    assert!(!test.updates().join("data-copy").exists());
    test.open();
    assert_eq!(test.up(), (2, notes(NEW_NOTES), "nothing".into()));
}

#[test]
fn an_update_stays_ready_until_the_app_is_restarted_into_it() {
    let mut test = Test::with_release(&build(2, 1, Fault::None));
    test.tell("restart");
    assert_eq!(test.next_event(), Event::Restarting { result: "no update is ready".into() });
    assert_eq!(test.check(), "ready 2 Nicer");
    test.quit();
    test.open();
    assert_eq!(test.up(), (1, notes(OLD_NOTES), "ready 2 Nicer".into()));
}

#[test]
fn an_installed_folder_that_is_a_link() {
    let mut test = Test::new();
    let real = test.folders.installed().with_file_name("real").join(layout::FOLDER);
    fs::create_dir(real.parent().unwrap()).unwrap();
    fs::rename(test.folders.installed(), &real).unwrap();
    std::os::unix::fs::symlink(&real, test.folders.installed()).unwrap();
    test.publish(&build(2, 1, Fault::None));
    test.open();
    assert_eq!(test.up().0, 1);
    test.restart();
    assert_eq!(test.up(), (2, notes(OLD_NOTES), "nothing".into()));
    assert!(fs::symlink_metadata(test.folders.installed()).unwrap().is_symlink());
    assert_eq!(build_in(&real), 2);
}

/// As the helper leaves it when the power goes while it puts the data back:
/// the data deleted, its copy not yet in its place
#[test]
fn data_that_was_being_put_back_is_there_again() {
    let mut test = Test::with_release(&build(2, 2, Fault::None));
    let data = test.quit();
    let copy = test.updates().join("data-copy");
    fs::create_dir_all(&copy).unwrap();
    fs::rename(test.folders.data(), copy.join("0")).unwrap();
    let paths = serde_json::json!([{ "original": test.folders.data(), "copy": copy.join("0") }]);
    fs::write(copy.join("being-put-back.json"), paths.to_string()).unwrap();
    test.open();
    assert_eq!(test.starting(), (1, data));
    assert_eq!(test.is_up().1, notes(OLD_NOTES));
    assert!(!copy.exists());
}

/// The helper hears nothing, so it puts the old build back: with its data
#[test]
fn a_new_build_that_cannot_say_it_is_up() {
    let mut test = Test::with_release(&build(2, 2, Fault::None));
    let data = test.restart();
    // A folder where the file goes, once the helper has cleared the place
    let in_the_way = test.updates().join("build-that-is-up");
    assert_eq!(test.starting().0, 2);
    fs::create_dir_all(in_the_way.join("x")).unwrap();
    assert!(matches!(test.next_event(), Event::Up { build: 2, .. }));
    let reason = test.old_build_is_back(&data, 2);
    assert!(reason.contains("not up after"), "{reason}");
}

#[test]
fn a_migration_that_fails() {
    let mut test = Test::with_release(&build(2, 2, Fault::MigrationFails));
    let data = test.restart();
    assert_eq!(test.starting().0, 2);
    assert!(matches!(test.next_event(), Event::CannotOpenData { build: 2, .. }));
    let reason = test.old_build_is_back(&data, 2);
    assert!(reason.contains("ended before it was up"), "{reason}");
    test.failure_is_remembered();
}

#[test]
fn a_new_build_that_crashes_after_changing_the_data() {
    let mut test = Test::with_release(&build(2, 2, Fault::CrashesAtStart));
    let data = test.restart();
    assert_eq!(test.starting().0, 2);
    let reason = test.old_build_is_back(&data, 2);
    assert!(reason.contains("ended before it was up"), "{reason}");
    test.failure_is_remembered();
}

#[test]
fn a_new_build_that_hangs_after_changing_the_data() {
    let mut test = Test::with_release(&build(2, 2, Fault::HangsAtStart));
    let data = test.restart();
    assert_eq!(test.starting().0, 2);
    // The user clicks the icon meanwhile: that copy leaves it to the helper
    test.open();
    assert_eq!(test.next_event(), Event::ExitedAtOnce);
    let reason = test.old_build_is_back(&data, 2);
    assert!(reason.contains("not up after 3 seconds"), "{reason}");
}

#[test]
fn a_new_build_that_crashes_without_a_data_change() {
    let mut test = Test::with_release(&build(2, 1, Fault::CrashesAtStart));
    test.restart();
    assert_eq!(test.starting().0, 2);
    // The data isn't copied, so files SQLite had open when it was killed stay:
    // the notes are what counts
    assert_eq!(test.starting().0, 1);
    let (build, now, update) = test.is_up();
    assert_eq!((build, now), (1, notes(OLD_NOTES)));
    assert!(update.starts_with("failed 2 "), "{update}");
    test.failure_is_remembered();
}

#[test]
fn bad_downloads() {
    let mut test = Test::with_release(&build(2, 1, Fault::None));
    let packed_file = test.folders.registry().join(packed_build(&build(2, 1, Fault::None)).file_name());
    let packed = fs::read(&packed_file).unwrap();

    let mut corrupt = packed.clone();
    corrupt[packed.len() / 2] ^= 1;
    let longer = [&packed[..], b"x"].concat();
    for (bytes, reason) in
        [(&corrupt[..], "SHA-256"), (&packed[..packed.len() / 2], "bytes"), (&longer, "bytes"), (b"", "bytes")]
    {
        fs::write(&packed_file, bytes).unwrap();
        let result = test.check();
        assert!(result.starts_with("error: bad download") && result.contains(reason), "{result}");
    }
    fs::remove_file(&packed_file).unwrap();
    assert!(test.check().contains("not in the registry"));

    assert!(!test.updates().join("standby").exists() && !test.updates().join("incoming").exists());
    assert!(!test.updates().join("download.tar.zst").exists());
    test.tell("restart");
    assert_eq!(test.next_event(), Event::Restarting { result: "no update is ready".into() });
    // And a good one after all
    fs::write(&packed_file, &packed).unwrap();
    test.restart();
    assert_eq!(test.up().0, 2);
}

#[cfg(target_os = "macos")]
#[test]
fn a_release_that_is_not_whole_or_not_signed() {
    let mut test = Test::with_release(&build(2, 1, Fault::None));
    let app = test.dir.path().join("built/2");
    let publish_again = |test: &Test| {
        fs::remove_dir_all(test.folders.registry()).unwrap();
        test.publish_folder(&build(2, 1, Fault::None), &app);
    };
    fs::write(app.join(layout::BUILD), "altered").unwrap();
    publish_again(&test);
    let result = test.check();
    assert!(result.contains("a sealed resource is missing or invalid"), "{result}");
    fs::remove_dir_all(app.join("Contents/_CodeSignature")).unwrap();
    assert!(Command::new("codesign").arg("--remove-signature").arg(&app).status().unwrap().success());
    publish_again(&test);
    let result = test.check();
    assert!(result.contains("not signed at all"), "{result}");
    assert!(!test.updates().join("standby").exists() && !test.updates().join("incoming").exists());
}

/// As on the owner's Mac: the installed app has their certificate's signature,
/// a release has none
#[cfg(target_os = "macos")]
#[test]
fn a_release_is_signed_as_the_installed_app_is() {
    let list = Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]).output().unwrap();
    let list = String::from_utf8(list.stdout).unwrap();
    let Some(identity) = list.lines().find(|line| line.contains('"')).and_then(|line| line.split(' ').nth(3)) else {
        eprintln!("skipped: this Mac has no identity to sign code with");
        return;
    };
    // The certificate's name stays out of what a failure prints
    let is_signed_with_certificate = |app: &Path| {
        let about = Command::new("codesign").args(["--display", "--verbose=2"]).arg(app).output().unwrap();
        String::from_utf8_lossy(&about.stderr).contains("\nAuthority=")
    };
    let mut test = Test::new();
    let signed =
        Command::new("codesign").args(["--force", "--sign", identity]).arg(test.folders.installed()).output().unwrap();
    assert!(signed.status.success());
    // Not as the other tests have it, with a requirement every build meets
    let app = test.dir.path().join("built/2");
    let new = build(2, 2, Fault::None);
    write_app(&app, &new);
    assert!(Command::new("codesign").args(["--force", "--sign", "-"]).arg(&app).output().unwrap().status.success());
    test.publish_folder(&new, &app);
    test.open();
    test.up();
    let programs = test.folders.0.join("programs");
    assert!(is_signed_with_certificate(&programs.join(layout::FOLDER)) && !is_signed_with_certificate(&app));
    test.restart();
    assert_eq!(test.up(), (2, notes(NEW_NOTES), "nothing".into()));
    assert!(is_signed_with_certificate(&programs.join(layout::FOLDER)));
    let installed = programs.join(layout::FOLDER);
    let whole = Command::new("codesign").args(["--verify", "--deep", "--strict"]).arg(installed).status();
    assert!(whole.unwrap().success());
}

#[test]
fn a_registry_that_is_down_altered_or_makes_no_sense() {
    let test = Test::new();
    test.publish(&build(2, 1, Fault::None));
    let server = FolderServer::start(test.folders.registry());
    test.ask(&test.registry.at(&server.url));
    let mut test = test;
    test.open();
    test.up();
    let apps_file = test.folders.registry().join(APPS_FILE);
    let good = fs::read_to_string(&apps_file).unwrap();
    fs::write(&apps_file, "<html>Sign in to the Wi-Fi</html>").unwrap();
    assert!(test.check().contains("makes no sense"));
    fs::write(&apps_file, good.replace("Nicer", "Nastier")).unwrap();
    assert!(test.check().contains("not signed with the registry's key"));
    fs::write(&apps_file, &good).unwrap();
    // What is ready stays so while the registry is down
    assert_eq!(test.check(), "ready 2 Nicer");
    drop(server);
    assert!(test.check().contains("cannot reach the registry"));
    test.tell("restart");
    test.next_event();
    test.quit();
    assert_eq!(test.up().0, 2);
}

#[test]
fn an_older_release_is_offered_again_while_a_newer_one_is_ready() {
    let mut test = Test::with_release(&build(2, 1, Fault::None));
    let older = fs::read(test.folders.registry().join(APPS_FILE)).unwrap();
    test.publish(&build(3, 1, Fault::None));
    assert_eq!(test.check(), "ready 3 Nicer");
    fs::write(test.folders.registry().join(APPS_FILE), &older).unwrap();
    test.restart();
    assert_eq!(test.up().0, 2);
    // And nobody is moved back
    test.publish(&build(4, 1, Fault::None));
    assert_eq!(test.check(), "ready 4 Nicer");
    fs::write(test.folders.registry().join(APPS_FILE), &older).unwrap();
    assert_eq!(test.check(), "nothing");
    assert!(!test.updates().join("standby").exists());
    test.tell("restart");
    assert_eq!(test.next_event(), Event::Restarting { result: "no update is ready".into() });
}

#[test]
fn an_app_that_does_not_quit() {
    let mut test = Test::with_release(&build(2, 1, Fault::None));
    assert_eq!(test.check(), "ready 2 Nicer");
    test.tell("restart");
    assert_eq!(test.next_event(), Event::Restarting { result: "waiting".into() });
    let give_up = Instant::now() + Duration::from_secs(10);
    while !test.log().contains("the app didn't quit") {
        assert!(Instant::now() < give_up);
        std::thread::sleep(Duration::from_millis(20));
    }
    // The same process is still there, the update still ready, and quitting is only that
    assert_eq!(test.check(), "ready 2 Nicer");
    test.quit();
    assert_eq!(test.installed_build(), 1);
    test.open();
    assert_eq!(test.up(), (1, notes(OLD_NOTES), "ready 2 Nicer".into()));
    test.restart();
    assert_eq!(test.up().0, 2);
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn an_install_folder_that_cannot_be_written() {
    let mut test = Test::with_release(&build(2, 1, Fault::None));
    let programs = test.folders.0.join("programs");
    set_mode(&programs, 0o555);
    let result = test.check();
    set_mode(&programs, 0o755);
    assert!(result.contains("Permission denied"), "{result}");
    // Writable while it downloads, but not when it is installed
    assert_eq!(test.check(), "ready 2 Nicer");
    set_mode(&programs.join(layout::FOLDER), 0o555);
    let data = test.restart();
    let reason = test.old_build_is_back(&data, 2);
    set_mode(&programs.join(layout::FOLDER), 0o755);
    assert!(reason.contains("could not be replaced"), "{reason}");
    // The build isn't at fault, so it is offered again
    test.tell("failure was shown");
    test.restart();
    assert_eq!(test.up().0, 2);
}

/// Data no disk has room for, though it takes no space here
fn add_big_data(test: &Test) {
    fs::File::create(test.folders.data().join("big")).unwrap().set_len(1 << 42).unwrap();
}

#[test]
#[cfg_attr(target_os = "macos", ignore = "there is always room: APFS clones data of any size")]
fn no_room_for_the_copy() {
    // The update goes on
    let mut test = Test::with_release(&build(2, 2, Fault::None));
    test.restart_with_big_data();
    assert_eq!(test.up().1, notes(NEW_NOTES));
    assert!(test.log().contains("no room to copy the data"));

    // And a migration that fails undoes itself
    let mut test = Test::with_release(&build(2, 2, Fault::MigrationFails));
    let data = test.restart_with_big_data();
    assert_eq!(test.starting().0, 2);
    test.next_event();
    test.old_build_is_back(&data, 2);
}

impl Test {
    fn restart_with_big_data(&mut self) -> String {
        add_big_data(self);
        self.restart()
    }
}

#[test]
fn a_helper_killed_before_the_new_build_is_up() {
    let mut test = Test::with_release(&build(2, 2, Fault::HangsAtStart));
    test.restart();
    assert_eq!(test.starting().0, 2);
    test.kill_everything();
    assert_eq!(test.installed_build(), 2);
    // (This build would hang again; it gets better, so that it opens)
    let better = serde_json::to_vec(&build(2, 2, Fault::None)).unwrap();
    fs::write(test.folders.installed().join(layout::BUILD), better).unwrap();
    test.open();
    assert_eq!(test.up(), (2, notes(NEW_NOTES), "nothing".into()));
    assert_eq!(build_in(&test.updates().join("previous").join(layout::FOLDER)), 1, "the old build is kept");
    assert!(!test.updates().join("data-copy").exists());
}
