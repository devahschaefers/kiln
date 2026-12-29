//! What the updater keeps beside an installed app.

use crate::disk::remove_all;
use kiln_core::single::{InstanceLock, LockError};
use kiln_registry::Release;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// `.<name>-updates` beside the installed folder, so on the same disk: the
/// two folders of an exchange have to be
#[derive(Clone, Debug)]
pub(crate) struct UpdatesFolder(pub PathBuf);

impl UpdatesFolder {
    pub fn beside(installed: &Path) -> UpdatesFolder {
        let mut name = OsString::from(".");
        name.push(installed.file_name().unwrap_or_default());
        name.push("-updates");
        UpdatesFolder(installed.with_file_name(name))
    }

    /// Holds the app to exchange with the installed one: the one that is ready;
    /// after the exchange, the one it replaced, which may have to go back
    pub fn standby(&self) -> PathBuf {
        self.0.join("standby")
    }

    /// Holds the app the installed one replaced, until the next update
    pub fn previous(&self) -> PathBuf {
        self.0.join("previous")
    }

    /// Holds an app being unpacked and checked
    pub fn incoming(&self) -> PathBuf {
        self.0.join("incoming")
    }

    /// The packed app. It stays only while it can't be signed, so as not to be
    /// downloaded again.
    pub fn download(&self) -> PathBuf {
        self.0.join("download.tar.zst")
    }

    /// For what signing an app writes
    #[cfg(target_os = "macos")]
    pub fn signing_scratch(&self) -> PathBuf {
        self.0.join("signing-scratch")
    }

    pub fn helper(&self) -> PathBuf {
        self.0.join("helper")
    }

    /// Held while the helper is at work
    pub fn helper_lock(&self) -> PathBuf {
        self.0.join("helper.lock")
    }

    /// Held while a release is being made ready, by the app or by another
    /// program that updates it
    pub fn preparing_lock(&self) -> PathBuf {
        self.0.join("preparing.lock")
    }

    pub fn helper_is_at_work(&self) -> bool {
        matches!(InstanceLock::acquire(&self.helper_lock()), Err(LockError::Held))
    }

    pub fn data_copy(&self) -> PathBuf {
        self.0.join("data-copy")
    }

    /// There once a new build has started that will say when it is up
    pub fn new_build_started(&self) -> PathBuf {
        self.0.join("new-build-started")
    }

    /// The build number of a new build that came up
    pub fn build_that_is_up(&self) -> PathBuf {
        self.0.join("build-that-is-up")
    }

    /// After an exchange that is there to stay: what is in `standby` is the
    /// app that was replaced
    pub fn keep_replaced_app(&self) -> io::Result<()> {
        // Empty when there was none: a first install
        if std::fs::remove_dir(self.standby()).is_ok() {
            return Ok(());
        }
        remove_all(&self.previous())?;
        std::fs::rename(self.standby(), self.previous())
    }

    /// Delete all of it, but no copy of the user's data
    pub fn remove(&self) -> io::Result<()> {
        for entry in std::fs::read_dir(&self.0)? {
            let entry = entry?;
            if !entry.file_name().to_string_lossy().starts_with("data-") {
                remove_all(&entry.path())?;
            }
        }
        // Stays if there is such a copy
        let _ = std::fs::remove_dir(&self.0);
        Ok(())
    }

    fn record(&self) -> PathBuf {
        self.0.join("record.json")
    }

    /// Add a line to `log`, for whoever looks into an update that went wrong
    pub fn log(&self, line: &str) {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.0.join("log"));
        let _ = log.and_then(|mut log| writeln!(log, "{} {line}", kiln_core::time::now_secs()));
    }

    /// Empty when there is none, or it makes no sense
    pub fn read_record(&self) -> Record {
        std::fs::read(self.record()).ok().and_then(|json| serde_json::from_slice(&json).ok()).unwrap_or_default()
    }

    pub fn write_record(&self, record: &Record) {
        let json = serde_json::to_vec_pretty(record).expect("the record is plain JSON");
        if let Err(err) = kiln_core::fs::write_atomic(&self.record(), &json) {
            self.log(&format!("cannot write the record: {err}"));
        }
    }
}

/// What is remembered from one launch to the next. Builds other than the one
/// that wrote it read it, so fields are only ever added.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Record {
    /// The release in `standby`
    pub ready: Option<Release>,
    /// Builds that didn't come up, not to be offered again
    pub failed_builds: Vec<u64>,
    /// Until the app has shown it
    pub unshown_failure: Option<FailedUpdate>,
}

/// An update that didn't work. The app is on the build it was on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedUpdate {
    pub build: u64,
    pub version: String,
    pub reason: String,
}
