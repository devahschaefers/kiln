//! One Folio at a time. The first copy holds a lock and listens on a Unix socket; a second
//! launch hands its file (and when it started, for the warm-open benchmark) to the first and
//! exits before it has loaded anything heavy.
//!
//! Only the same user can take part: the socket lives in a private folder (ours, mode 0700,
//! not a symlink), and both ends check the other's uid (SO_PEERCRED / getpeereid). The first
//! copy acknowledges each request; a second launch that gets no acknowledgement opens the file
//! itself.

use kiln_core::single::{InstanceLock, LockError};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a second launch asks for
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// The files to open (none: just come forward)
    pub paths: Vec<PathBuf>,
    /// Wall-clock nanoseconds when the asking process started (FOLIO_T0), if known
    pub t0_ns: Option<u128>,
}

impl Request {
    /// One line: `open <t0 or -> <each path as hex bytes, or ->` (paths are bytes, not always
    /// UTF-8)
    pub fn encode(&self) -> String {
        use std::os::unix::ffi::OsStrExt;
        let t0 = self.t0_ns.map_or("-".into(), |t| t.to_string());
        let paths: Vec<String> = self.paths.iter().map(|p| hex(p.as_os_str().as_bytes())).collect();
        format!("open\t{t0}\t{}\n", if paths.is_empty() { "-".into() } else { paths.join("\t") })
    }

    pub fn decode(line: &str) -> Option<Request> {
        use std::os::unix::ffi::OsStrExt;
        let mut parts = line.trim_end_matches('\n').split('\t');
        if parts.next()? != "open" {
            return None;
        }
        let t0 = parts.next()?;
        let paths: Vec<&str> = parts.collect();
        let paths = match paths[..] {
            [] => return None,
            ["-"] => Vec::new(),
            _ => paths.iter().map(|p| unhex(p).map(|b| PathBuf::from(std::ffi::OsStr::from_bytes(&b)))).collect::<Option<Vec<_>>>()?,
        };
        Some(Request { t0_ns: (t0 != "-").then(|| t0.parse().ok()).flatten(), paths })
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

pub enum Claim {
    /// We're the first: keep the lock for the life of the app, listen for others
    First { lock: InstanceLock, listener: UnixListener },
    /// Another Folio is running; hand over through this socket
    Running(PathBuf),
    /// No single-instance (a folder isn't usable); run alone
    Alone,
}

/// The folder for the lock: FOLIO_INSTANCE_DIR, else $XDG_RUNTIME_DIR/folio, else the app's
/// data folder
pub fn dir() -> PathBuf {
    if let Some(d) = kiln_core::env::path("FOLIO_INSTANCE_DIR") {
        return d;
    }
    if let Some(r) = kiln_core::env::path("XDG_RUNTIME_DIR") {
        return r.join("folio");
    }
    crate::DIRS.data_dir()
}

fn uid() -> u32 {
    // SAFETY: getuid can't fail
    unsafe { libc::getuid() }
}

/// A private folder for sockets: $XDG_RUNTIME_DIR/folio (that folder is the user's alone), else
/// a folder in /tmp named after the uid; elsewhere the app's data folder
fn private_dir() -> PathBuf {
    if cfg!(target_os = "linux") {
        if let Some(r) = kiln_core::env::path("XDG_RUNTIME_DIR") {
            return r.join("folio");
        }
        return std::env::temp_dir().join(format!("folio-{}", uid()));
    }
    crate::DIRS.data_dir()
}

/// Make `dir` if needed and check that it is a real folder of ours that no one else can enter
fn ensure_private(dir: &Path) -> std::io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = std::fs::symlink_metadata(dir)?;
    let deny = |why: &str| Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{}: {why}", dir.display())));
    if !m.is_dir() {
        return deny("not a folder");
    }
    if m.uid() != uid() {
        return deny("owned by someone else");
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// FNV-1a: the same in every build (the std hasher may change between Rust releases, and two
/// builds of Folio must find each other)
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The socket for the instance folder `dir`: short (sun_path holds ~100 bytes) and private
fn socket_path(dir: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    private_dir().join(format!("{:016x}.sock", fnv(dir.as_os_str().as_bytes())))
}

/// The uid of the process at the other end
#[cfg(target_os = "linux")]
fn peer_uid(s: &UnixStream) -> std::io::Result<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: a getsockopt into a ucred of the size we pass
    let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len) };
    if r < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.uid)
}

#[cfg(not(target_os = "linux"))]
fn peer_uid(s: &UnixStream) -> std::io::Result<u32> {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid writes two ids
    if unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(uid)
}

fn same_user(s: &UnixStream) -> std::io::Result<()> {
    let theirs = peer_uid(s)?;
    if theirs != uid() {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("the other end is uid {theirs}")));
    }
    Ok(())
}

pub fn claim(dir: &Path) -> Claim {
    if std::fs::create_dir_all(dir).is_err() {
        return Claim::Alone;
    }
    let sock = socket_path(dir);
    if let Err(e) = sock.parent().map_or(Ok(()), ensure_private) {
        log::warn!("no single-instance socket: {e}");
        return Claim::Alone;
    }
    match InstanceLock::acquire(&dir.join("folio.lock")) {
        Ok(lock) => {
            // We hold the lock, so a socket file there is one a crashed copy left
            let _ = std::fs::remove_file(&sock);
            match UnixListener::bind(&sock) {
                Ok(listener) => Claim::First { lock, listener },
                Err(e) => {
                    log::warn!("can't listen on {}: {e}", sock.display());
                    // Still the only copy: keep the lock, just without hand-offs
                    std::mem::forget(lock);
                    Claim::Alone
                }
            }
        }
        Err(LockError::Held) => Claim::Running(sock),
        Err(e) => {
            log::warn!("no single-instance lock: {e}");
            Claim::Alone
        }
    }
}

