//! The processes that run a program from an installed folder, however they
//! were started.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The ids of the processes whose program is in `folder`
pub fn running_from(folder: &Path) -> Vec<u32> {
    // As the system has it, without links
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    all().into_iter().filter(|id| program_of(*id).is_some_and(|program| program.starts_with(&folder))).collect()
}

/// End them without asking, and wait until they are gone
pub(crate) fn end_all_from(folder: &Path) {
    let give_up = Instant::now() + Duration::from_secs(5);
    loop {
        let running = running_from(folder);
        if running.is_empty() || Instant::now() >= give_up {
            return;
        }
        for id in running {
            // SAFETY: only sends a signal
            unsafe { libc::kill(id as libc::pid_t, libc::SIGKILL) };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(target_os = "macos")]
fn all() -> Vec<u32> {
    // Room for some that start meanwhile
    // SAFETY: without a buffer it only answers with how many there are
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) }.max(0) as usize + 64;
    let mut ids = vec![0 as libc::pid_t; count];
    let size = std::mem::size_of_val(ids.as_slice()) as libc::c_int;
    // SAFETY: the buffer has that size
    let count = unsafe { libc::proc_listallpids(ids.as_mut_ptr().cast(), size) };
    ids.truncate(count.max(0) as usize);
    ids.into_iter().filter(|id| *id > 0).map(|id| id as u32).collect()
}

#[cfg(target_os = "macos")]
fn program_of(id: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer has that size
    let length = unsafe { libc::proc_pidpath(id as libc::c_int, path.as_mut_ptr().cast(), path.len() as u32) };
    path.truncate(length.max(0) as usize);
    (length > 0).then(|| std::ffi::OsString::from_vec(path).into())
}

#[cfg(not(target_os = "macos"))]
fn all() -> Vec<u32> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
}

#[cfg(not(target_os = "macos"))]
fn program_of(id: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{id}/exe")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_test_runs_from_its_folder_and_from_no_other() {
        let program = std::env::current_exe().unwrap();
        assert!(running_from(program.parent().unwrap()).contains(&std::process::id()));
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(running_from(elsewhere.path()).is_empty());
    }
}
