//! The test app: see the library beside it.

use kiln_core::build_info::BuildInfo;
use kiln_core::single::InstanceLock;
use kiln_sqlite::rusqlite::Connection;
use kiln_update::{launch, InstalledApp, Registry, TimeLimits, UpdateState, Updater};
use kiln_update_test_app::{data_bytes, layout, open_notes, read_notes, Build, Event, Fault, TestFolders, TEST_FOLDER};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

#[cfg(target_os = "macos")]
mod mac_app;

fn main() {
    if build_info().is_some_and(|info| info.print_if_asked()) {
        return;
    }
    // Opened by macOS it has no variable of the tests, but then it is the installed one
    let folder = std::env::var_os(TEST_FOLDER).map(PathBuf::from).or_else(|| {
        let installed = installed_folder()?;
        Some(installed.parent()?.parent()?.to_path_buf())
    });
    let folders = TestFolders(folder.expect("run by the tests, or installed by them"));
    let tell = |event: Event| {
        let mut events = std::fs::OpenOptions::new().create(true).append(true).open(folders.events()).unwrap();
        events.write_all(format!("{}\n", serde_json::to_string(&event).unwrap()).as_bytes()).unwrap();
    };
    let json = std::fs::read(folders.installed().join(layout::BUILD)).unwrap();
    let build: Build = serde_json::from_slice(&json).unwrap();
    let registry = std::fs::read_to_string(folders.registry_to_ask()).unwrap();
    let (address, public_key) = registry.trim().split_once('\n').expect("two lines");
    let app = InstalledApp {
        id: "notes".into(),
        build: build.build,
        data_version: build.data_version,
        folder: folders.installed(),
        data_paths: vec![folders.data()],
        registry: Registry::new(address, public_key),
        time_limits: TimeLimits {
            quit: Duration::from_secs(2),
            start: Duration::from_secs(3),
            start_with_data_change: Duration::from_secs(3),
            sign: Duration::from_secs(20),
        },
    };
    let updater = if build.fault == Fault::FromBeforeTheUpdater { None } else { launch(app) };
    if updater.is_none() && build.fault != Fault::FromBeforeTheUpdater {
        // Of no note when this was the helper, which has an argument
        if std::env::args().len() == 1 {
            tell(Event::ExitedAtOnce);
        }
        return;
    }

    // Known to macOS as an app, so that opening it again finds this copy
    #[cfg(target_os = "macos")]
    let mac_app = mac_app::MacApp::start();
    // As the real apps have: a second copy would fail here
    let _only = InstanceLock::acquire(&folders.0.join("notes.lock")).expect("the only copy running");
    tell(Event::Starting { build: build.build, data: data_bytes(&folders.data()) });
    let notes = match open_notes(&folders.data(), &build) {
        Ok(notes) => notes,
        Err(err) => {
            tell(Event::CannotOpenData { build: build.build, reason: err.to_string() });
            std::process::exit(1);
        }
    };
    match build.fault {
        // By a signal, but one that leaves no crash report on the machine
        Fault::CrashesAtStart => {
            let _ = std::process::Command::new("kill").args(["-KILL", &std::process::id().to_string()]).status();
        }
        Fault::HangsAtStart => loop {
            std::thread::sleep(Duration::from_secs(1));
        },
        Fault::CannotSayItIsUp => {
            // A folder where that file goes
            let updates = folders.installed().with_file_name(format!(".{}-updates", layout::FOLDER));
            std::fs::create_dir_all(updates.join("build-that-is-up/in-the-way")).unwrap();
        }
        Fault::None | Fault::MigrationFails | Fault::FromBeforeTheUpdater | Fault::RefusesToQuit => {}
    }
    // Before it says that it is up: from then on the tests tell it what to do
    let mut done = std::fs::read_to_string(folders.commands()).unwrap_or_default().lines().count();
    if let Some(updater) = &updater {
        updater.report_up();
        assert_eq!(updater.is_on_trial(), matches!(build.fault, Fault::CannotSayItIsUp));
    }
    tell(Event::Up {
        build: build.build,
        notes: read_notes(&notes, build.data_version).unwrap(),
        update: updater.as_ref().map_or("no updater".into(), |updater| in_words(&updater.state())),
    });
    let quit = |notes: Connection| {
        notes.close().unwrap();
        tell(Event::Quit { build: build.build, data: data_bytes(&folders.data()) });
    };

    loop {
        std::thread::sleep(Duration::from_millis(10));
        #[cfg(target_os = "macos")]
        if mac_app.is_asked_to_quit() {
            tell(Event::AskedToQuit);
            if build.fault != Fault::RefusesToQuit {
                return quit(notes);
            }
        }
        let commands = std::fs::read_to_string(folders.commands()).unwrap_or_default();
        for command in commands.lines().skip(done) {
            done += 1;
            if command == "quit" {
                return quit(notes);
            }
            let updater = updater.as_ref().expect("an updater, for all commands but quit");
            match command {
                "check" => tell(Event::Checked { result: check(updater) }),
                "restart" => {
                    let result = updater.restart_into_update();
                    tell(Event::Restarting {
                        result: result.map_or_else(|err| err.to_string(), |()| "waiting".into()),
                    });
                }
                "failure was shown" => updater.report_failure_shown(),
                other => panic!("no command {other:?}"),
            }
        }
    }
}

/// The app's folder this program is in, wherever that is
fn installed_folder() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    Some(program.ancestors().find(|folder| folder.join(layout::PROGRAM) == program)?.to_path_buf())
}

/// From the `build.json` in that folder
fn build_info() -> Option<BuildInfo> {
    let build: Build = serde_json::from_slice(&std::fs::read(installed_folder()?.join(layout::BUILD)).ok()?).ok()?;
    if build.fault == Fault::FromBeforeTheUpdater {
        return None;
    }
    Some(BuildInfo {
        app: "notes",
        build: Some(build.build),
        version: "0.1.0",
        data_version: build.data_version,
        oldest_data_version: 1,
        data_paths: &[],
    })
}

fn check(updater: &Updater) -> String {
    updater.check().map_or_else(|err| format!("error: {err}"), |state| in_words(&state))
}

fn in_words(state: &UpdateState) -> String {
    match state {
        UpdateState::Nothing => "nothing".into(),
        UpdateState::Downloading { release, .. } => format!("downloading {}", release.build),
        UpdateState::Ready(release) => format!("ready {} {}", release.build, release.notes.join(", ")),
        UpdateState::CannotSign(failure) => format!("cannot sign {} {}", failure.build, failure.reason),
        UpdateState::LastUpdateFailed(failure) => format!("failed {} {}", failure.build, failure.reason),
    }
}
