//! Logging setup (the `log` feature): `env_logger` to stderr, or, for an app
//! opened from Finder or the Dock (no terminal, so stderr goes nowhere), to a
//! file, keeping the run before as `<name>.previous.log`.
//!
//! What differs between apps is a [`Setup`] value: the default filter, the
//! file, which executables count as the app, and how much of stderr the file
//! takes ([`Capture`]).
//!
//! ```no_run
//! use kiln_core::log::{init, Capture, Setup};
//! init(&Setup::new("info").file(Some("/tmp/notes.log".into())).capture(Capture::Stdio));
//! ```

use std::fs::File;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

pub use crate::dirs::{in_app_bundle, is_installed_app};

/// What goes into the log file
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capture {
    /// The file replaces stdout and stderr (`dup2`, on unix): log records,
    /// panic messages and anything else written there
    Stdio,
    /// Only log records (`env_logger`'s target); a panic's message still goes
    /// to stderr
    Records,
}

/// How an app logs
#[derive(Clone, Debug)]
pub struct Setup<'a> {
    filter: &'a str,
    file: Option<PathBuf>,
    is_app: fn(&Path) -> bool,
    capture: Capture,
    append: bool,
}

impl<'a> Setup<'a> {
    /// Log at `filter` (`env_logger`'s syntax; `RUST_LOG` overrides it) to
    /// stderr. Until [`file`](Self::file) names one there is no log file.
    /// The other defaults: the app is [`is_installed_app`], the file takes
    /// [`Capture::Stdio`] and is appended to.
    pub fn new(filter: &'a str) -> Setup<'a> {
        Setup { filter, file: None, is_app: is_installed_app, capture: Capture::Stdio, append: true }
    }

    /// Where the app writes when [`is_app`](Self::is_app) says this
    /// executable is the app and stderr isn't a terminal (`None`: never)
    pub fn file(mut self, path: Option<PathBuf>) -> Self {
        self.file = path;
        self
    }

    /// Which executables log to the file ([`is_installed_app`] or
    /// [`in_app_bundle`], or the app's own test)
    pub fn is_app(mut self, test: fn(&Path) -> bool) -> Self {
        self.is_app = test;
        self
    }

    pub fn capture(mut self, capture: Capture) -> Self {
        self.capture = capture;
        self
    }

    /// Append to the file (true) or start it empty (false). The run before
    /// has been moved aside either way, so this only matters when that move
    /// failed.
    pub fn append(mut self, append: bool) -> Self {
        self.append = append;
        self
    }

    /// The file this run writes, if it writes one: decided from the
    /// executable and stderr, not opened
    pub fn file_for_this_run(&self) -> Option<&Path> {
        let path = self.file.as_deref()?;
        let is_app = std::env::current_exe().is_ok_and(|exe| (self.is_app)(&exe));
        (is_app && !std::io::stderr().is_terminal()).then_some(path)
    }
}

/// Set up logging for the process (once, first thing in `main`)
pub fn init(setup: &Setup) {
    let file = setup.file_for_this_run().and_then(|path| open_rotated(path, setup.append));
    let mut pipe = None;
    if let Some(file) = file {
        match setup.capture {
            Capture::Stdio => redirect_stdio(&file),
            Capture::Records => pipe = Some(file),
        }
    }
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(setup.filter));
    if let Some(file) = pipe {
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    builder.init();
}

/// Open `path` for this run's log: create its folder, move the last run's
/// file to `<stem>.previous.log` (replacing the one before), then open it
/// (appending, or empty). `None` if it can't be opened.
pub fn open_rotated(path: &Path, append: bool) -> Option<File> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::rename(path, previous(path));
    let file = if append { std::fs::OpenOptions::new().create(true).append(true).open(path) } else { File::create(path) };
    file.ok()
}

/// Where the run before's log is kept: `flint.log` → `flint.previous.log`
pub fn previous(path: &Path) -> PathBuf {
    path.with_extension("previous.log")
}

/// Point stdout and stderr at `file` (unix; elsewhere nothing happens)
pub fn redirect_stdio(file: &File) {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: dup2 on descriptors this process owns
        unsafe {
            libc::dup2(file.as_raw_fd(), 1);
            libc::dup2(file.as_raw_fd(), 2);
        }
    }
    #[cfg(not(unix))]
    let _ = file;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_run_before_is_kept_once() {
        let dir = crate::fs::tests::scratch("log-rotate");
        let path = dir.join("logs/demo.log");
        for (run, append) in [("one", true), ("two", true), ("three", false)] {
            let mut f = open_rotated(&path, append).unwrap();
            writeln!(f, "{run}").unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "three\n");
        assert_eq!(std::fs::read_to_string(dir.join("logs/demo.previous.log")).unwrap(), "two\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn previous_keeps_the_stem() {
        assert_eq!(previous(Path::new("/l/markify.log")), Path::new("/l/markify.previous.log"));
        // A profile log next to a database (Flint's `<FLINT_DB>.log`)
        assert_eq!(previous(Path::new("/t/demo.db.log")), Path::new("/t/demo.db.previous.log"));
    }

    #[test]
    fn no_file_unless_named_and_the_app() {
        assert_eq!(Setup::new("info").file_for_this_run(), None);
        // The test binary is under target/, so neither test calls it the app
        let named = Setup::new("info").file(Some("/tmp/x.log".into()));
        assert_eq!(named.file_for_this_run(), None);
        assert_eq!(named.clone().is_app(in_app_bundle).file_for_this_run(), None);
        // An app that counts every executable still only logs to the file without a terminal
        let always = named.is_app(|_| true);
        let expect = (!std::io::stderr().is_terminal()).then_some(Path::new("/tmp/x.log"));
        assert_eq!(always.file_for_this_run(), expect);
    }
}
