//! Test databases (feature `testing`).

use std::path::{Path, PathBuf};

/// A database path in a fresh temporary folder, removed (with the database,
/// its WAL and anything else in it) when this is dropped
pub struct TempDb {
    pub dir: tempfile::TempDir,
    /// `<dir>/<name>`; nothing is created there
    pub path: PathBuf,
}

impl TempDb {
    /// In the system's temporary folder (`$TMPDIR`)
    pub fn new(name: &str) -> TempDb {
        TempDb::from_dir(tempfile::tempdir().expect("temporary folder"), name)
    }

    /// Under `parent` (say `env!("CARGO_TARGET_TMPDIR")`, to stay on the
    /// build's disk)
    pub fn new_in(parent: impl AsRef<Path>, name: &str) -> TempDb {
        std::fs::create_dir_all(parent.as_ref()).expect("parent folder");
        TempDb::from_dir(tempfile::tempdir_in(parent).expect("temporary folder"), name)
    }

    fn from_dir(dir: tempfile::TempDir, name: &str) -> TempDb {
        let path = dir.path().join(name);
        TempDb { dir, path }
    }
}
