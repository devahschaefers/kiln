//! The part of the updater that runs in the app: finding, downloading and
//! checking a newer release, and handing over to the helper.

use crate::data_copy;
use crate::disk::remove_all;
use crate::helper::{self, Move, StartedBy};
#[cfg(target_os = "macos")]
use crate::signing::{self, SigningError, SigningTools};
use crate::updates_folder::{FailedUpdate, Record, UpdatesFolder};
use crate::{InstalledApp, TimeLimits};
use kiln_core::build_info;
use kiln_core::single::{InstanceLock, LockError};
use kiln_registry::{
    packed_folder, this_target, InstalledBuild, PackedFile, Registry, RegistryClient, RegistryError, Release,
};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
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
    /// A new build is here, but this Mac can't sign it as the installed app is
    /// signed. Worth showing: until that is put right there are no updates.
    /// Each check tries again, without downloading it again.
    CannotSign(FailedUpdate),
    /// Until [`Updater::report_failure_shown`]. Nothing was lost.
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
    /// The app and another program that updates it are at it at the same time:
    /// the other one is making a release ready
    Busy,
    /// The download isn't the release, or not one for this app
    BadDownload(String),
    /// The release is this build, from before there was an updater. It could
    /// never say that it is up, and would be undone after a while of use.
    HasNoUpdater(u64),
    /// No room, or a folder that can't be written
    Io(io::Error),
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckError::CannotUpdate(reason) => write!(f, "this app can't be updated: {reason}"),
            CheckError::Registry(err) => fmt::Display::fmt(err, f),
            CheckError::Busy => f.write_str("an update is being made ready already"),
            CheckError::BadDownload(reason) => write!(f, "bad download: {reason}"),
            CheckError::HasNoUpdater(build) => write!(f, "build {build} is from before Kiln's updater"),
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

/// An app as another program finds it
#[derive(Clone, Debug)]
pub struct OtherApp {
    /// Its id in the registry
    pub id: String,
    /// `None`: it isn't installed yet
    pub build: Option<u64>,
    /// `None`: not known, so any release may change the shape of the data
    pub data_version: Option<u32>,
    /// Where it is installed, or is to be
    pub folder: PathBuf,
    /// Its program, within that folder
    pub program: PathBuf,
    /// As in [`InstalledApp`]
    pub data_paths: Vec<PathBuf>,
    pub registry: Registry,
    pub time_limits: TimeLimits,
}

/// While this lives, nobody else makes a release of the app ready: not the
/// app's own updater, nor another program. Only a release that is ready is ever
/// installed, so what is installed doesn't change either, except to one that
/// was ready before.
pub struct PreparingLock {
    _lock: InstanceLock,
}

impl PreparingLock {
    /// For the app installed in `folder`, or that is to be
    pub fn acquire(folder: &Path) -> Result<PreparingLock, CheckError> {
        // Where a link leads: what the updater keeps is beside the folder itself
        let folder = folder.canonicalize().unwrap_or(folder.to_path_buf());
        let updates = UpdatesFolder::beside(&folder);
        fs::create_dir_all(&updates.0)?;
        match InstanceLock::acquire(&updates.preparing_lock()) {
            Ok(lock) => Ok(PreparingLock { _lock: lock }),
            Err(LockError::Held) => Err(CheckError::Busy),
            Err(LockError::Create { err, .. } | LockError::Lock(err)) => Err(err.into()),
        }
    }
}

/// Is the app installed in `folder` being moved to another build right now, by
/// whichever program? Until that is over, the new build may be undone.
pub fn is_moving(folder: &Path) -> bool {
    // Where a link leads: what the updater keeps is beside the folder itself
    let folder = folder.canonicalize().unwrap_or(folder.to_path_buf());
    UpdatesFolder::beside(&folder).helper_is_at_work()
}

/// An app's updates. Cheap to clone; clones are the same updater.
#[derive(Clone)]
pub struct Updater(Arc<Shared>);

