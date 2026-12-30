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
pub mod processes;
#[cfg(target_os = "macos")]
mod signing;
mod updater;
mod updates_folder;

pub use kiln_registry::{Registry, Release, KILN_REGISTRY};
pub use updater::{CheckError, OtherApp, UpdateState, Updater};
pub use updates_folder::FailedUpdate;

use data_copy::DataCopy;
use kiln_core::single::{InstanceLock, LockError};
use std::path::{Path, PathBuf};
use std::time::Duration;
use updates_folder::UpdatesFolder;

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
pub fn launch(mut app: InstalledApp) -> Option<Updater> {
    if run_as_helper_if_asked() {
        return None;
    }
    let opened_by_helper = is_opened_by_helper();
    // Not for the processes this one starts
    std::env::remove_var(helper::OPENED_BY_HELPER);
    // Where a link leads: what the updater keeps is beside the folder itself
    app.folder = app.folder.canonicalize().unwrap_or(app.folder);
    let program = program_to_update(&app);
    if program.is_ok() && !opened_by_helper {
        let updates = UpdatesFolder::beside(&app.folder);
        let lock = InstanceLock::acquire(&updates.helper_lock());
        if matches!(lock, Err(LockError::Held)) {
            return None;
        }
        // Held until this is done, and the app opens its data after it
        if let Err(reason) = finish_putting_data_back(&updates) {
            let mut record = updates.read_record();
            if let Some(Release { build, version, .. }) = record.ready.clone() {
                record.unshown_failure = Some(FailedUpdate { build, version, reason });
                updates.write_record(&record);
            }
        }
    }
    if program.is_ok() && opened_by_helper {
        // Else the helper would take it for a build that can't say when it is up
        let _ = std::fs::write(UpdatesFolder::beside(&app.folder).new_build_started(), "");
    }
    Some(Updater::new(app, program, opened_by_helper))
}

/// Be the helper, if that is what this process was started for: whether it
/// was, and should end. [`launch`] does this too; it is for programs that use
/// [`Updater::for_other_app`], so that they can be its helper.
pub fn run_as_helper_if_asked() -> bool {
    let mut args = std::env::args_os().skip(1);
    let asked = args.next().is_some_and(|arg| arg == helper::ARGUMENT);
    if asked {
        helper::run(&args.next().unwrap_or_default());
    }
    asked
}

/// Did the helper open this program, as a build just installed? It waits for
/// [`Updater::is_up`].
pub fn is_opened_by_helper() -> bool {
    std::env::var_os(helper::OPENED_BY_HELPER).is_some()
}

/// If the helper was cut short while it put the data back
fn finish_putting_data_back(updates: &UpdatesFolder) -> Result<(), String> {
    let result = match DataCopy::finish_putting_back(updates.data_copy()) {
        None => return Ok(()),
        Some(result) => result,
    };
    match &result {
        Ok(None) => updates.log("finished putting the data back"),
        Ok(Some(replaced)) => {
            updates.log(&format!("finished putting the data back; what was there is in {}", replaced.display()))
        }
        Err(reason) => updates.log(reason),
    }
    result.map(|_| ())
}

/// The path without links, of which the end may not exist yet
fn where_it_leads(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => where_it_leads(parent).join(name),
        _ => path.to_path_buf(),
    })
}

/// This program's path within the installed folder, or why this app can't be
/// updated
fn program_to_update(app: &InstalledApp) -> Result<PathBuf, String> {
    let program = std::env::current_exe().and_then(|program| program.canonicalize()).map_err(|err| err.to_string())?;
    let program = program
        .strip_prefix(&app.folder)
        .map_err(|_| format!("{} is not the installed app in {}", program.display(), app.folder.display()))?;
    data_is_apart(&app.folder, &app.data_paths)?;
    Ok(program.to_path_buf())
}

/// Else the exchange would take the data along, or the copy would copy itself
fn data_is_apart(app_folder: &Path, data_paths: &[PathBuf]) -> Result<(), String> {
    let updates = UpdatesFolder::beside(app_folder).0;
    for path in data_paths {
        let real_path = where_it_leads(path);
        let apart = |other: &Path| !real_path.starts_with(other) && !other.starts_with(&real_path);
        if !path.is_absolute() || !apart(app_folder) || !apart(&updates) {
            return Err(format!("the data in {} is not apart from the app", path.display()));
        }
    }
    Ok(())
}
