//! What the test app and its tests both know. The app keeps notes in SQLite.
//! Its folder holds the program and `build.json`, so one program serves as
//! every build; on macOS it is a bundle. It does what the tests write in `commands` and tells what
//! happened in `events`.

use kiln_sqlite::rusqlite::{self, Connection};
use kiln_sqlite::{migrate, Marker, MigrateError, Migrations, Step};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The folder everything of one test is in
pub const TEST_FOLDER: &str = "KILN_UPDATE_TEST_FOLDER";

/// The app's folder, and where things are in it
#[cfg(not(target_os = "macos"))]
pub mod layout {
    pub const FOLDER: &str = "notes";
    pub const PROGRAM: &str = "notes";
    pub const BUILD: &str = "build.json";
    pub const BUILD_INFO: &str = "build-info.json";
}
#[cfg(target_os = "macos")]
pub mod layout {
    pub const FOLDER: &str = "Notes.app";
    pub const PROGRAM: &str = "Contents/MacOS/notes";
    pub const BUILD: &str = "Contents/Resources/build.json";
    pub const BUILD_INFO: &str = "Contents/Resources/build-info.json";
}

/// `build.json`: which build this is, and what is wrong with it
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Build {
    pub build: u64,
    pub data_version: u32,
    pub fault: Fault,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    #[default]
    None,
    /// Its last migration fails half way
    MigrationFails,
    /// It crashes once its data is up to date
    CrashesAtStart,
    /// It hangs once its data is up to date
    HangsAtStart,
    /// It comes up, but can't write the file that says so
    CannotSayItIsUp,
    /// It was built before there was an updater: it can't say when it is up,
    /// doesn't know `--build-info`, and its bundle doesn't say either
    FromBeforeTheUpdater,
    /// It stays open when macOS asks it to quit, as with unsaved work
    RefusesToQuit,
}

/// One line of `events`
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// Before the data is opened; `data` is [`data_bytes`]
    Starting {
        build: u64,
        data: String,
    },
    /// Data open, and the updater told so
    Up {
        build: u64,
        notes: Vec<String>,
        update: String,
    },
    /// The answer to a `check`: the state after it, or the error
    Checked {
        result: String,
    },
    /// The helper is waiting, or why not
    Restarting {
        result: String,
    },
    /// Data closed
    Quit {
        build: u64,
        data: String,
    },
    /// macOS did, as for Quit in the Dock's menu
    AskedToQuit,
    /// `launch` said to
    ExitedAtOnce,
    CannotOpenData {
        build: u64,
        reason: String,
    },
}

pub struct TestFolders(pub PathBuf);

impl TestFolders {
    pub fn installed(&self) -> PathBuf {
        self.0.join("programs").join(layout::FOLDER)
    }

    pub fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    pub fn registry(&self) -> PathBuf {
        self.0.join("registry")
    }

    /// Which registry the app asks: its address, and its public key on the
    /// next line
    pub fn registry_to_ask(&self) -> PathBuf {
        self.0.join("registry-to-ask")
    }

    pub fn commands(&self) -> PathBuf {
        self.0.join("commands")
    }

    pub fn events(&self) -> PathBuf {
        self.0.join("events")
    }
}

/// Write the app's folder for this build, around the test app's `program`
pub fn write_app(program: &Path, folder: &Path, build: &Build) {
    for file in [layout::PROGRAM, layout::BUILD] {
        fs::create_dir_all(folder.join(file).parent().unwrap()).unwrap();
    }
    fs::copy(program, folder.join(layout::PROGRAM)).unwrap();
    fs::write(folder.join(layout::BUILD), serde_json::to_vec(build).unwrap()).unwrap();
    let Build { build: number, data_version, fault } = build;
    if *fault != Fault::FromBeforeTheUpdater {
        let info = format!(
            r#"{{"app":"notes","build":{number},"version":"0.{number}","data_version":{data_version},"oldest_data_version":1}}"#
        );
        fs::write(folder.join(layout::BUILD_INFO), info).unwrap();
    }
    if cfg!(target_os = "macos") {
        fs::write(folder.join("Contents/Info.plist"), INFO_PLIST.replace("@BUILD@", &number.to_string())).unwrap();
        sign(folder, "dev.kiln.Notes");
    }
}

/// `LSUIElement`: not in the Dock
const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>notes</string>
<key>CFBundleIdentifier</key><string>dev.kiln.Notes</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.@BUILD@</string>
<key>CFBundleVersion</key><string>@BUILD@</string>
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

/// Every file of the data, with all its bytes
pub fn data_bytes(folder: &Path) -> String {
    let mut files: Vec<_> = fs::read_dir(folder).into_iter().flatten().map(|entry| entry.unwrap().path()).collect();
    files.sort();
    let file = |path: &PathBuf| {
        let bytes = fs::read(path).unwrap_or_default();
        // The big file is all zeros
        let bytes = if bytes.len() < 1 << 20 { format!("{bytes:?}") } else { bytes.len().to_string() };
        format!("{}: {bytes}\n", path.file_name().unwrap_or_default().display())
    };
    files.iter().map(file).collect()
}

/// The notes, brought up to date for this build
pub fn open_notes(data: &Path, build: &Build) -> Result<Connection, MigrateError<rusqlite::Error>> {
    let options = kiln_sqlite::Options::default();
    let (mut notes, _) = kiln_sqlite::open(&data.join("notes.db"), &options)?;
    let second = match build.fault {
        Fault::MigrationFails => "ALTER TABLE note RENAME TO old_note; INSERT INTO nowhere VALUES (1);",
        _ => {
            "ALTER TABLE note RENAME TO old_note;
             CREATE TABLE note(id INTEGER PRIMARY KEY, title TEXT NOT NULL, length INTEGER NOT NULL);
             INSERT INTO note SELECT id, upper(text), length(text) FROM old_note;
             DROP TABLE old_note;"
        }
    };
    let steps =
        [(1, Step::Sql("CREATE TABLE note(id INTEGER PRIMARY KEY, text TEXT NOT NULL);")), (2, Step::Sql(second))];
    let latest = i64::from(build.data_version);
    let steps = &steps[..build.data_version as usize];
    migrate(&mut notes, &Migrations::new(Marker::UserVersion, latest, steps))?;
    Ok(notes)
}

/// `1 milk` in data version 1, `1 MILK 4` in 2
pub fn read_notes(notes: &Connection, data_version: u32) -> rusqlite::Result<Vec<String>> {
    let columns = if data_version == 1 { "id || ' ' || text" } else { "id || ' ' || title || ' ' || length" };
    let mut rows = notes.prepare(&format!("SELECT {columns} FROM note ORDER BY id"))?;
    let rows = rows.query_map([], |row| row.get(0))?;
    rows.collect()
}