/// The app that is updated, by itself or by another program
struct App {
    id: String,
    /// 0 when it isn't installed yet: any release is newer
    build: u64,
    /// `None`: not known, as only another program than the app can say
    data_version: Option<u32>,
    folder: PathBuf,
    data_paths: Vec<PathBuf>,
    time_limits: TimeLimits,
}

struct Shared {
    app: App,
    /// This isn't the app but another program
    for_other_app: bool,
    /// This program within the installed folder, or why it can't be updated
    program: Result<PathBuf, String>,
    updates: UpdatesFolder,
    registry: RegistryClient,
    #[cfg(target_os = "macos")]
    signing_tools: SigningTools,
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
    cannot_sign: Option<FailedUpdate>,
    /// Waiting for this app to quit
    helper: Option<Child>,
}

/// What became of a release that is downloaded and whole
enum Prepared {
    /// It is in `incoming`
    Installable,
    /// Why not. Only a Mac app needs to be signed.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    CannotSign(String),
}

impl Progress {
    fn helper_is_waiting(&mut self) -> bool {
        self.helper.as_mut().is_some_and(|helper| matches!(helper.try_wait(), Ok(None)))
    }
}

impl Updater {
    pub(crate) fn new(app: InstalledApp, program: Result<PathBuf, String>, opened_by_helper: bool) -> Updater {
        let InstalledApp { id, build, data_version, folder, data_paths, registry, time_limits } = app;
        let app = App { id, build, data_version: Some(data_version), folder, data_paths, time_limits };
        let updater = Updater::with(app, registry, false, program, opened_by_helper);
        if !opened_by_helper {
            updater.tidy();
        }
        updater
    }

    /// The updates of an app that isn't this program, for a program that
    /// manages apps. It needs [`crate::run_as_helper_if_asked`] first thing in
    /// its `main`.
    pub fn for_other_app(app: OtherApp) -> Updater {
        let OtherApp { id, build, data_version, folder, program, data_paths, registry, time_limits } = app;
        // Where a link leads: what the updater keeps is beside the folder itself
        let folder = folder.canonicalize().unwrap_or(folder);
        let program = crate::data_is_apart(&folder, &data_paths).map(|()| program);
        let app = App { id, build: build.unwrap_or(0), data_version, folder, data_paths, time_limits };
        Updater::with(app, registry, true, program, false)
    }

    fn with(
        app: App,
        registry: Registry,
        for_other_app: bool,
        program: Result<PathBuf, String>,
        opened_by_helper: bool,
    ) -> Updater {
        let updates = UpdatesFolder::beside(&app.folder);
        let record = if program.is_ok() { updates.read_record() } else { Record::default() };
        Updater(Arc::new(Shared {
            registry: RegistryClient::new(registry),
            #[cfg(target_os = "macos")]
            signing_tools: SigningTools::new(app.time_limits.sign),
            app,
            for_other_app,
            program,
            updates,
            helper_waits: AtomicBool::new(opened_by_helper),
            checking: Mutex::default(),
            progress: Mutex::new(Progress { record, ..Progress::default() }),
            on_change: Mutex::default(),
        }))
    }

    /// Say that the app is up: its data open and its window drawn. A build
    /// just installed that doesn't say so is replaced by the one before it.
    pub fn report_up(&self) {
        let Shared { app, updates, helper_waits, .. } = &*self.0;
        if !helper_waits.load(Ordering::SeqCst) {
            // Left by an update that was cut short, or by a program that moved
            // the app to this build while it was closed
            let _ = remove_all(&updates.data_copy());
        } else {
            let build = app.build.to_string();
            match kiln_core::fs::write_atomic(&updates.build_that_is_up(), build.as_bytes()) {
                Ok(()) => {
                    helper_waits.store(false, Ordering::SeqCst);
                    self.tidy();
                }
                // The helper will put the old build and its data back, so both have to stay
                Err(err) => updates.log(&format!("cannot say that build {build} is up: {err}")),
            }
        }
    }

