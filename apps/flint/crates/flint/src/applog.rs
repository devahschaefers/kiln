//! Flint opened as an app (from Finder or the Dock) has no terminal, so its
//! output would be lost. Then stderr, which carries the log and any panic,
//! goes to ~/Library/Logs/Flint/flint.log instead (`<FLINT_DB>.log` for a
//! test mailbox); the run before is kept as flint.previous.log. macOS only;
//! elsewhere the log stays on stderr. (The steps are `kiln_core::log`'s.)

use kiln_core::log::{in_app_bundle, Capture, Setup};
use std::path::PathBuf;

/// Flint's logging: `info` by default; any executable inside an `.app`
/// bundle (one under `target/` too) writes the file, which takes all of
/// stderr and is appended to
pub fn setup() -> Setup<'static> {
    Setup::new("info")
        .file(cfg!(target_os = "macos").then(path))
        .is_app(in_app_bundle)
        .capture(Capture::Stdio)
        .append(true)
}

fn path() -> PathBuf {
    match flint_core::DIRS.profile() {
        Some(db) => {
            let mut p = db.into_os_string();
            p.push(".log");
            PathBuf::from(p)
        }
        None => flint_core::DIRS.log_dir().join("flint.log"),
    }
}
