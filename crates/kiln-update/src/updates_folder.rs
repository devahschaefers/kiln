//! What the updater keeps beside an installed app.

use kiln_registry::Release;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::Write;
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

    pub fn data_copy(&self) -> PathBuf {
        self.0.join("data-copy")
    }

    /// The build number of a new build that came up
    pub fn build_that_is_up(&self) -> PathBuf {
        self.0.join("build-that-is-up")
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