    /// Say that the app goes on without the data it had, which it couldn't open.
    /// A copy from before this build is then kept for good, where
    /// [`report_up`](Self::report_up) would delete it. (On trial the app is to
    /// end instead, and the copy is put back.)
    pub fn report_data_unreadable(&self) {
        let Shared { updates, helper_waits, .. } = &*self.0;
        if helper_waits.load(Ordering::SeqCst) {
            return;
        }
        match data_copy::keep_copy(&updates.data_copy()) {
            Ok(None) => {}
            Ok(Some(kept)) => {
                updates.log(&format!("the data could not be opened; a copy from before this build is in {}", kept.display()))
            }
            Err(err) => updates.log(&format!("the data could not be opened, nor its copy kept: {err}")),
        }
    }

    /// Whether this build was just installed and hasn't said that it
    /// [is up](Self::report_up). Ending now puts the one before it back, which is
    /// what to do when it can't open its data.
    pub fn is_on_trial(&self) -> bool {
        self.0.helper_waits.load(Ordering::SeqCst)
    }

    /// What to show now
    pub fn state(&self) -> UpdateState {
        let progress = lock(&self.0.progress);
        // The app shows that one itself
        let unshown_failure = progress.record.unshown_failure.as_ref().filter(|_| !self.0.for_other_app);
        if let Some(failure) = unshown_failure {
            UpdateState::LastUpdateFailed(failure.clone())
        } else if let Some(release) = &progress.record.ready {
            UpdateState::Ready(release.clone())
        } else if let Some((release, received)) = &progress.downloading {
            let size = release.files.get(&this_target()).map_or(0, |file| file.size);
            UpdateState::Downloading { release: release.clone(), received: *received, size }
        } else if let Some(failure) = &progress.cannot_sign {
            UpdateState::CannotSign(failure.clone())
        } else {
            UpdateState::Nothing
        }
    }

    /// Call `f` with each new state, on whichever thread changed it
    pub fn on_change(&self, f: impl Fn(UpdateState) + Send + Sync + 'static) {
        *lock(&self.0.on_change) = Some(Arc::new(f));
    }

    /// The failure has been shown: don't show it again
    pub fn report_failure_shown(&self) {
        self.change(|progress| {
            progress.record = self.0.updates.read_record();
            progress.record.unshown_failure = None;
        });
    }

    /// Ask the registry, and download and check a newer release so that it is
    /// ready. Blocks for as long as that takes.
    pub fn check(&self) -> Result<UpdateState, CheckError> {
        self.check_with(None)
    }

    /// The same for who has the app's [`PreparingLock`] already
    pub fn check_locked(&self, lock: &PreparingLock) -> Result<UpdateState, CheckError> {
        self.check_with(Some(lock))
    }

