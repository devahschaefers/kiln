//! Putting a saved document in place without risking the original (docs/EDITING.md §5). A
//! worker writes the edited document to a new file beside the original and reads it back; only
//! then does it take the original's name, in one rename. Until that rename the original is
//! untouched, and a crash at any point leaves either the old file or the new one, whole. What
//! the rename would lose (extended attributes, owner, mode, flags, creation date) is put on the
//! new file first; what it can't keep (a hard link's other names, a foreign owner) is asked
//! about before saving.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

/// What a file was when it was opened: if any of it has changed, something else wrote it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub len: u64,
    pub modified: Option<SystemTime>,
    pub dev: u64,
    pub ino: u64,
}

impl Mark {
    fn of(m: &std::fs::Metadata) -> Mark {
        #[cfg(unix)]
        let (dev, ino) = (std::os::unix::fs::MetadataExt::dev(m), std::os::unix::fs::MetadataExt::ino(m));
        #[cfg(not(unix))]
        let (dev, ino) = (0, 0);
        Mark { len: m.len(), modified: m.modified().ok(), dev, ino }
    }
}

pub fn mark(path: &Path) -> io::Result<Mark> {
    Ok(Mark::of(&std::fs::metadata(path)?))
}

/// The document as it was opened: a read-only handle on it, kept while it's open. If the file
/// is moved, deleted or replaced behind Folio's back, the handle still reads the version the
/// reader is looking at (its workers hold the same file), and a save starts from that.
pub struct Source {
    file: File,
    mark: Mark,
}

/// Where the document's file stands now, against what was opened
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Now {
    /// The same file, unchanged
    Same,
    /// Its name now holds another file (replaced by another app's save)
    Replaced,
    /// Nothing is at its name (moved, renamed or deleted)
    Gone,
    /// The file itself was written to (the version shown is no longer kept anywhere)
    ChangedInPlace,
}

impl Source {
    pub fn open(path: &Path) -> io::Result<Source> {
        let file = File::open(path)?;
        let mark = Mark::of(&file.metadata()?);
        Ok(Source { file, mark })
    }

    pub fn mark(&self) -> Mark {
        self.mark
    }

    /// Another handle on the same file (to copy it out off the window's thread)
    pub fn try_clone(&self) -> io::Result<Source> {
        Ok(Source { file: self.file.try_clone()?, mark: self.mark })
    }

    /// What's at `path` now, against what was opened
    pub fn now(&self, path: &Path) -> Now {
        if self.file.metadata().map(|m| Mark::of(&m)).ok() != Some(self.mark) {
            return Now::ChangedInPlace;
        }
        match mark(path) {
            Ok(m) if m == self.mark => Now::Same,
            Ok(_) => Now::Replaced,
            Err(_) => Now::Gone,
        }
    }

    /// Copy the version opened to a new private file (another process can open it by name,
    /// on every platform); removed by the caller once it has served
    pub fn copy_out(&self) -> io::Result<PathBuf> {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let to = std::env::temp_dir().join(format!("{PRIVATE_PREFIX}{}-{n}.pdf", std::process::id()));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let r = (|| {
            let mut out = o.open(&to)?;
            copy_from_start(&self.file, &mut out)?;
            out.sync_all()?;
            if Mark::of(&self.file.metadata()?) != self.mark {
                return Err(io::Error::other("the file changed while it was copied"));
            }
            Ok(())
        })();
        match r {
            Ok(()) => Ok(to),
            Err(e) => {
                let _ = std::fs::remove_file(&to);
                Err(e)
            }
        }
    }
}

/// The whole of `f` from its first byte (not moving its offset where that's possible)
fn copy_from_start(f: &File, out: &mut File) -> io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        let mut buf = vec![0u8; 1 << 20];
        let mut at = 0u64;
        loop {
            let n = match f.read_at(&mut buf, at) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            out.write_all(&buf[..n])?;
            at += n as u64;
        }
    }
    #[cfg(not(unix))]
    {
        use std::io::Seek;
        let mut f = f.try_clone()?;
        f.seek(io::SeekFrom::Start(0))?;
        io::copy(&mut f, out).map(|_| ())
    }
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

