//! File system calls std doesn't have, each on Linux and macOS.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;

/// Exchange two folders on one disk in a single step: at no moment is either
/// path missing or half there
pub fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let (a, b) = (c_path(a)?, c_path(b)?);
    // SAFETY: both are NUL-terminated and outlive the call
    #[cfg(target_os = "linux")]
    let result =
        unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_EXCHANGE) };
    // SAFETY: as above
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    check(result)
}

/// Copy a file, or a folder and all in it: as clones where the disk has them,
/// else for real. Files keep the time they were last modified.
/// [`io::ErrorKind::StorageFull`] when there isn't room; part of `to` may then
/// be there.
pub fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    let about = fs::symlink_metadata(from)?;
    if about.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
        fs::set_permissions(to, about.permissions())
    } else if about.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if about.is_file() {
        if clone_file(from, to).is_err() {
            // Told before filling the disk to the brim
            if about.len() > free_space(to.parent().unwrap_or(to))? {
                return Err(io::ErrorKind::StorageFull.into());
            }
            fs::copy(from, to)?;
        }
        // Where the disk can't, the copy is as good
        let _ = about.modified().and_then(|modified| fs::File::open(to)?.set_modified(modified));
        Ok(())
    } else {
        // A socket or a pipe: nothing to keep
        Ok(())
    }
}

/// Create a folder that only this user can look into, or make one that is there such a folder
pub fn create_private_folder(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        }
        created => created,
    }
}

/// Rename a file or a folder, also to another disk. `to` is there whole or not at all, and `from`
/// is deleted only once it is.
pub fn move_all(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {}
        moved => return moved,
    }
    let mut unfinished = to.as_os_str().to_owned();
    unfinished.push(".kiln-unfinished");
    let unfinished = Path::new(&unfinished);
    remove_all(unfinished)?;
    copy_all(from, unfinished)?;
    fs::rename(unfinished, to)?;
    remove_all(from)
}

/// Delete a file, or a folder and all in it. One that isn't there is fine.
pub fn remove_all(path: &Path) -> io::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(err) => Err(err),
    };
    removed.or_else(|err| if err.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(err) })
}

/// A file that shares `from`'s blocks until either is written (btrfs, XFS)
#[cfg(target_os = "linux")]
fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let source = fs::File::open(from)?;
    let permissions = source.metadata()?.permissions();
    let clone = fs::OpenOptions::new().write(true).create_new(true).mode(permissions.mode()).open(to)?;
    // SAFETY: both descriptors are open for the length of the call
    check(unsafe { libc::ioctl(clone.as_raw_fd(), libc::FICLONE, source.as_raw_fd()) })?;
    clone.set_permissions(permissions)
}

/// A file that shares `from`'s blocks until either is written (APFS)
#[cfg(target_os = "macos")]
fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both are NUL-terminated and outlive the call
    check(unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) })
}

/// Bytes this user can still write on the disk `path` is on
fn free_space(path: &Path) -> io::Result<u64> {
    let path = c_path(path)?;
    let mut about = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path is NUL-terminated, and `about` is read only once filled
    let about = unsafe {
        check(libc::statvfs(path.as_ptr(), about.as_mut_ptr()))?;
        about.assume_init()
    };
    // Their widths differ between Linux and macOS
    #[allow(clippy::unnecessary_cast)]
    Ok(about.f_bavail as u64 * about.f_frsize as u64)
}

fn c_path(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchanged_folders_have_each_others_content() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for folder in [&a, &b] {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("name"), folder.file_name().unwrap().as_bytes()).unwrap();
        }
        exchange(&a, &b).unwrap();
        assert_eq!((fs::read(a.join("name")).unwrap(), fs::read(b.join("name")).unwrap()), (b"b".into(), b"a".into()));
        assert!(exchange(&a, &dir.path().join("nothing")).is_err());
        assert!(a.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_copies_a_file_of_any_size_as_a_clone() {
        let dir = tempfile::tempdir().unwrap();
        // Longer than the disk, so a real copy would be refused
        fs::File::create(dir.path().join("big")).unwrap().set_len(1 << 42).unwrap();
        copy_all(&dir.path().join("big"), &dir.path().join("clone")).unwrap();
        assert_eq!(fs::metadata(dir.path().join("clone")).unwrap().len(), 1 << 42);
    }

    #[test]
    fn a_copy_keeps_content_links_modes_and_times() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        fs::create_dir_all(from.join("inner")).unwrap();
        fs::write(from.join("inner/secret"), b"s").unwrap();
        fs::set_permissions(from.join("inner/secret"), fs::Permissions::from_mode(0o600)).unwrap();
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::open(from.join("inner/secret")).unwrap().set_modified(long_ago).unwrap();
        std::os::unix::fs::symlink("inner/secret", from.join("link")).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(from.join("socket")).unwrap();
        let to = dir.path().join("to");
        copy_all(&from, &to).unwrap();
        assert_eq!(fs::read(to.join("link")).unwrap(), b"s");
        assert!(fs::symlink_metadata(to.join("link")).unwrap().is_symlink());
        assert_eq!(fs::metadata(to.join("inner/secret")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(to.join("inner/secret")).unwrap().modified().unwrap(), long_ago);
        assert!(!to.join("socket").exists());
        remove_all(&to).unwrap();
        remove_all(&to).unwrap();
        assert!(!to.exists());
    }
}
