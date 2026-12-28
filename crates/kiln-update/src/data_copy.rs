//! An app's data as it was before a new build changed it.

use crate::disk::{copy_all, remove_all};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A copy of an app's data, made while the app is closed
pub(crate) struct DataCopy {
    folder: PathBuf,
    paths: Vec<CopiedPath>,
}

struct CopiedPath {
    original: PathBuf,
    /// `None`: there was nothing there, so putting it back deletes it
    copy: Option<PathBuf>,
}

impl DataCopy {
    /// Copy the data into `folder`, which this creates. When it fails,
    /// `folder` is gone again.
    pub fn make(data_paths: &[PathBuf], folder: PathBuf) -> io::Result<DataCopy> {
        remove_all(&folder)?;
        fs::create_dir_all(&folder)?;
        let mut data = DataCopy { folder, paths: Vec::new() };
        for path in data_paths.iter().flat_map(|path| with_sqlite_files(path)) {
            if let Err(err) = data.add(&path) {
                let _ = remove_all(&data.folder);
                return Err(err);
            }
        }
        Ok(data)
    }

    fn add(&mut self, path: &Path) -> io::Result<()> {
        // Where a link leads: the link itself stays
        let original = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let copy = self.folder.join(self.paths.len().to_string());
        let copy = match copy_all(&original, &copy) {
            Ok(()) => Some(copy),
            Err(err) if err.kind() == io::ErrorKind::NotFound && !original.exists() => None,
            Err(err) => return Err(err),
        };
        self.paths.push(CopiedPath { original, copy });
        Ok(())
    }

    /// Replace the data with the copy. When it fails, what wasn't put back is
    /// kept in the folder the error names.
    pub fn put_back(self) -> Result<(), String> {
        let put_back = |path: &CopiedPath| {
            remove_all(&path.original)?;
            match &path.copy {
                None => Ok(()),
                Some(copy) => match fs::rename(copy, &path.original) {
                    Err(err) if err.kind() == io::ErrorKind::CrossesDevices => copy_all(copy, &path.original),
                    moved => moved,
                },
            }
        };
        let Err(err) = self.paths.iter().try_for_each(put_back) else {
            let _ = remove_all(&self.folder);
            return Ok(());
        };
        // Under a name nothing cleans up
        let kept = self.folder.with_file_name(format!("data-not-put-back-{}", kiln_core::time::now_secs()));
        let kept = if fs::rename(&self.folder, &kept).is_ok() { kept } else { self.folder };
        Err(format!("the data could not be put back ({err}); its copy is in {}", kept.display()))
    }

    pub fn discard(self) {
        let _ = remove_all(&self.folder);
    }
}

/// A file, and those SQLite keeps beside it when it is a database: without
/// its `-wal` a database may miss its last changes, and with another one's it
/// is damaged
fn with_sqlite_files(path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![path.to_path_buf()];
    if !path.is_dir() {
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut beside = path.as_os_str().to_owned();
            beside.push(suffix);
            paths.push(beside.into());
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_back_is_what_was_there_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir(at("real")).unwrap();
        fs::write(at("real/a"), b"a").unwrap();
        std::os::unix::fs::symlink("real", at("linked")).unwrap();
        fs::write(at("x.db"), b"db").unwrap();
        fs::write(at("x.db-wal"), b"wal").unwrap();
        let copy = DataCopy::make(&[at("linked"), at("x.db"), at("absent")], at("copy")).unwrap();

        fs::write(at("real/a"), b"changed").unwrap();
        fs::write(at("real/new"), b"new").unwrap();
        fs::write(at("x.db"), b"changed").unwrap();
        fs::remove_file(at("x.db-wal")).unwrap();
        fs::write(at("x.db-shm"), b"new").unwrap();
        fs::write(at("absent"), b"new").unwrap();
        copy.put_back().unwrap();
        assert_eq!(fs::read(at("real/a")).unwrap(), b"a");
        assert_eq!((fs::read(at("x.db")).unwrap(), fs::read(at("x.db-wal")).unwrap()), (b"db".into(), b"wal".into()));
        for gone in ["real/new", "x.db-shm", "absent", "copy"] {
            assert!(!at(gone).exists(), "{gone}");
        }
        assert!(fs::symlink_metadata(at("linked")).unwrap().is_symlink());
    }

    /// (On a Mac there is always room: this very file is cloned)
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn no_room_is_told_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // Longer than any disk, and taking no space on this one
        fs::File::create(dir.path().join("big")).unwrap().set_len(1 << 42).unwrap();
        let err = DataCopy::make(&[dir.path().join("big")], dir.path().join("copy")).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        assert!(!dir.path().join("copy").exists());
    }

    #[test]
    fn data_that_cannot_be_put_back_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("parent")).unwrap();
        let path = dir.path().join("parent/data");
        fs::write(&path, b"data").unwrap();
        let copy = DataCopy::make(std::slice::from_ref(&path), dir.path().join("copy")).unwrap();
        fs::remove_dir_all(dir.path().join("parent")).unwrap();
        let reason = copy.put_back().unwrap_err();
        let kept = reason.rsplit(' ').next().unwrap();
        assert_eq!(fs::read(Path::new(kept).join("0")).unwrap(), b"data", "{reason}");
    }
}