/// What saving in place would break, to ask about first: the save makes a new file and gives
/// it the old one's name
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Concern {
    /// The file has other names (hard links): they'd keep the old version
    Links(u64),
    /// Someone else owns the file: the saved one would be the reader's
    Owner,
}

/// What saving over `target` in place would break, if anything
pub fn concern(target: &Path) -> Option<Concern> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(target).ok()?;
        if m.nlink() > 1 {
            return Some(Concern::Links(m.nlink()));
        }
        // Root can give the new file its owner back (keep() does)
        let me = unsafe { libc::geteuid() };
        if me != 0 && m.uid() != me {
            return Some(Concern::Owner);
        }
    }
    #[cfg(not(unix))]
    let _ = target;
    None
}

/// The start of the hidden name a save writes to beside `target` (then `<pid>-<n>.pdf`)
fn temp_prefix(target: &Path) -> String {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "document.pdf".into());
    format!(".{name}.folio-save-")
}

/// The start of a private copy's name (in the temporary folder; then `<pid>-<n>.pdf`)
const PRIVATE_PREFIX: &str = "folio-source-";

/// A name beside `target` for the new file (hidden, unique to this process and save)
pub fn temp_path(target: &Path) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    dir.join(format!("{}{}-{n}.pdf", temp_prefix(target), std::process::id()))
}

/// How long a left-over file must have lain untouched before it's taken for stale
const STALE: Duration = Duration::from_secs(10 * 60);

/// Whether a process is running (a pid that can't be one isn't)
fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(pid) = i32::try_from(pid) else { return false };
        if pid <= 0 {
            return false;
        }
        // Signal 0 checks only; EPERM means it's there but someone else's
        unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// Remove the files `prefix<pid>-<n>.pdf` in `dir` that a save which never finished left: only
/// Folio's own names, only when the Folio that made one is gone and it hasn't been touched for a
/// while (a Folio still running may be writing it). How many went.
fn sweep_dir(dir: &Path, prefix: &str) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let me = std::process::id();
    let mut gone = 0;
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(prefix)).and_then(|r| r.strip_suffix(".pdf")) else { continue };
        let Some((pid, n)) = rest.split_once('-') else { continue };
        let (Ok(pid), Ok(_)) = (pid.parse::<u32>(), n.parse::<u32>()) else { continue };
        if pid == me || alive(pid) {
            continue;
        }
        let Ok(m) = e.metadata() else { continue };
        let old = m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= STALE);
        if m.is_file() && old && std::fs::remove_file(e.path()).is_ok() {
            log::info!("removed {}, left by a save that never finished", e.path().display());
            gone += 1;
        }
    }
    gone
}

/// Remove what saves of `target` that never finished left beside it (and private copies left
/// in the temporary folder). How many went.
pub fn sweep(target: &Path) -> usize {
    let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    sweep_dir(dir, &temp_prefix(target)) + sweep_dir(&std::env::temp_dir(), PRIVATE_PREFIX)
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

#[cfg(unix)]
fn cpath(p: &Path) -> io::Result<std::ffi::CString> {
    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str())).map_err(|_| io::Error::other("a path with a NUL in it"))
}