/// Quitting: take the socket away (the lock goes with the process), so nothing is left behind
pub fn release(dir: &Path) {
    let _ = std::fs::remove_file(socket_path(dir));
}

/// Give `req` to the running copy and wait for it to say it has it. The copy may still be
/// starting, so keep trying to connect for a second. An error means: open the file here.
pub fn hand_off(sock: &Path, req: &Request) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut s = loop {
        match UnixStream::connect(sock) {
            Ok(s) => break s,
            Err(e) if Instant::now() < deadline => {
                log::debug!("waiting for the running Folio: {e}");
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    };
    same_user(&s)?;
    s.set_read_timeout(Some(Duration::from_secs(1)))?;
    s.write_all(req.encode().as_bytes())?;
    let mut ack = String::new();
    BufReader::new(&s).read_line(&mut ack)?;
    if ack.trim_end() != "ok" {
        return Err(std::io::Error::other("the running Folio didn't take the file"));
    }
    Ok(())
}

/// Give `req` to the Folio that Kiln's updater is about to open (or the one about to quit for
/// it), for as long as that may take. If none takes it, the files aren't opened.
pub fn hand_off_during_update(req: &Request) {
    let sock = socket_path(&dir());
    let give_up = Instant::now() + Duration::from_secs(60);
    while hand_off(&sock, req).is_err() && Instant::now() < give_up {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Serve hand-offs on a thread for the life of the app (from this user only), once `ready`
/// returns. Those who come before that wait, or try again.
pub fn listen(listener: UnixListener, ready: impl FnOnce() + Send + 'static, on: impl Fn(Request) + Send + 'static) {
    std::thread::Builder::new()
        .name("folio-handoff".into())
        .spawn(move || {
            ready();
            for mut conn in listener.incoming().flatten() {
                if let Err(e) = same_user(&conn) {
                    log::warn!("refused a hand-off: {e}");
                    continue;
                }
                let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                if BufReader::new(&conn).read_line(&mut line).is_ok() {
                    if let Some(req) = Request::decode(&line) {
                        on(req);
                        let _ = conn.write_all(b"ok\n");
                    }
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        use std::os::unix::ffi::OsStrExt;
        for r in [
            Request { paths: vec!["/a b/ü.pdf".into()], t0_ns: Some(1_765_000_000_123_456_789) },
            Request { paths: vec![], t0_ns: None },
            Request { paths: vec!["/x\ty\n.pdf".into(), "/second.pdf".into()], t0_ns: None },
            Request { paths: vec![PathBuf::from(std::ffi::OsStr::from_bytes(b"/caf\xe9.pdf"))], t0_ns: None },
        ] {
            assert_eq!(Request::decode(&r.encode()), Some(r));
        }
        assert_eq!(Request::decode("close\t-\t-"), None);
        assert_eq!(Request::decode("open\t-\tzz"), None);
        assert_eq!(Request::decode("open\tjunk\t2f"), Some(Request { paths: vec!["/".into()], t0_ns: None }));
    }

    #[test]
    fn the_socket_name_is_stable_and_short() {
        assert_eq!(fnv(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv(b"a"), 0xaf63_dc4c_8601_ec8c);
        let long = PathBuf::from(format!("/{}", "x".repeat(400)));
        assert!(socket_path(&long).as_os_str().len() < 100);
    }

    #[test]
    fn a_private_folder_must_be_ours_and_closed() {
        let base = std::env::temp_dir().join(format!("folio-private-{}", std::process::id()));
        let d = base.join("p");
        ensure_private(&d).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        // Opened up by someone: closed again
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777)).unwrap();
        ensure_private(&d).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        // A symlink in its place isn't accepted
        let link = base.join("link");
        std::os::unix::fs::symlink(&d, &link).unwrap();
        assert!(ensure_private(&link).is_err());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_second_copy_hands_its_file_to_the_first() {
        let dir = std::env::temp_dir().join(format!("folio-handoff-{}", std::process::id()));
        let Claim::First { lock, listener } = claim(&dir) else { panic!("first copy didn't get the lock") };
        let (tx, rx) = std::sync::mpsc::channel();
        listen(listener, || {}, move |r| tx.send(r).unwrap());
        let Claim::Running(sock) = claim(&dir) else { panic!("second copy got the lock") };
        assert!(sock.exists());
        let req = Request { paths: vec!["/tmp/a.pdf".into()], t0_ns: Some(42) };
        hand_off(&sock, &req).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), req);
        // Quitting leaves no socket behind
        release(&dir);
        assert!(!sock.exists());
        drop(lock);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_listener_that_never_answers_means_open_it_here() {
        let dir = std::env::temp_dir().join(format!("folio-handoff-mute-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("mute.sock");
        let _l = UnixListener::bind(&sock).unwrap();
        // Accepts (the kernel does) but never reads or answers: a squatter or a hung copy
        let t = Instant::now();
        let r = hand_off(&sock, &Request { paths: vec!["/tmp/a.pdf".into()], t0_ns: None });
        assert!(r.is_err());
        assert!(t.elapsed() < Duration::from_secs(3));
        std::fs::remove_dir_all(&dir).ok();
    }
}
