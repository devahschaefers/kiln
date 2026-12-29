//! An app's data as it was before a new build changed it.

use crate::disk::{copy_all, remove_all};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// In the copy's folder while the data is being put back: the [`CopiedPath`]s,
/// so that it can be finished if it is cut short
const BEING_PUT_BACK: &str = "being-put-back.json";

/// A copy of an app's data, made while the app is closed
pub(crate) struct DataCopy {
    folder: PathBuf,
    paths: Vec<CopiedPath>,
}

#[derive(Serialize, Deserialize)]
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
        // Where a link leads: the link itself stays, and SQLite's files are beside the database
        let originals = data_paths.iter().map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()));
        for path in originals.flat_map(|path| with_sqlite_files(&path)) {
            if let Err(err) = data.add(&path) {
                let _ = remove_all(&data.folder);
                return Err(err);
            }
        }
        Ok(data)
    }

    fn add(&mut self, original: &Path) -> io::Result<()> {
        let copy = self.folder.join(self.paths.len().to_string());
        let copy = match copy_all(original, &copy) {
            Ok(()) => Some(copy),
            Err(err) if err.kind() == io::ErrorKind::NotFound && !original.exists() => None,
            Err(err) => return Err(err),
        };
        self.paths.push(CopiedPath { original: original.to_path_buf(), copy });
        Ok(())
    }

    /// Was there no data to copy?
    pub fn is_empty(&self) -> bool {
        self.paths.iter().all(|path| path.copy.is_none())
    }

    /// Replace the data with the copy. When it fails, what wasn't put back is
    /// kept in the folder the error names.
    pub fn put_back(self) -> Result<(), String> {
        // Before anything is deleted for it
        let missing = self.paths.iter().filter_map(|path| path.copy.as_ref()).find(|copy| !is_there(copy));
        let begun = match missing {
            Some(copy) => Err(io::Error::other(format!("{} is gone", copy.display()))),
            None => self.write_being_put_back(),
        };
        self.finish(begun)
    }

    /// Finish putting the data back if a crash or a power cut stopped it: the
    /// data may be half there. Whether there was anything to finish.
    pub fn finish_putting_back(folder: PathBuf) -> Result<bool, String> {
        let Ok(json) = fs::read(folder.join(BEING_PUT_BACK)) else { return Ok(false) };
        let paths = serde_json::from_slice(&json).map_err(io::Error::from);
        let (paths, readable) = paths.map_or_else(|err| (Vec::new(), Err(err)), |paths| (paths, Ok(())));
        DataCopy { folder, paths }.finish(readable).map(|()| true)
    }

    fn write_being_put_back(&self) -> io::Result<()> {
        let file = self.folder.join(BEING_PUT_BACK);
        kiln_core::fs::write_atomic(&file, &serde_json::to_vec(&self.paths)?)?;
        // On the disk before the data is touched
        File::open(file)?.sync_all()?;
        File::open(&self.folder)?.sync_all()
    }

    /// Put back what isn't yet, if all went well so far
    fn finish(self, so_far: io::Result<()>) -> Result<(), String> {
        let put_back = |path: &CopiedPath| {
            let Some(copy) = &path.copy else { return remove_all(&path.original) };
            if !is_there(copy) {
                // Moved into place already
                return Ok(());
            }
            remove_all(&path.original)?;
            match fs::rename(copy, &path.original) {
                Err(err) if err.kind() == io::ErrorKind::CrossesDevices => copy_all(copy, &path.original),
                moved => moved,
            }
        };
        let put_back = so_far
            .and_then(|()| self.paths.iter().try_for_each(put_back))
            // First of all, or it would be put back once more over newer data
            .and_then(|()| fs::remove_file(self.folder.join(BEING_PUT_BACK)));
        let Err(err) = put_back else {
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

fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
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

    /// Cut short at each point: before anything, with a path deleted, and with
    /// one moved into place
    #[test]
    fn putting_back_is_finished_after_a_power_cut() {
        for done in 0..3 {
            let dir = tempfile::tempdir().unwrap();
            let at = |name: &str| dir.path().join(name);
            fs::write(at("x.db"), b"db").unwrap();
            fs::write(at("x.db-wal"), b"wal").unwrap();
            let copy = DataCopy::make(&[at("x.db")], at("copy")).unwrap();
            fs::write(at("x.db"), b"changed").unwrap();
            fs::write(at("x.db-wal"), b"changed").unwrap();
            fs::write(at("x.db-shm"), b"new").unwrap();
            copy.write_being_put_back().unwrap();
            if done > 0 {
                fs::remove_file(at("x.db")).unwrap();
            }
            if done > 1 {
                fs::rename(at("copy/0"), at("x.db")).unwrap();
            }
            assert_eq!(DataCopy::finish_putting_back(at("copy")), Ok(true));
            let data = (fs::read(at("x.db")).unwrap(), fs::read(at("x.db-wal")).unwrap());
            assert_eq!(data, (b"db".into(), b"wal".into()), "{done}");
            assert!(!at("x.db-shm").exists() && !at("copy").exists());
            assert_eq!(DataCopy::finish_putting_back(at("copy")), Ok(false));
        }
    }

    #[test]
    fn a_linked_database_has_its_own_wal_back() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir(at("real")).unwrap();
        fs::write(at("real/y.db"), b"db").unwrap();
        std::os::unix::fs::symlink("real/y.db", at("x.db")).unwrap();
        let copy = DataCopy::make(&[at("x.db")], at("copy")).unwrap();
        fs::write(at("real/y.db"), b"changed").unwrap();
        fs::write(at("real/y.db-wal"), b"new").unwrap();
        copy.put_back().unwrap();
        assert_eq!(fs::read(at("x.db")).unwrap(), b"db");
        assert!(!at("real/y.db-wal").exists());
    }

    /// The data stays, and so does what is left of the copy
    #[test]
    fn a_copy_that_is_not_whole_is_not_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::write(at("a"), b"a").unwrap();
        fs::write(at("b"), b"b").unwrap();
        let copy = DataCopy::make(&[at("a"), at("b")], at("copy")).unwrap();
        // `b`, after `a` and the three places for SQLite's files
        fs::remove_file(at("copy/4")).unwrap();
        let reason = copy.put_back().unwrap_err();
        assert_eq!((fs::read(at("a")).unwrap(), fs::read(at("b")).unwrap()), (b"a".into(), b"b".into()));
        let kept = reason.rsplit(' ').next().unwrap();
        assert_ne!(Path::new(kept), at("copy"), "{reason}");
        assert_eq!(fs::read(Path::new(kept).join("0")).unwrap(), b"a");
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
