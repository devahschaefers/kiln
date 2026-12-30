//! An app's data as it was before a new build changed it.

use crate::disk::{copy_all, create_private_folder, move_all, remove_all};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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
    /// `None`: there was nothing there, nor will there be when it is put back
    copy: Option<PathBuf>,
}

impl DataCopy {
    /// Copy the data into `folder`, which this creates. When it fails,
    /// `folder` is gone again.
    pub fn make(data_paths: &[PathBuf], folder: PathBuf) -> io::Result<DataCopy> {
        remove_all(&folder)?;
        create_private_folder(&folder)?;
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

    /// Replace the data with the copy. The answer is the folder the replaced
    /// data is in, if there was any: nothing else has it. When it fails, what
    /// wasn't put back is kept in the folder the error names.
    pub fn put_back(self) -> Result<Option<PathBuf>, String> {
        // Before anything is replaced by it
        let missing = self.paths.iter().filter_map(|path| path.copy.as_ref()).find(|copy| !is_there(copy));
        let begun = match missing {
            Some(copy) => Err(io::Error::other(format!("{} is gone", copy.display()))),
            None => self.write_being_put_back(),
        };
        self.finish(begun)
    }

    /// Finish putting the data back if a crash or a power cut stopped it: the
    /// data may be half there. `None`: there was nothing to finish. It is an
    /// error if somebody used the data since: then that is the data they know.
    pub fn finish_putting_back(folder: PathBuf) -> Option<Result<Option<PathBuf>, String>> {
        let file = folder.join(BEING_PUT_BACK);
        let json = fs::read(&file).ok()?;
        let _ = create_private_folder(&folder);
        let paths = serde_json::from_slice(&json).map_err(io::Error::from);
        let (paths, readable) = paths.map_or_else(|err| (Vec::new(), Err(err)), |paths| (paths, Ok(())));
        let data = DataCopy { folder, paths };
        let begun = readable.and_then(|()| fs::metadata(file)?.modified()).and_then(|begun| {
            let is_used = data.paths.iter().any(|path| is_written_since(&path.original, begun));
            if is_used {
                Err(io::Error::other("it was used since"))
            } else {
                Ok(())
            }
        });
        Some(data.finish(begun))
    }

    fn write_being_put_back(&self) -> io::Result<()> {
        let file = self.folder.join(BEING_PUT_BACK);
        kiln_core::fs::write_atomic(&file, &serde_json::to_vec(&self.paths)?)?;
        // On the disk before the data is touched
        File::open(file)?.sync_all()?;
        File::open(&self.folder)?.sync_all()
    }

    /// Put back what isn't yet, if all went well so far
    fn finish(self, so_far: io::Result<()>) -> Result<Option<PathBuf>, String> {
        let replaced = self.unused_folder("data-replaced");
        let put_back = |path: &CopiedPath| {
            if path.copy.as_ref().is_some_and(|copy| !is_there(copy)) {
                // Moved into place already
                return Ok(());
            }
            if is_there(&path.original) {
                create_private_folder(&replaced)?;
                // Under its whole path, which says where it was and is no other's
                let kept = replaced.join(path.original.strip_prefix("/").unwrap_or(&path.original));
                fs::create_dir_all(kept.parent().unwrap_or(&replaced))?;
                move_all(&path.original, &kept)?;
            }
            path.copy.as_ref().map_or(Ok(()), |copy| move_all(copy, &path.original))
        };
        let put_back = so_far
            .and_then(|()| self.paths.iter().try_for_each(put_back))
            // First of all, or it would be put back once more over newer data
            .and_then(|()| fs::remove_file(self.folder.join(BEING_PUT_BACK)));
        let replaced = Some(replaced).filter(|folder| folder.exists());
        let Err(err) = put_back else {
            let _ = remove_all(&self.folder);
            return Ok(replaced);
        };
        // Under a name nothing cleans up
        let kept = self.unused_folder("data-not-put-back");
        let kept = if fs::rename(&self.folder, &kept).is_ok() { kept } else { self.folder };
        let replaced = replaced.map(|folder| format!("what was there is in {}, and ", folder.display()));
        let replaced = replaced.unwrap_or_default();
        Err(format!("the data could not be put back ({err}); {replaced}its copy is in {}", kept.display()))
    }

    /// `<name>-<time>`, beside the copy
    fn unused_folder(&self, name: &str) -> PathBuf {
        unused_folder_beside(&self.folder, name)
    }

    pub fn discard(self) {
        let _ = remove_all(&self.folder);
    }
}

/// Give the copy in `folder` a name that nothing cleans up, as somebody may
/// need it: the folder it is in then. `None`: there is no copy.
pub(crate) fn keep_copy(folder: &Path) -> io::Result<Option<PathBuf>> {
    let kept = unused_folder_beside(folder, "data-kept");
    match fs::rename(folder, &kept) {
        Ok(()) => Ok(Some(kept)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn unused_folder_beside(copy: &Path, name: &str) -> PathBuf {
    let folder = |time: u64| copy.with_file_name(format!("{name}-{time}"));
    (kiln_core::time::now_secs()..).map(folder).find(|folder| !is_there(folder)).expect("time goes on")
}

fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Was a file written there after `time`? Not counting SQLite's `-shm`, which
/// the system may still write out after the program that had it open has ended.
fn is_written_since(path: &Path, time: SystemTime) -> bool {
    let Ok(about) = fs::symlink_metadata(path) else { return false };
    if about.is_dir() {
        let mut entries = fs::read_dir(path).into_iter().flatten().flatten();
        return entries.any(|entry| is_written_since(&entry.path(), time));
    }
    let is_shared_memory = path.as_os_str().to_string_lossy().ends_with("-shm");
    !is_shared_memory && about.modified().is_ok_and(|modified| modified > time)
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
    use std::os::unix::fs::PermissionsExt;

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

    /// All files under the folders the replaced data is kept in, by their path from the disk's root
    fn replaced_in(dir: &Path) -> Vec<(PathBuf, String)> {
        fn files(folder: &Path, root: &Path, found: &mut Vec<(PathBuf, String)>) {
            for entry in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
                if entry.is_dir() {
                    files(&entry, root, found);
                } else {
                    let original = Path::new("/").join(entry.strip_prefix(root).unwrap());
                    found.push((original, fs::read_to_string(&entry).unwrap()));
                }
            }
        }
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).unwrap().map(|entry| entry.unwrap()) {
            if entry.file_name().to_string_lossy().starts_with("data-replaced-") {
                files(&entry.path(), &entry.path(), &mut found);
            }
        }
        found.sort();
        found
    }

    #[test]
    fn what_the_new_build_wrote_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let at = |name: &str| root.join(name);
        fs::create_dir(at("folder")).unwrap();
        fs::write(at("folder/a"), "a").unwrap();
        let copy = DataCopy::make(&[at("folder"), at("absent")], at("copy")).unwrap();
        fs::write(at("folder/a"), "changed").unwrap();
        fs::write(at("absent"), "new").unwrap();
        copy.put_back().unwrap();
        assert_eq!(fs::read(at("folder/a")).unwrap(), b"a");
        assert!(!at("absent").exists());
        assert_eq!(replaced_in(&root), [(at("absent"), "new".into()), (at("folder/a"), "changed".into())]);
    }

    /// Putting it back was cut short, and somebody went on working with the data that was there
    #[test]
    fn data_that_was_used_since_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir(at("folder")).unwrap();
        fs::write(at("folder/a"), "a").unwrap();
        let copy = DataCopy::make(&[at("folder")], at("copy")).unwrap();
        copy.write_being_put_back().unwrap();
        fs::write(at("folder/a"), "weeks of work").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        File::options().write(true).open(at("folder/a")).unwrap().set_modified(later).unwrap();
        let reason = DataCopy::finish_putting_back(at("copy")).unwrap().unwrap_err();
        assert_eq!(fs::read(at("folder/a")).unwrap(), b"weeks of work");
        let kept = Path::new(reason.rsplit(' ').next().unwrap());
        assert_eq!(fs::read(kept.join("0/a")).unwrap(), b"a", "{reason}");
        // And it is not begun again
        assert!(!at("copy").exists());
    }

