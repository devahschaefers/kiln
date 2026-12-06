//! Flint opened as an app (from Finder or the Dock) has no terminal, so its
//! output would be lost. Then stderr, which carries the log and any panic,
//! goes to ~/Library/Logs/Flint/flint.log instead (`<FLINT_DB>.log` for a
//! test mailbox); the run before is kept as flint.previous.log.

use std::io::IsTerminal;
use std::os::fd::AsRawFd;
use std::path::PathBuf;

pub fn to_file_when_bundled() {
    if std::io::stderr().is_terminal() {
        return;
    }
    let bundled = std::env::current_exe().is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"));
    if !bundled {
        return;
    }
    let path = match std::env::var_os("FLINT_DB").filter(|p| !p.is_empty()) {
        Some(db) => {
            let mut p = db;
            p.push(".log");
            PathBuf::from(p)
        }
        None => {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            home.join("Library/Logs/Flint/flint.log")
        }
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::rename(&path, path.with_extension("previous.log"));
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    // SAFETY: dup2 on descriptors this process owns; nothing has written yet
    unsafe {
        libc::dup2(file.as_raw_fd(), 1);
        libc::dup2(file.as_raw_fd(), 2);
    }
}
