//! The part of the updater that runs in the app: finding, downloading and
//! checking a newer release, and handing over to the helper.

use crate::disk::remove_all;
use crate::helper::{self, Move};
use crate::updates_folder::{FailedUpdate, Record, UpdatesFolder};
use crate::{signature, InstalledApp};
use kiln_registry::{packed_folder, this_target, InstalledBuild, PackedFile, RegistryClient, RegistryError, Release};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What there is to show about updates
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Nothing,
    Downloading {
        release: Release,
        received: u64,
        size: u64,
    },
    /// [`Updater::restart_into_update`] moves to it
    Ready(Release),
    /// Until [`Updater::failure_was_shown`]. Nothing was lost.
    LastUpdateFailed(FailedUpdate),
}

/// Why [`Updater::check`] found nothing out. Worth a log line; there is
/// nothing to show, and a later check may work.
#[derive(Debug)]
pub enum CheckError {
    /// This program isn't the installed app (a development build), or its
    /// folders can't be updated
    CannotUpdate(String),
    Registry(RegistryError),
    /// The download isn't the release, or not one for this app
    BadDownload(String),
    /// No room, or a folder that can't be written
    Io(io::Error),
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckError::CannotUpdate(reason) => write!(f, "this app can't be updated: {reason}"),
            CheckError::Registry(err) => fmt::Display::fmt(err, f),
            CheckError::BadDownload(reason) => write!(f, "bad download: {reason}"),
            CheckError::Io(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl std::error::Error for CheckError {}

impl From<RegistryError> for CheckError {
    fn from(err: RegistryError) -> Self {
        CheckError::Registry(err)
    }
}

impl From<io::Error> for CheckError {
    fn from(err: io::Error) -> Self {
        CheckError::Io(err)
    }
}

/// An app's updates. Cheap to clone; clones are the same updater.
#[derive(Clone)]
pub struct Updater(Arc<Shared>);

struct Shared {
    app: InstalledApp,
    /// This program within the installed folder, or why it can't be updated
    program: Result<PathBuf, String>,
    updates: UpdatesFolder,
    registry: RegistryClient,
    /// The helper opened this build and waits to hear that it is up
    helper_waits: AtomicBool,
    /// One check at a time
    checking: Mutex<()>,
    progress: Mutex<Progress>,
    on_change: Mutex<Option<OnChange>>,
}

type OnChange = Arc<dyn Fn(UpdateState) + Send + Sync>;

#[derive(Default)]
struct Progress {
    record: Record,
    /// And the bytes received so far
    downloading: Option<(Release, u64)>,
    /// Waiting for this app to quit
    helper: Option<Child>,
}

impl Progress {
    fn helper_is_waiting(&mut self) -> bool {
        self.helper.as_mut().is_some_and(|helper| matches!(helper.try_wait(), Ok(None)))
    }
}

impl Updater {
    pub(crate) fn new(app: InstalledApp, program: Result<PathBuf, String>, opened_by_helper: bool) -> Updater {
        let updates = UpdatesFolder::beside(&app.folder);
        let record = if program.is_ok() { updates.read_record() } else { Record::default() };
        let updater = Updater(Arc::new(Shared {
            registry: RegistryClient::new(app.registry.clone()),
            app,
            program,
            updates,
            helper_waits: AtomicBool::new(opened_by_helper),
            checking: Mutex::default(),
            progress: Mutex::new(Progress { record, ..Progress::default() }),
            on_change: Mutex::default(),
        }));
        if !opened_by_helper {
            updater.tidy();
        }
        updater
    }

    /// Say that the app is up: its data open and its window drawn. A build
    /// just installed that doesn't say so is replaced by the one before it.
    pub fn is_up(&self) {
        let Shared { app, updates, helper_waits, .. } = &*self.0;
        if helper_waits.swap(false, Ordering::SeqCst) {
            let build = app.build.to_string();
            if let Err(err) = kiln_core::fs::write_atomic(&updates.build_that_is_up(), build.as_bytes()) {
                updates.log(&format!("cannot say that build {build} is up: {err}"));
            }
            self.tidy();
        }
    }

    /// What to show now
    pub fn state(&self) -> UpdateState {
        let progress = lock(&self.0.progress);
        if let Some(failure) = &progress.record.unshown_failure {
            UpdateState::LastUpdateFailed(failure.clone())
        } else if let Some(release) = &progress.record.ready {
            UpdateState::Ready(release.clone())
        } else if let Some((release, received)) = &progress.downloading {
            let size = release.files.get(&this_target()).map_or(0, |file| file.size);
            UpdateState::Downloading { release: release.clone(), received: *received, size }
        } else {
            UpdateState::Nothing
        }
    }

    /// Call `f` with each new state, on whichever thread changed it
    pub fn on_change(&self, f: impl Fn(UpdateState) + Send + Sync + 'static) {
        *lock(&self.0.on_change) = Some(Arc::new(f));
    }

    /// The failure has been shown: don't show it again
    pub fn failure_was_shown(&self) {
        self.change(|progress| progress.record.unshown_failure = None);
    }

    /// Ask the registry, and download and check a newer release so that it is
    /// ready. Blocks for as long as that takes.
    pub fn check(&self) -> Result<UpdateState, CheckError> {
        let Shared { app, program, registry, checking, helper_waits, .. } = &*self.0;
        if let Err(reason) = program {
            return Err(CheckError::CannotUpdate(reason.clone()));
        }
        let _checking = lock(checking);
        // Until this build is up, the one it replaced is where a new one would go
        if helper_waits.load(Ordering::SeqCst) {
            return Ok(self.state());
        }
        let target = this_target();
        let installed =
            InstalledBuild { app: &app.id, target: &target, build: app.build, data_version: Some(app.data_version) };
        let offered = registry.newer_release(&installed)?;
        let (ready, failed) = {
            let record = &lock(&self.0.progress).record;
            (record.ready.as_ref().map(|release| release.build), record.failed_builds.clone())
        };
        match offered.filter(|release| !failed.contains(&release.build)) {
            Some(release) if ready == Some(release.build) => {}
            Some(release) => {
                self.change(|progress| progress.downloading = Some((release.clone(), 0)));
                let downloaded = self.download(&release, &release.files[&target]);
                if downloaded.is_err() {
                    let _ = remove_all(&self.0.updates.incoming());
                }
                let _ = remove_all(&self.0.updates.download());
                self.change(|progress| {
                    progress.downloading = None;
                    downloaded.and_then(|()| Ok(self.make_ready(progress, release)?))
                })?;
            }
            // It was withdrawn since
            None if ready.is_some() => self.change(|progress| {
                if !progress.helper_is_waiting() {
                    progress.record.ready = None;
                    let _ = remove_all(&self.0.updates.next());
                }
            }),
            None => {}
        }
        Ok(self.state())
    }

    /// Move to the release that is ready as soon as this app has quit, which
    /// it should do next: say so to the user if it doesn't, as nothing happens
    /// then
    pub fn restart_into_update(&self) -> io::Result<()> {
        let Shared { app, program, .. } = &*self.0;
        let mut progress = lock(&self.0.progress);
        if progress.helper_is_waiting() {
            return Ok(());
        }
        let (Some(release), Ok(program)) = (&progress.record.ready, program) else {
            return Err(io::Error::other("no update is ready"));
        };
        let changes_data = release.data_version != app.data_version;
        let limits = &app.time_limits;
        let helper = helper::start(&Move {
            installed: app.folder.canonicalize()?,
            program: program.clone(),
            new_build: release.build,
            new_version: release.version.clone(),
            changes_data,
            data_paths: app.data_paths.clone(),
            quit_limit: limits.quit,
            start_limit: if changes_data { limits.start_with_data_change } else { limits.start },
        })?;
        progress.helper = Some(helper);
        Ok(())
    }

    /// Download a release's packed app, check it, and unpack it into `incoming`
    fn download(&self, release: &Release, file: &PackedFile) -> Result<(), CheckError> {
        let Shared { app, program, updates, registry, .. } = &*self.0;
        fs::create_dir_all(&updates.0)?;
        remove_all(&updates.incoming())?;
        fs::create_dir(updates.incoming())?;

        let mut packed = File::create(updates.download())?;
        // One byte more than it should have is enough to know it is wrong
        let mut body = registry.open_packed(&app.id, file)?.take(file.size.saturating_add(1));
        let (mut hash, mut received) = (Sha256::new(), 0u64);
        let mut buffer = vec![0; 256 * 1024];
        loop {
            let length = body.read(&mut buffer)?;
            if length == 0 {
                break;
            }
            packed.write_all(&buffer[..length])?;
            hash.update(&buffer[..length]);
            let percent = |received: u64| received.saturating_mul(100) / file.size.max(1);
            let before = percent(received);
            received += length as u64;
            if percent(received) != before {
                self.change(|progress| progress.downloading = Some((release.clone(), received)));
            }
        }
        if received != file.size {
            return Err(CheckError::BadDownload(format!("not the {} bytes it should have", file.size)));
        }
        if format!("{:x}", hash.finalize()) != file.sha256.to_ascii_lowercase() {
            return Err(CheckError::BadDownload("its SHA-256 is another one".into()));
        }

        // Under the installed folder's name, which macOS bundles need to end in .app
        let new = updates.incoming().join(app.folder.file_name().unwrap_or_default());
        packed_folder::unpack(File::open(updates.download())?, &new)?;
        let program = new.join(program.as_deref().unwrap_or("".as_ref()));
        if !program.is_file() {
            return Err(CheckError::BadDownload(format!("it has no {}", program.display())));
        }
        if cfg!(target_os = "macos") {
            signature::check(&app.folder, &new).map_err(CheckError::BadDownload)?;
        }
        Ok(())
    }

    /// Put what was downloaded in place of what was ready
    fn make_ready(&self, progress: &mut Progress, release: Release) -> io::Result<()> {
        let updates = &self.0.updates;
        if progress.helper_is_waiting() {
            // It is about to install what is there
            return remove_all(&updates.incoming());
        }
        progress.record.ready = None;
        updates.write_record(&progress.record);
        remove_all(&updates.next())?;
        fs::rename(updates.incoming(), updates.next())?;
        progress.record.ready = Some(release);
        Ok(())
    }

    /// Settle what the last update left behind, however far it got
    fn tidy(&self) {
        let Shared { app, program, updates, .. } = &*self.0;
        if program.is_err() || !updates.0.exists() {
            return;
        }
        let _ = remove_all(&updates.data_copy());
        let ready = lock(&self.0.progress).record.ready.as_ref().map(|release| release.build);
        match ready {
            // This build came from `next`, and the one it replaced is there now
            Some(build) if build == app.build => {
                let kept =
                    remove_all(&updates.previous()).and_then(|()| fs::rename(updates.next(), updates.previous()));
                if let Err(err) = kept {
                    updates.log(&format!("the build before {build} was not kept: {err}"));
                }
            }
            // A newer one was installed by other means
            Some(build) if build < app.build => {
                let _ = remove_all(&updates.next());
            }
            Some(_) if updates.next().exists() => return,
            Some(_) => {}
            None => return,
        }
        self.change(|progress| progress.record.ready = None);
    }

    /// Change the progress, write down what is to be remembered, and tell
    /// whoever shows it
    fn change<T>(&self, change: impl FnOnce(&mut Progress) -> T) -> T {
        let result = {
            let mut progress = lock(&self.0.progress);
            let before = progress.record.clone();
            let result = change(&mut progress);
            if progress.record != before {
                self.0.updates.write_record(&progress.record);
            }
            result
        };
        let on_change = lock(&self.0.on_change).clone();
        if let Some(on_change) = on_change {
            on_change(self.state());
        }
        result
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
