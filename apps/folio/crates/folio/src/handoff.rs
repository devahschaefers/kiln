//! One Folio at a time. The first copy holds a lock and listens on a Unix socket next to it; a
//! second launch hands its file (and when it started, for the warm-open benchmark) to the first
//! and exits before it has loaded anything heavy.

use kiln_core::single::{InstanceLock, LockError};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a second launch asks for
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub path: Option<PathBuf>,
    /// Wall-clock nanoseconds when the asking process started (FOLIO_T0), if known
    pub t0_ns: Option<u128>,
}

impl Request {
    /// One line: `open <t0 or -> <path or ->`
    pub fn encode(&self) -> String {
        let t0 = self.t0_ns.map_or("-".into(), |t| t.to_string());
        let path = self.path.as_ref().map_or("-".into(), |p| p.to_string_lossy().into_owned());
        format!("open\t{t0}\t{path}\n")
    }

    pub fn decode(line: &str) -> Option<Request> {
        let mut parts = line.trim_end_matches('\n').splitn(3, '\t');
        if parts.next()? != "open" {
            return None;
        }
        let t0 = parts.next()?;
        let path = parts.next()?;
        Some(Request {
            t0_ns: (t0 != "-").then(|| t0.parse().ok()).flatten(),
            path: (path != "-" && !path.is_empty()).then(|| PathBuf::from(path)),
        })
    }
}

pub enum Claim {
    /// We're the first: keep the lock for the life of the app, listen for others
    First { lock: InstanceLock, listener: UnixListener },
    /// Another Folio is running; hand over through this socket
    Running(PathBuf),
    /// No single-instance (the folder isn't usable); run alone
    Alone,
}

/// The folder for the lock and socket: FOLIO_INSTANCE_DIR, else $XDG_RUNTIME_DIR/folio, else the
/// app's data folder
pub fn dir() -> PathBuf {
    if let Some(d) = kiln_core::env::path("FOLIO_INSTANCE_DIR") {
        return d;
    }
    if let Some(r) = kiln_core::env::path("XDG_RUNTIME_DIR") {
        return r.join("folio");
    }
    crate::DIRS.data_dir()
}

/// Where the first copy listens. On Linux an abstract socket named after the folder (no
/// length limit on the folder's path, and nothing left behind by a crash); elsewhere
/// `folio.sock` in the folder.
#[cfg(target_os = "linux")]
fn bind(sock: &Path) -> std::io::Result<UnixListener> {
    UnixListener::bind_addr(&abstract_addr(sock)?)
}

#[cfg(target_os = "linux")]
fn connect(sock: &Path) -> std::io::Result<UnixStream> {
    UnixStream::connect_addr(&abstract_addr(sock)?)
}

#[cfg(target_os = "linux")]
fn abstract_addr(sock: &Path) -> std::io::Result<std::os::unix::net::SocketAddr> {
    use std::hash::{Hash, Hasher};
    use std::os::linux::net::SocketAddrExt;
    // SipHash with fixed keys: the same name in every process
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sock.hash(&mut h);
    std::os::unix::net::SocketAddr::from_abstract_name(format!("folio-{:016x}", h.finish()))
}

#[cfg(not(target_os = "linux"))]
fn bind(sock: &Path) -> std::io::Result<UnixListener> {
    // A socket left by a copy that crashed
    let _ = std::fs::remove_file(sock);
    UnixListener::bind(sock)
}

#[cfg(not(target_os = "linux"))]
fn connect(sock: &Path) -> std::io::Result<UnixStream> {
    UnixStream::connect(sock)
}

pub fn claim(dir: &Path) -> Claim {
    if std::fs::create_dir_all(dir).is_err() {
        return Claim::Alone;
    }
    let sock = dir.join("folio.sock");
    match InstanceLock::acquire(&dir.join("folio.lock")) {
        Ok(lock) => match bind(&sock) {
            Ok(listener) => Claim::First { lock, listener },
            Err(e) => {
                log::warn!("can't listen on {}: {e}", sock.display());
                // Still the only copy: keep the lock, just without hand-offs
                std::mem::forget(lock);
                Claim::Alone
            }
        },
        Err(LockError::Held) => Claim::Running(sock),
        Err(e) => {
            log::warn!("no single-instance lock: {e}");
            Claim::Alone
        }
    }
}

/// Give `req` to the running copy. It may still be starting, so keep trying for a second.
pub fn hand_off(sock: &Path, req: &Request) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match connect(sock) {
            Ok(mut s) => return s.write_all(req.encode().as_bytes()),
            Err(e) if Instant::now() < deadline => {
                log::debug!("waiting for the running Folio: {e}");
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Serve hand-offs on a thread for the life of the app
pub fn listen(listener: UnixListener, on: impl Fn(Request) + Send + 'static) {
    std::thread::Builder::new()
        .name("folio-handoff".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(conn).read_line(&mut line).is_ok() {
                    if let Some(req) = Request::decode(&line) {
                        on(req);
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
        for r in [
            Request { path: Some("/a b/ü.pdf".into()), t0_ns: Some(1_765_000_000_123_456_789) },
            Request { path: None, t0_ns: None },
            Request { path: Some("/x.pdf".into()), t0_ns: None },
        ] {
            assert_eq!(Request::decode(&r.encode()), Some(r));
        }
        assert_eq!(Request::decode("close\t-\t-"), None);
        assert_eq!(Request::decode("open\tjunk\t/x.pdf").unwrap().t0_ns, None);
    }

    #[test]
    fn a_second_copy_hands_its_file_to_the_first() {
        let dir = std::env::temp_dir().join(format!("folio-handoff-{}", std::process::id()));
        let Claim::First { lock, listener } = claim(&dir) else { panic!("first copy didn't get the lock") };
        let (tx, rx) = std::sync::mpsc::channel();
        listen(listener, move |r| tx.send(r).unwrap());
        let Claim::Running(sock) = claim(&dir) else { panic!("second copy got the lock") };
        let req = Request { path: Some("/tmp/a.pdf".into()), t0_ns: Some(42) };
        hand_off(&sock, &req).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), req);
        drop(lock);
        std::fs::remove_dir_all(&dir).ok();
    }
}
