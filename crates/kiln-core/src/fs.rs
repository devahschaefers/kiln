//! Writing a file whole: a temporary file, then a rename over the target, so
//! a crash mid-write never leaves half a file and a reader sees the old file
//! or the new one.
//!
//! [`write_atomic`] is the usual case. [`AtomicWrite`] changes how the
//! temporary file is named, or runs a step on it before the rename (Flint
//! quarantines downloads there).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Write `bytes` to `path` whole (see [`AtomicWrite`] for the steps)
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    AtomicWrite::new().write(path, bytes)
}

/// How to write a file whole:
/// 1. create the target's folder;
/// 2. write `bytes` to a temporary file (named by [`temp`](Self::temp), by
///    default [`pid_seq_temp`]: beside the target, unique in this process);
/// 3. run [`before_rename`](Self::before_rename) on it;
/// 4. rename it over the target, removing it if that fails.
///
/// An error from creating the folder or writing the temporary file is
/// returned as it is (a temporary file a failed write left behind stays).
#[derive(Clone, Copy, Debug)]
pub struct AtomicWrite {
    temp: fn(&Path) -> PathBuf,
    before_rename: fn(&Path),
}

impl Default for AtomicWrite {
    fn default() -> Self {
        AtomicWrite::new()
    }
}

impl AtomicWrite {
    pub const fn new() -> AtomicWrite {
        AtomicWrite { temp: pid_seq_temp, before_rename: |_| {} }
    }

    /// Name the temporary file for a target (it should be in the target's
    /// folder, so the rename stays on one file system)
    pub const fn temp(mut self, name: fn(&Path) -> PathBuf) -> AtomicWrite {
        self.temp = name;
        self
    }

    /// Run this on the finished temporary file, before it is renamed into place
    pub const fn before_rename(mut self, step: fn(&Path)) -> AtomicWrite {
        self.before_rename = step;
        self
    }

    pub fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = (self.temp)(path);
        std::fs::write(&tmp, bytes)?;
        (self.before_rename)(&tmp);
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

/// `<target without its extension>.<pid>.<n>.tmp` beside the target, `n`
/// counting up in this process, so two writers never share a temporary file
/// (`recent.json` → `recent.4242.0.tmp`)
pub fn pid_seq_temp(path: &Path) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    path.with_extension(format!("{}.{n}.tmp", std::process::id()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fresh, empty folder for one test (removed by the test)
    pub(crate) fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kiln-core-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn writes_whole_and_replaces() {
        let dir = scratch("fs-write");
        let path = dir.join("nested/state.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let left: Vec<_> = std::fs::read_dir(dir.join("nested")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["state.json"], "no temporary file is left");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn temp_names_are_unique_and_beside_the_target() {
        let a = pid_seq_temp(Path::new("/d/recent.json"));
        let b = pid_seq_temp(Path::new("/d/recent.json"));
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(Path::new("/d")));
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with(&format!("recent.{}.", std::process::id())) && name.ends_with(".tmp"), "{name}");
    }

    #[test]
    fn custom_temp_and_a_step_before_the_rename() {
        static SEEN: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
        let dir = scratch("fs-custom");
        let write = AtomicWrite::new()
            .temp(|p| p.parent().unwrap().join(".partial-test"))
            .before_rename(|tmp| SEEN.lock().unwrap().push(tmp.to_path_buf()));
        write.write(&dir.join("a.bin"), b"x").unwrap();
        assert_eq!(*SEEN.lock().unwrap(), [dir.join(".partial-test")]);
        assert!(!dir.join(".partial-test").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_rename_removes_the_temp_file() {
        let dir = scratch("fs-fail");
        // Renaming a file over a non-empty folder fails
        let target = dir.join("busy");
        std::fs::create_dir_all(target.join("inside")).unwrap();
        assert!(write_atomic(&target, b"x").is_err());
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["busy"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