    /// The original may be in a folder nobody else can look into, unlike the app
    #[test]
    fn only_the_user_can_look_into_the_copies() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let open_to_all = |path: &Path| fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        let is_private = |name: &str| {
            let folder = fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap());
            let folder = folder.filter(|folder| folder.file_name().to_string_lossy().starts_with(name)).last().unwrap();
            assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o777, 0o700, "{name}");
        };
        fs::write(at("a"), "a").unwrap();
        // One that is there already
        fs::create_dir(at("copy")).unwrap();
        open_to_all(&at("copy"));
        let copy = DataCopy::make(&[at("a")], at("copy")).unwrap();
        is_private("copy");
        copy.put_back().unwrap();
        is_private("data-replaced-");
        // One that a build from before this left, and that can't be put back
        fs::create_dir(at("copy")).unwrap();
        open_to_all(&at("copy"));
        fs::write(at("copy").join(BEING_PUT_BACK), "damaged").unwrap();
        DataCopy::finish_putting_back(at("copy")).unwrap().unwrap_err();
        is_private("data-not-put-back-");
    }

    /// Cut short at each point: before anything, with a path deleted, and with
    /// one moved into place, from the same disk or from another
    #[test]
    fn putting_back_is_finished_after_a_power_cut() {
        for done in 0..4 {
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
            match done {
                2 => fs::rename(at("copy/0"), at("x.db")).unwrap(),
                // As `move_all` does then
                3 => {
                    copy_all(&at("copy/0"), &at("x.db")).unwrap();
                    fs::remove_file(at("copy/0")).unwrap();
                }
                _ => {}
            }
            assert!(DataCopy::finish_putting_back(at("copy")).unwrap().is_ok());
            let data = (fs::read(at("x.db")).unwrap(), fs::read(at("x.db-wal")).unwrap());
            assert_eq!(data, (b"db".into(), b"wal".into()), "{done}");
            assert!(!at("x.db-shm").exists() && !at("copy").exists());
            assert_eq!(DataCopy::finish_putting_back(at("copy")), None);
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