    fn check_with(&self, preparing_lock: Option<&PreparingLock>) -> Result<UpdateState, CheckError> {
        let Shared { app, program, registry, checking, helper_waits, updates, .. } = &*self.0;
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
            InstalledBuild { app: &app.id, target: &target, build: app.build, data_version: app.data_version };
        let offered = registry.newer_release(&installed)?;
        if offered.is_none() && !updates.0.exists() {
            return Ok(self.state());
        }
        let _own_lock = match preparing_lock {
            Some(_) => None,
            None => Some(PreparingLock::acquire(&app.folder)?),
        };
        // Another program may have changed it
        let mut record = updates.read_record();
        record.ready = record.ready.filter(|_| updates.standby().exists());
        if !app.folder.exists() {
            // Of one that was deleted by hand: what went wrong with it is no reason not to install
            // it, and after a move that was cut short what stands ready is the build before it
            record = Record::default();
        }
        lock(&self.0.progress).record = record;
        let (ready, cannot_sign, failed) = {
            let progress = lock(&self.0.progress);
            let ready = progress.record.ready.as_ref().map(|release| release.build);
            (ready, progress.cannot_sign.is_some(), progress.record.failed_builds.clone())
        };
        let offered = offered.filter(|release| !failed.contains(&release.build));
        // An older release was made the one to offer
        let no_longer_offered = offered.is_none() && ready.is_some();
        match offered {
            Some(release) if ready != Some(release.build) => self.get_ready(release, &target)?,
            _ if no_longer_offered || cannot_sign => self.change(|progress| {
                progress.cannot_sign = None;
                let _ = remove_all(&updates.download());
                if no_longer_offered && !updates.helper_is_at_work() {
                    progress.record.ready = None;
                    let _ = remove_all(&updates.standby());
                }
            }),
            _ => {}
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
        // Another program may have put another release there
        progress.record = self.0.updates.read_record();
        let (Some(release), Ok(program)) = (&progress.record.ready, program) else {
            return Err(io::Error::other("no update is ready"));
        };
        let mut to_do = self.move_to(release, program, StartedBy::App);
        to_do.installed = app.folder.canonicalize()?;
        progress.helper = Some(helper::start(&to_do)?);
        Ok(())
    }

    /// Move an [other app](Updater::for_other_app), which has to be closed, to
    /// the release that is ready, and wait until that is done or undone. With
    /// `open` the new build is opened, and if it doesn't come up the old one is
    /// put back, with its data, and opened. Without, the build before and a
    /// copy of its data stay in the updates folder. The error is for people.
    pub fn move_other_app(&self, open: bool) -> Result<(), String> {
        let record = self.0.updates.read_record();
        let (Some(release), Ok(program)) = (&record.ready, &self.0.program) else {
            return Err("no update is ready".into());
        };
        let to_do = self.move_to(release, program, StartedBy::OtherProgram { open });
        helper::run_from_other_program(&to_do).unwrap_or_else(|err| Err(err.to_string()))
    }

    /// [`is_moving`], for this app
    pub fn is_moving(&self) -> bool {
        self.0.updates.helper_is_at_work()
    }

    /// Is the installed app signed ad hoc? Then each of its builds is another
    /// app to macOS.
    #[cfg(target_os = "macos")]
    pub fn is_signed_ad_hoc(&self) -> bool {
        let Shared { app, program, updates, signing_tools, .. } = &*self.0;
        let code = signing::signed_code(&app.folder, program.as_deref().unwrap_or("".as_ref()));
        matches!(signing_tools.certificate(&code, &updates.signing_scratch()), Ok(None))
    }

    /// Only macOS apps are signed
    #[cfg(not(target_os = "macos"))]
    pub fn is_signed_ad_hoc(&self) -> bool {
        false
    }

    /// Did this build not come up when it was installed? It isn't offered again.
    pub fn failed_before(&self, build: u64) -> bool {
        self.0.updates.read_record().failed_builds.contains(&build)
    }

    /// Delete what the updater keeps beside an app that was uninstalled. A
    /// copy of the user's data stays: whether there is one.
    pub fn remove_updates(&self) -> io::Result<bool> {
        let updates = &self.0.updates;
        match updates.remove() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            removed => removed.map(|()| updates.0.exists()),
        }
    }

    fn move_to(&self, release: &Release, program: &Path, started_by: StartedBy) -> Move {
        let Shared { app, .. } = &*self.0;
        let changes_data = app.data_version != Some(release.data_version);
        let limits = &app.time_limits;
        Move {
            started_by,
            installed: app.folder.clone(),
            program: program.into(),
            new_build: release.build,
            new_version: release.version.clone(),
            changes_data,
            data_paths: app.data_paths.clone(),
            quit_limit: limits.quit,
            start_limit: if changes_data { limits.start_with_data_change } else { limits.start },
        }
    }

