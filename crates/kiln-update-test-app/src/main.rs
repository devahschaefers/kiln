//! The test app: see the library beside it.

use kiln_core::single::InstanceLock;
use kiln_update::{launch, InstalledApp, RegistrySource, TimeLimits, UpdateState, Updater};
use kiln_update_test_app::{data_bytes, layout, open_notes, read_notes, Build, Event, Fault, TestFolders, TEST_FOLDER};
use std::io::Write;
use std::time::Duration;

#[cfg(target_os = "macos")]
#[link(name = "AppKit", kind = "framework")]
extern "C" {
    fn NSApplicationLoad() -> bool;
}

fn main() {
    let folders = TestFolders(std::env::var_os(TEST_FOLDER).expect("run by the tests").into());
    let tell = |event: Event| {
        let mut events = std::fs::OpenOptions::new().create(true).append(true).open(folders.events()).unwrap();
        events.write_all(format!("{}\n", serde_json::to_string(&event).unwrap()).as_bytes()).unwrap();
    };
    let json = std::fs::read(folders.installed().join(layout::BUILD)).unwrap();
    let build: Build = serde_json::from_slice(&json).unwrap();
    let registry = std::fs::read_to_string(folders.registry_address())
        .unwrap_or_else(|_| folders.registry().display().to_string());
    let Some(updater) = launch(InstalledApp {
        id: "notes".into(),
        build: build.build,
        data_version: build.data_version,
        folder: folders.installed(),
        data_paths: vec![folders.data()],
        registry: RegistrySource::parse(&registry),
        time_limits: TimeLimits {
            quit: Duration::from_secs(2),
            start: Duration::from_secs(3),
            start_with_data_change: Duration::from_secs(3),
        },
    }) else {
        // Of no note when this was the helper, which has an argument
        if std::env::args().len() == 1 {
            tell(Event::ExitedAtOnce);
        }
        return;
    };

    // Known to macOS as an app, so that opening it again finds this copy.
    // SAFETY: called once, on the main thread
    #[cfg(target_os = "macos")]
    unsafe {
        NSApplicationLoad()
    };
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
        Fault::None | Fault::MigrationFails => {}
    }
    updater.is_up();
    tell(Event::Up {
        build: build.build,
        notes: read_notes(&notes, build.data_version).unwrap(),
        update: in_words(&updater.state()),
    });

    let mut done = std::fs::read_to_string(folders.commands()).unwrap_or_default().lines().count();
    loop {
        std::thread::sleep(Duration::from_millis(10));
        let commands = std::fs::read_to_string(folders.commands()).unwrap_or_default();
        for command in commands.lines().skip(done) {
            done += 1;
            match command {
                "check" => tell(Event::Checked { result: check(&updater) }),
                "restart" => {
                    let result = updater.restart_into_update();
                    tell(Event::Restarting {
                        result: result.map_or_else(|err| err.to_string(), |()| "waiting".into()),
                    });
                }
                "failure was shown" => updater.failure_was_shown(),
                "quit" => {
                    notes.close().unwrap();
                    tell(Event::Quit { build: build.build, data: data_bytes(&folders.data()) });
                    return;
                }
                other => panic!("no command {other:?}"),
            }
        }
    }
}

fn check(updater: &Updater) -> String {
    updater.check().map_or_else(|err| format!("error: {err}"), |state| in_words(&state))
}

fn in_words(state: &UpdateState) -> String {
    match state {
        UpdateState::Nothing => "nothing".into(),
        UpdateState::Downloading { release, .. } => format!("downloading {}", release.build),
        UpdateState::Ready(release) => format!("ready {} {}", release.build, release.notes.join(", ")),
        UpdateState::LastUpdateFailed(failure) => format!("failed {} {}", failure.build, failure.reason),
    }
}
