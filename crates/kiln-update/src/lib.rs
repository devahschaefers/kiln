//! Moves an installed app to a newer release, or leaves it as it was. The
//! steps, and what to weigh for each app, are in `docs/updates.md`.
//!
//! ```no_run
//! use kiln_update::{launch, InstalledApp, TimeLimits, UpdateState, KILN_REGISTRY};
//!
//! // Before anything else: before the instance lock, the data and the window
//! let Some(updater) = launch(InstalledApp {
//!     id: "notes".into(),
//!     build: 1153,
//!     data_version: 7,
//!     folder: "/Applications/Notes.app".into(),
//!     data_paths: vec!["/Users/me/Library/Application Support/notes".into()],
//!     registry: KILN_REGISTRY,
//!     time_limits: TimeLimits::default(),
//! }) else {
//!     return;
//! };
//! // … open the data, draw the window …
//! updater.is_up();
//! // Now and then, on a background thread:
//! if let Ok(UpdateState::Ready(release)) = updater.check() {
//!     println!("Update ready: {:?}", release.notes);
//! }
//! // When asked to, and then quit:
//! updater.restart_into_update().unwrap();
//! ```

mod data_copy;
mod disk;
mod helper;
#[cfg(target_os = "macos")]
mod signing;
mod updater;
mod updates_folder;

pub use kiln_registry::{Registry, Release, KILN_REGISTRY};
pub use updater::{CheckError, UpdateState, Updater};
pub use updates_folder::FailedUpdate;

use kiln_core::single::{InstanceLock, LockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What an app tells the updater about itself
#[derive(Clone, Debug)]
pub struct InstalledApp {
    /// Its id in the registry
    pub id: String,
    pub build: u64,
    /// The shape of the data this build writes
    pub data_version: u32,
    /// The installed folder, exchanged whole: `Folio.app`, `~/.local/lib/folio`.
    /// The updater keeps its own files beside it, in `.<its name>-updates`.
    pub folder: PathBuf,
    /// Files and folders to put back if a new build doesn't come up: all the
    /// app's data, no caches. A SQLite file brings its `-wal` along.
    pub data_paths: Vec<PathBuf>,
    pub registry: Registry,
    pub time_limits: TimeLimits,
}

/// How long to wait before giving up
#[derive(Clone, Copy, Debug)]
pub struct TimeLimits {
    /// For the app to quit after [`Updater::restart_into_update`]. Default 1 minute.
    pub quit: Duration,
    /// For a new build to say it [is up](Updater::is_up). Default 1 minute.
    pub start: Duration,
    /// The same when it first has data to bring up to date. Default 10 minutes.
    pub start_with_data_change: Duration,
    /// For macOS to sign a new build, when it may first ask the user whether
    /// this app can use the key. Default 2 minutes.
    pub sign: Duration,
}

impl Default for TimeLimits {
    fn default() -> TimeLimits {
        let minute = Duration::from_secs(60);
        TimeLimits { quit: minute, start: minute, start_with_data_change: 10 * minute, sign: 2 * minute }
    }
}

/// Call this first thing in `main`. `None`: exit at once, without opening
/// anything. This process was the helper that moves the app to a new build,
/// or that helper is at work and will open the app itself.
pub fn launch(app: InstalledApp) -> Option<Updater> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == helper::ARGUMENT) {
        helper::run(&args.next().unwrap_or_default());
        return None;
    }
    let opened_by_helper = std::env::var_os(helper::OPENED_BY_HELPER).is_some();
    // Not for the processes this one starts
    std::env::remove_var(helper::OPENED_BY_HELPER);
    let program = program_to_update(&app);
    if program.is_ok() && !opened_by_helper {
        let lock = InstanceLock::acquire(&updates_folder::UpdatesFolder::beside(&app.folder).helper_lock());
        if matches!(lock, Err(LockError::Held)) {
            return None;
        }
    }
    Some(Updater::new(app, program, opened_by_helper))
}

/// This program's path within the installed folder, or why this app can't be
/// updated
fn program_to_update(app: &InstalledApp) -> Result<PathBuf, String> {
    let folder = app.folder.canonicalize().map_err(|err| format!("{}: {err}", app.folder.display()))?;
    let program = std::env::current_exe().and_then(|program| program.canonicalize()).map_err(|err| err.to_string())?;
    let program = program
        .strip_prefix(&folder)
        .map_err(|_| format!("{} is not the installed app in {}", program.display(), folder.display()))?;
    let updates = updates_folder::UpdatesFolder::beside(&app.folder).0;
    for path in &app.data_paths {
        let apart = |other: &Path| !path.starts_with(other) && !other.starts_with(path);
        // Else the exchange would take the data along, or the copy would copy itself
        if !path.is_absolute() || !apart(&app.folder) || !apart(&updates) {
            return Err(format!("the data in {} is not apart from the app", path.display()));
        }
    }
    Ok(program.to_path_buf())
}