    /// Download a release and make it the one that is ready, if it can be
    fn get_ready(&self, release: Release, target: &str) -> Result<(), CheckError> {
        let updates = &self.0.updates;
        let prepared = self.prepare(&release, &release.files[target]);
        if !matches!(prepared, Ok(Prepared::Installable)) {
            let _ = remove_all(&updates.incoming());
        }
        if !matches!(prepared, Ok(Prepared::CannotSign(_))) {
            let _ = remove_all(&updates.download());
        }
        self.change(|progress| {
            progress.downloading = None;
            progress.cannot_sign = None;
            match prepared? {
                Prepared::Installable => self.make_ready(progress, release)?,
                Prepared::CannotSign(reason) => {
                    updates.log(&format!("build {} can't be signed: {reason}", release.build));
                    let (build, version) = (release.build, release.version);
                    progress.cannot_sign = Some(FailedUpdate { build, version, reason });
                }
            }
            Ok(())
        })
    }

    /// Download a release's packed app, unless it is there from the last time,
    /// unpack it into `incoming`, and sign it as the installed one is
    fn prepare(&self, release: &Release, file: &PackedFile) -> Result<Prepared, CheckError> {
        let Shared { app, program, updates, .. } = &*self.0;
        fs::create_dir_all(&updates.0)?;
        if !is_downloaded(&updates.download(), file) {
            self.download(release, file)?;
        }
        remove_all(&updates.incoming())?;
        fs::create_dir(updates.incoming())?;
        // Under the installed folder's name, which macOS bundles need to end in .app
        let new = updates.incoming().join(app.folder.file_name().unwrap_or_default());
        packed_folder::unpack(File::open(updates.download())?, &new)?;
        let program = program.as_deref().unwrap_or("".as_ref());
        if !new.join(program).is_file() {
            return Err(CheckError::BadDownload(format!("it has no {}", program.display())));
        }
        if helper::is_bundle(&new) && !build_info::file_in_bundle(&new).is_file() {
            return Err(CheckError::HasNoUpdater(release.build));
        }
        #[cfg(target_os = "macos")]
        {
            let scratch = updates.signing_scratch();
            remove_all(&scratch)?;
            let tools = &self.0.signing_tools;
            let new = signing::signed_code(&new, program);
            let signed = if app.folder.exists() {
                tools.sign_as_installed(&signing::signed_code(&app.folder, program), &new, &scratch)
            } else {
                tools.sign_first_install(&new)
            };
            match signed {
                Ok(()) => {}
                Err(SigningError::Damaged(reason)) => return Err(CheckError::BadDownload(reason)),
                Err(SigningError::CannotSign(reason)) => return Ok(Prepared::CannotSign(reason)),
            }
        }
        Ok(Prepared::Installable)
    }

    /// Download a release's packed app, and check that it is the one meant
    fn download(&self, release: &Release, file: &PackedFile) -> Result<(), CheckError> {
        self.change(|progress| progress.downloading = Some((release.clone(), 0)));
        let mut packed = File::create(self.0.updates.download())?;
        // One byte more than it should have is enough to know it is wrong
        let mut body = self.0.registry.open_packed(file)?.take(file.size.saturating_add(1));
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
        Ok(())
    }

    /// Put what was downloaded in place of what was ready
    fn make_ready(&self, progress: &mut Progress, release: Release) -> io::Result<()> {
        let updates = &self.0.updates;
        if updates.helper_is_at_work() {
            // It is about to install what is there
            return remove_all(&updates.incoming());
        }
        progress.record.ready = None;
        updates.write_record(&progress.record);
        remove_all(&updates.standby())?;
        fs::rename(updates.incoming(), updates.standby())?;
        progress.record.ready = Some(release);
        Ok(())
    }

