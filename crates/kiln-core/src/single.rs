//! One copy of an app at a time: an OS lock on a file, held for the life of
//! the process and let go by the OS when it ends (even by a crash).
//!
//! Where the lock file lives and what the app says to a second copy are the
//! app's.

use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// Hold this for as long as the app runs
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// Why the lock wasn't taken
#[derive(Debug)]
pub enum LockError {
    /// The lock file couldn't be created or opened
    Create { path: PathBuf, err: io::Error },
    /// Another process holds the lock: another copy is running
    Held,
    /// Locking failed for another reason
    Lock(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::Create { path, err } => write!(f, "cannot create {}: {err}", path.display()),
            LockError::Held => f.write_str("another copy is already running"),
            LockError::Lock(err) => write!(f, "cannot lock: {err}"),
        }
    }
}

impl std::error::Error for LockError {}

impl InstanceLock {
    /// Create (or open) `path` and take its lock without waiting
    pub fn acquire(path: &Path) -> Result<InstanceLock, LockError> {
        let file = File::create(path).map_err(|err| LockError::Create { path: path.to_path_buf(), err })?;
        match file.try_lock() {
            Ok(()) => Ok(InstanceLock { _file: file }),
            Err(std::fs::TryLockError::WouldBlock) => Err(LockError::Held),
            Err(std::fs::TryLockError::Error(err)) => Err(LockError::Lock(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_is_refused_until_the_first_ends() {
        let dir = crate::fs::tests::scratch("single");
        let path = dir.join("app.lock");
        let first = InstanceLock::acquire(&path).unwrap();
        // A second open of the file, as a second process would make
        assert!(matches!(InstanceLock::acquire(&path), Err(LockError::Held)));
        drop(first);
        let again = InstanceLock::acquire(&path).unwrap();
        drop(again);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_folder_says_where() {
        let err = InstanceLock::acquire(Path::new("/nonexistent-kiln-dir/app.lock")).unwrap_err();
        assert!(err.to_string().starts_with("cannot create /nonexistent-kiln-dir/app.lock: "), "{err}");
    }
}