/// The `user.` extended attributes of `from` onto `to` (Linux: Finder-like tags, the desktop's
/// notes; the others are the system's)
#[cfg(target_os = "linux")]
fn copy_xattrs(from: &Path, to: &Path) -> io::Result<()> {
    let (f, t) = (cpath(from)?, cpath(to)?);
    let size = unsafe { libc::listxattr(f.as_ptr(), std::ptr::null_mut(), 0) };
    if size <= 0 {
        // None, or a file system without them
        return Ok(());
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe { libc::listxattr(f.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    if size < 0 {
        return Err(io::Error::last_os_error());
    }
    names.truncate(size as usize);
    for name in names.split(|&b| b == 0).filter(|n| n.starts_with(b"user.")) {
        let Ok(n) = std::ffi::CString::new(name) else { continue };
        let len = unsafe { libc::getxattr(f.as_ptr(), n.as_ptr(), std::ptr::null_mut(), 0) };
        if len < 0 {
            continue;
        }
        let mut v = vec![0u8; len as usize];
        let len = unsafe { libc::getxattr(f.as_ptr(), n.as_ptr(), v.as_mut_ptr().cast(), v.len()) };
        if len < 0 {
            continue;
        }
        if unsafe { libc::setxattr(t.as_ptr(), n.as_ptr(), v.as_ptr().cast(), len as usize, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// What `target` has that a new file in its place wouldn't, onto `temp`: on macOS its extended
/// attributes (Finder tags and comments, the hidden extension, quarantine) and ACL, creation
/// date and flags; on Linux its `user.` attributes; everywhere its owner and group (when that's
/// allowed) and mode. Its modification time is not copied: the file did change, and backups,
/// sync and Folio's own changed-on-disk check must see that. Best effort but for the mode: a
/// file system without attributes can't lose them.
fn keep(target: &Path, temp: &Path, m: &std::fs::Metadata) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let (f, t) = (cpath(target)?, cpath(temp)?);
        // Not COPYFILE_STAT: it would copy the old modification time too
        if unsafe { libc::copyfile(f.as_ptr(), t.as_ptr(), std::ptr::null_mut(), libc::COPYFILE_XATTR | libc::COPYFILE_ACL) } != 0 {
            log::warn!("save: the attributes of {} weren't copied: {}", target.display(), io::Error::last_os_error());
        }
        if let Ok(created) = m.created() {
            if let Ok(d) = created.duration_since(std::time::UNIX_EPOCH) {
                let mut ts = libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as _ };
                let mut list = libc::attrlist {
                    bitmapcount: libc::ATTR_BIT_MAP_COUNT,
                    reserved: 0,
                    commonattr: libc::ATTR_CMN_CRTIME,
                    volattr: 0,
                    dirattr: 0,
                    fileattr: 0,
                    forkattr: 0,
                };
                let r = unsafe {
                    libc::setattrlist(t.as_ptr(), (&mut list as *mut libc::attrlist).cast(), (&mut ts as *mut libc::timespec).cast(), std::mem::size_of::<libc::timespec>(), 0)
                };
                if r != 0 {
                    log::warn!("save: the creation date of {} wasn't kept: {}", target.display(), io::Error::last_os_error());
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Err(e) = copy_xattrs(target, temp) {
        log::warn!("save: the attributes of {} weren't copied: {e}", target.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Owner first (a change of owner clears set-id bits the mode then puts back). Only root
        // may give a file away; a group the reader is in is allowed
        let (uid, gid) = (m.uid(), m.gid());
        let tm = std::fs::metadata(temp)?;
        if (tm.uid(), tm.gid()) != (uid, gid) && std::os::unix::fs::chown(temp, Some(uid), Some(gid)).is_err() {
            let _ = std::os::unix::fs::chown(temp, None, Some(gid));
        }
    }
    std::fs::set_permissions(temp, m.permissions())?;
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // Flags such as hidden; never the ones that would stop the rename or later saves
        let flags = m.st_flags() & !(libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND);
        if flags != 0 {
            let t = cpath(temp)?;
            if unsafe { libc::chflags(t.as_ptr(), flags) } != 0 {
                log::warn!("save: the flags of {} weren't kept: {}", target.display(), io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

/// Put the new file `temp` in `target`'s place (taking what `target` has that the rename would
/// lose, if it exists), and make the rename durable. `temp` is removed if this fails.
pub fn commit(temp: &Path, target: &Path) -> io::Result<()> {
    let r = (|| {
        if let Ok(m) = std::fs::metadata(target) {
            keep(target, temp, &m)?;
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

    #[cfg(target_os = "linux")]
    fn xattr(p: &Path, name: &str) -> Option<Vec<u8>> {
        let (p, n) = (cpath(p).unwrap(), std::ffi::CString::new(name).unwrap());
        let mut v = vec![0u8; 256];
        let len = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), v.as_mut_ptr().cast(), v.len()) };
        (len >= 0).then(|| {
            v.truncate(len as usize);
            v
        })
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_save_keeps_the_files_attributes_and_mode_but_not_its_time() {
        let d = dir("keep");
        let target = d.join("tagged.pdf");
        std::fs::write(&target, b"old").unwrap();
        let (p, n, v) = (cpath(&target).unwrap(), std::ffi::CString::new("user.xdg.tags").unwrap(), b"red,work");
        if unsafe { libc::setxattr(p.as_ptr(), n.as_ptr(), v.as_ptr().cast(), v.len(), 0) } != 0 {
            // A file system without user attributes (tmpfs on old kernels): nothing to keep
            eprintln!("no user xattrs here: {}", io::Error::last_os_error());
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o604)).unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        File::options().write(true).open(&target).unwrap().set_modified(old).unwrap();
        let temp = temp_path(&target);
        std::fs::write(&temp, b"new").unwrap();
        commit(&temp, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(xattr(&target, "user.xdg.tags").as_deref(), Some(&v[..]), "the tags are kept");
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o7777, 0o604, "and the mode");
        let m = std::fs::metadata(&target).unwrap().modified().unwrap();
        assert!(m > old + Duration::from_secs(60), "the time says it changed");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn hard_links_are_asked_about() {
        let d = dir("links");
        let target = d.join("a.pdf");
        std::fs::write(&target, b"x").unwrap();
        assert_eq!(concern(&target), None);
        std::fs::hard_link(&target, d.join("b.pdf")).unwrap();
        assert_eq!(concern(&target), Some(Concern::Links(2)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_version_opened_is_kept_when_its_file_goes() {
        let d = dir("source");
        let target = d.join("a.pdf");
        std::fs::write(&target, b"the version shown").unwrap();
        let src = Source::open(&target).unwrap();
        assert_eq!(src.now(&target), Now::Same);
        // Another app's save: a new file put in its place
        let other = d.join("b.pdf");
        std::fs::write(&other, b"another app's version").unwrap();
        std::fs::rename(&other, &target).unwrap();
        assert_eq!(src.now(&target), Now::Replaced);
        let copy = src.copy_out().unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"the version shown");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600, "private");
        }
        std::fs::remove_file(&copy).unwrap();
        // Moved away, then deleted
        let src = Source::open(&target).unwrap();
        std::fs::rename(&target, d.join("moved.pdf")).unwrap();
        assert_eq!(src.now(&target), Now::Gone);
        std::fs::remove_file(d.join("moved.pdf")).unwrap();
        let copy = src.copy_out().unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"another app's version");
        std::fs::remove_file(&copy).unwrap();
        // Written in place: the version opened isn't kept anywhere
        std::fs::write(&target, b"one").unwrap();
        let src = Source::open(&target).unwrap();
        std::fs::OpenOptions::new().append(true).open(&target).and_then(|mut f| std::io::Write::write_all(&mut f, b" more")).unwrap();
        assert_eq!(src.now(&target), Now::ChangedInPlace);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_folios_own_stale_leftovers_are_swept() {
        let d = dir("sweep");
        let target = d.join("a.pdf");
        std::fs::write(&target, b"x").unwrap();
        let old = SystemTime::now() - STALE - Duration::from_secs(60);
        let make = |name: &str, aged: bool| {
            let p = d.join(name);
            let f = File::create(&p).unwrap();
            if aged {
                f.set_modified(old).unwrap();
            }
            p
        };
        // A pid no process can have (beyond every system's limit)
        let dead = 2_000_000_000u32;
        let stale = make(&format!(".a.pdf.folio-save-{dead}-0.pdf"), true);
        let fresh = make(&format!(".a.pdf.folio-save-{dead}-1.pdf"), false);
        let mine = make(&format!(".a.pdf.folio-save-{}-0.pdf", std::process::id()), true);
        let other_doc = make(&format!(".b.pdf.folio-save-{dead}-0.pdf"), true);
        let not_ours = make(&format!(".a.pdf.folio-save-{dead}-x.pdf"), true);
        let users = make("a.pdf.folio-save-1-0.pdf", true);
        assert_eq!(sweep_dir(&d, &temp_prefix(&target)), 1);
        assert!(!stale.exists());
        for p in [&fresh, &mine, &other_doc, &not_ours, &users, &target] {
            assert!(p.exists(), "{} is kept", p.display());
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