    /// Settle what the last update left behind, however far it got
    fn tidy(&self) {
        let Shared { app, program, updates, .. } = &*self.0;
        if program.is_err() || !updates.0.exists() {
            return;
        }
        let ready = lock(&self.0.progress).record.ready.as_ref().map(|release| release.build);
        match ready {
            // This build came from `standby`, and the one it replaced is there now
            Some(build) if build == app.build => {
                if let Err(err) = updates.keep_replaced_app() {
                    updates.log(&format!("the build before {build} was not kept: {err}"));
                }
            }
            // A newer one was installed by other means
            Some(build) if build < app.build => {
                let _ = remove_all(&updates.standby());
            }
            Some(_) if updates.standby().exists() => return,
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

/// Is the packed file already at `path`, whole?
fn is_downloaded(path: &Path, file: &PackedFile) -> bool {
    let mut hash = Sha256::new();
    let size = File::open(path).and_then(|mut packed| io::copy(&mut packed, &mut hash));
    size.is_ok_and(|size| size == file.size) && format!("{:x}", hash.finalize()) == file.sha256.to_ascii_lowercase()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_registry::testing::TestRegistry;
    use kiln_registry::PackedBuild;

    #[test]
    fn a_copy_of_data_that_could_not_be_opened_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let app = |folder: &str| InstalledApp {
            id: "notes".into(),
            build: 2,
            data_version: 1,
            folder: dir.path().join(folder),
            data_paths: vec![],
            registry: Registry::new("/nowhere", ""),
            time_limits: TimeLimits::default(),
        };
        // As `kiln` leaves it, which moved the app while it was closed
        let with_copy = |folder: &str, on_trial: bool| {
            let updater = Updater::new(app(folder), Ok("notes".into()), on_trial);
            fs::create_dir_all(updater.0.updates.data_copy()).unwrap();
            fs::write(updater.0.updates.data_copy().join("0"), "a note").unwrap();
            updater
        };
        let kept = |updater: &Updater| {
            let entries = fs::read_dir(&updater.0.updates.0).unwrap().map(|entry| entry.unwrap());
            let mut kept = entries.filter(|entry| entry.file_name().to_string_lossy().starts_with("data-kept-"));
            kept.next().map(|folder| fs::read_to_string(folder.path().join("0")).unwrap())
        };

        let updater = with_copy("unreadable", false);
        updater.report_data_unreadable();
        updater.report_up();
        // The next time it is opened, on data begun anew
        Updater::new(app("unreadable"), Ok("notes".into()), false).report_up();
        assert_eq!(kept(&updater), Some("a note".into()));

        let updater = with_copy("readable", false);
        updater.report_up();
        assert!(!updater.0.updates.data_copy().exists() && kept(&updater).is_none());

        // The helper puts it back
        let updater = with_copy("on-trial", true);
        updater.report_data_unreadable();
        assert!(updater.0.updates.data_copy().exists() && updater.is_on_trial());
    }

    /// As the registry lists them from before. On a Mac the good one is then
    /// also signed, which takes a real program (see `signing_tests`).
    #[test]
    fn a_mac_app_without_an_updater_is_not_made_ready() {
        let dir = tempfile::tempdir().unwrap();
        let registry = TestRegistry::new(dir.path().join("registry"));
        let publish = |build: u64, has_updater: bool| {
            let app = dir.path().join(format!("built/{build}/Notes.app"));
            fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            fs::create_dir_all(app.join("Contents/Resources")).unwrap();
            fs::write(app.join("Contents/MacOS/notes"), "a program").unwrap();
            if has_updater {
                fs::write(build_info::file_in_bundle(&app), "{}").unwrap();
            }
            let packed = PackedBuild {
                app: "notes".into(),
                build,
                version: format!("0.{build}"),
                data_version: 1,
                oldest_data_version: 1,
                target: this_target(),
                compression: Default::default(),
            };
            registry.publish("Notes", &packed, &[], &app);
        };
        let updater = Updater::for_other_app(OtherApp {
            id: "notes".into(),
            build: None,
            data_version: None,
            folder: dir.path().join("Applications/Notes.app"),
            program: "Contents/MacOS/notes".into(),
            data_paths: vec![],
            registry: registry.registry(),
            time_limits: TimeLimits::default(),
        });

        publish(2, false);
        assert!(matches!(updater.check(), Err(CheckError::HasNoUpdater(2))));
        assert_eq!(updater.state(), UpdateState::Nothing);
        let updates = &updater.0.updates;
        assert!(!updates.standby().exists() && !updates.incoming().exists() && !updates.download().exists());
        assert!(updater.move_other_app(false).is_err());
        assert!(!dir.path().join("Applications/Notes.app").exists());

        if cfg!(not(target_os = "macos")) {
            publish(3, true);
            assert!(matches!(updater.check(), Ok(UpdateState::Ready(release)) if release.build == 3));
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod signing_tests {
    use super::*;
    use crate::signing::tests::{identity, script, sign, write_app};
    use kiln_registry::testing::TestRegistry;
    use kiln_registry::PackedBuild;

    /// What is ready has the installed app's signature; what can't be signed is
    /// shown, tried again and not downloaded again
    #[test]
    fn a_new_build_this_mac_cannot_sign() {
        let Some(identity) = identity() else { return };
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let folder = dir.path().join(name);
            fs::create_dir(&folder).unwrap();
            folder
        };
        let installed = write_app(&folder("installed"), "old");
        sign(&installed, &["--deep", "--sign", &identity]);
        let registry = TestRegistry::new(dir.path().join("registry"));
        let publish = |build: u64| {
            let app = write_app(&folder(&build.to_string()), "new");
            fs::write(build_info::file_in_bundle(&app), "{}").unwrap();
            // (`write_app` signed it without that file)
            sign(&app, &["--sign", "-"]);
            let packed = PackedBuild {
                app: "app".into(),
                build,
                version: format!("0.{build}"),
                data_version: 1,
                oldest_data_version: 1,
                target: this_target(),
                compression: Default::default(),
            };
            registry.publish("App", &packed, &[], &app);
            registry.folder.join(packed.file_name())
        };
        let packed = publish(2);

        let app = InstalledApp {
            id: "app".into(),
            build: 1,
            data_version: 1,
            folder: installed.clone(),
            data_paths: vec![],
            registry: registry.registry(),
            time_limits: TimeLimits { sign: std::time::Duration::from_secs(20), ..TimeLimits::default() },
        };
        let mut updater = Updater::new(app, Ok("Contents/MacOS/app".into()), false);
        let tools = |updater: &mut Updater, codesign: PathBuf| {
            Arc::get_mut(&mut updater.0).unwrap().signing_tools.codesign = codesign;
        };
        let refuses =
            "[[ $* == *--sign* ]] && { echo 'the key is locked' >&2; exit 1; }\nexec /usr/bin/codesign \"$@\"";
        let refuses = script(&dir.path().join("refuses"), refuses);
        let cannot_sign = |build: u64| {
            let (version, reason) = (format!("0.{build}"), "the key is locked".to_string());
            UpdateState::CannotSign(FailedUpdate { build, version, reason })
        };

        tools(&mut updater, refuses);
        assert_eq!(updater.check().unwrap(), cannot_sign(2));
        assert_eq!(updater.state(), cannot_sign(2));
        assert!(updater.restart_into_update().is_err());
        let updates = updater.0.updates.clone();
        let log = fs::read_to_string(updates.0.join("log")).unwrap();
        assert!(log.contains("build 2 can't be signed: the key is locked"), "{log}");
        assert!(!updates.standby().exists() && !updates.incoming().exists());
        assert_eq!(fs::read(installed.join("Contents/Resources/content")).unwrap(), b"old");
        // It could not be downloaded again, and needn't be
        fs::remove_file(&packed).unwrap();
        assert_eq!(updater.check().unwrap(), cannot_sign(2));
        // A newer one takes its place
        publish(3);
        assert_eq!(updater.check().unwrap(), cannot_sign(3));

        tools(&mut updater, "/usr/bin/codesign".into());
        assert!(matches!(updater.check().unwrap(), UpdateState::Ready(release) if release.build == 3));
        assert!(!updates.download().exists());
        let ready = updates.standby().join("App.app");
        let certificate = updater.0.signing_tools.certificate(&ready, &updates.signing_scratch()).unwrap();
        assert!(certificate == Some(identity), "signed as the installed app is");
    }
}
