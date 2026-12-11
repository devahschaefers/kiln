//! Putting a saved document in place without risking the original (docs/EDITING.md §5). A
//! worker writes the edited document to a new file beside the original and reads it back; only
//! then does it take the original's name, in one rename. Until that rename the original is
//! untouched, and a crash at any point leaves either the old file or the new one, whole.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// What a file was when it was opened: if any of it has changed, something else wrote it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub len: u64,
    pub modified: Option<std::time::SystemTime>,
    pub ino: u64,
}

pub fn mark(path: &Path) -> io::Result<Mark> {
    let m = std::fs::metadata(path)?;
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let ino = 0;
    Ok(Mark { len: m.len(), modified: m.modified().ok(), ino })
}

/// Why a document can't be saved where it is
#[derive(Debug, PartialEq, Eq)]
pub enum Blocked {
    /// The file is read-only (or not ours to write)
    ReadOnly,
    /// Its folder doesn't let new files be made
    Folder,
    /// It's gone
    Missing,
}

/// A name beside `target` for the new file (hidden, unique to this process and save)
pub fn temp_path(target: &Path) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "document.pdf".into());
    let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    dir.join(format!(".{name}.folio-save-{}-{n}.pdf", std::process::id()))
}

/// Whether `target` can be saved over in place: it's writable, and a file can be made beside it
/// (`temp` is made and removed again to find out)
pub fn check_writable(target: &Path, temp: &Path) -> Result<(), Blocked> {
    let m = std::fs::metadata(target).map_err(|_| Blocked::Missing)?;
    if m.permissions().readonly() {
        return Err(Blocked::ReadOnly);
    }
    // Opened for writing (nothing written, nothing truncated): owner and ACLs agree
    if let Err(e) = std::fs::OpenOptions::new().write(true).open(target) {
        return Err(if e.kind() == io::ErrorKind::NotFound { Blocked::Missing } else { Blocked::ReadOnly });
    }
    match std::fs::OpenOptions::new().write(true).create_new(true).open(temp) {
        Ok(_) => {
            let _ = std::fs::remove_file(temp);
            Ok(())
        }
        Err(_) => Err(Blocked::Folder),
    }
}

/// Put the new file `temp` in `target`'s place (taking `target`'s permissions if it exists),
/// and make the rename durable. `temp` is removed if this fails.
pub fn commit(temp: &Path, target: &Path) -> io::Result<()> {
    let r = (|| {
        if let Ok(m) = std::fs::metadata(target) {
            std::fs::set_permissions(temp, m.permissions())?;
        }
        std::fs::rename(temp, target)?;
        // The rename itself is in the folder: sync it too (not possible everywhere; harmless)
        if let Some(dir) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("folio-save-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_save_replaces_the_file_whole_and_keeps_its_permissions() {
        let d = dir("commit");
        let target = d.join("a b.pdf");
        std::fs::write(&target, b"old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        let temp = temp_path(&target);
        assert_eq!(temp.parent(), target.parent());
        assert!(temp.file_name().unwrap().to_string_lossy().starts_with(".a b.pdf.folio-save-"));
        assert_ne!(temp, temp_path(&target), "each save its own");
        assert_eq!(check_writable(&target, &temp), Ok(()));
        assert!(!temp.exists());
        std::fs::write(&temp, b"new").unwrap();
        commit(&temp, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!temp.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o640);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn read_only_files_and_folders_are_found_out_first() {
        let d = dir("ro");
        let target = d.join("a.pdf");
        std::fs::write(&target, b"x").unwrap();
        let mut p = std::fs::metadata(&target).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&target, p).unwrap();
        assert_eq!(check_writable(&target, &temp_path(&target)), Err(Blocked::ReadOnly));
        assert_eq!(check_writable(&d.join("gone.pdf"), &temp_path(&target)), Err(Blocked::Missing));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let sub = d.join("sub");
            std::fs::create_dir(&sub).unwrap();
            let t = sub.join("b.pdf");
            std::fs::write(&t, b"y").unwrap();
            std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
            // (root may write anywhere: then there's nothing to find)
            if std::fs::File::create(sub.join("probe")).is_err() {
                assert_eq!(check_writable(&t, &temp_path(&t)), Err(Blocked::Folder));
            }
            std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut p = std::fs::metadata(&target).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
        std::fs::set_permissions(&target, p).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failed_commit_leaves_the_original_and_no_temp() {
        let d = dir("fail");
        let target = d.join("a.pdf");
        std::fs::write(&target, b"old").unwrap();
        // A temp that isn't there: the rename fails
        let temp = temp_path(&target);
        assert!(commit(&temp, &target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_changed_behind_folios_back_is_noticed() {
        let d = dir("mark");
        let target = d.join("a.pdf");
        std::fs::write(&target, b"one").unwrap();
        let m = mark(&target).unwrap();
        assert_eq!(mark(&target).unwrap(), m);
        std::fs::write(&target, b"other").unwrap();
        assert_ne!(mark(&target).unwrap(), m);
        // Replaced by another file of the same size
        let m = mark(&target).unwrap();
        let other = d.join("b.pdf");
        std::fs::write(&other, b"OTHER").unwrap();
        std::fs::rename(&other, &target).unwrap();
        assert_ne!(mark(&target).unwrap(), m);
        let _ = std::fs::remove_dir_all(&d);
    }
}
