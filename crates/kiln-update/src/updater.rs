//! The part of the updater that runs in the app: finding, downloading and
//! checking a newer release, and handing over to the helper.

use crate::disk::remove_all;
use crate::helper::{self, Move};
#[cfg(target_os = "macos")]
use crate::signing::{SigningError, SigningTools};
use crate::updates_folder::{FailedUpdate, Record, UpdatesFolder};
use crate::InstalledApp;
use kiln_registry::{packed_folder, this_target, InstalledBuild, PackedFile, RegistryClient, RegistryError, Release};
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
        let updates = UpdatesFolder::beside(&app.folder);
        let record = if program.is_ok() { updates.read_record() } else { Record::default() };
        let updater = Updater(Arc::new(Shared {
            registry: RegistryClient::new(app.registry.clone()),
            #[cfg(target_os = "macos")]
            signing_tools: SigningTools::new(app.time_limits.sign),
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
            match kiln_core::fs::write_atomic(&updates.build_that_is_up(), build.as_bytes()) {
                Ok(()) => self.tidy(),
                Err(err) => {
                    // The helper will put the old build and its data back, so both have to stay
                    helper_waits.store(true, Ordering::SeqCst);
                    updates.log(&format!("cannot say that build {build} is up: {err}"));
                }
            }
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
                let _ = remove_all(&self.0.updates.download());
                if no_longer_offered && !progress.helper_is_waiting() {
                    progress.record.ready = None;
                    let _ = remove_all(&self.0.updates.standby());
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
        let program = new.join(program.as_deref().unwrap_or("".as_ref()));
        if !program.is_file() {
            return Err(CheckError::BadDownload(format!("it has no {}", program.display())));
        }
        #[cfg(target_os = "macos")]
        {
            let scratch = updates.signing_scratch();
            remove_all(&scratch)?;
            match self.0.signing_tools.sign_as_installed(&app.folder, &new, &scratch) {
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
        if progress.helper_is_waiting() {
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
        let _ = remove_all(&updates.data_copy());
        let ready = lock(&self.0.progress).record.ready.as_ref().map(|release| release.build);
        match ready {
            // This build came from `standby`, and the one it replaced is there now
            Some(build) if build == app.build => {
                let kept =
                    remove_all(&updates.previous()).and_then(|()| fs::rename(updates.standby(), updates.previous()));
                if let Err(err) = kept {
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::signing::tests::{identity, script, sign, write_app};
    use crate::TimeLimits;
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
            let packed = PackedBuild {
                app: "app".into(),
                build,
                version: format!("0.{build}"),
                data_version: 1,
                oldest_data_version: 1,
                target: this_target(),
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
