//! Asking a registry what it has.

use crate::release::{from_json, is_plain_name, stays_inside, AppsFile, LatestFile, APPS_FILE, LATEST_FILE};
use crate::{App, PackedFile, RegistryError, Release};
use std::io::{ErrorKind, Read};
use std::path::PathBuf;
use std::time::Duration;

/// Where a registry is
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistrySource {
    /// On this machine, or mounted on it
    Folder(PathBuf),
    /// The address its files are under (`https://example.org/apps`)
    Web(String),
}

impl RegistrySource {
    /// An `http://` or `https://` address, or else a folder
    pub fn parse(text: &str) -> RegistrySource {
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            RegistrySource::Web(text.trim_end_matches('/').to_string())
        } else {
            RegistrySource::Folder(PathBuf::from(text))
        }
    }
}

/// What a registry has to know to say whether there is a newer release
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledBuild<'a> {
    pub app: &'a str,
    /// [`crate::this_target`], unless asking for another machine
    pub target: &'a str,
    pub build: u64,
    /// The shape of the data on this machine (`None`: any will do)
    pub data_version: Option<u32>,
}

/// Reads a registry. Every call blocks.
#[derive(Clone)]
pub struct RegistryClient {
    source: RegistrySource,
    /// For the JSON files
    json: kiln_net::Client,
    /// For packed apps
    packed: kiln_net::Client,
}

/// Longest JSON file read
const MAX_JSON: u64 = 4 * 1024 * 1024;

impl RegistryClient {
    pub fn new(source: RegistrySource) -> RegistryClient {
        let connect_timeout = Some(Duration::from_secs(20));
        let json = kiln_net::Client::new(kiln_net::Config {
            connect_timeout,
            max_body: MAX_JSON,
            ..kiln_net::Config::default()
        });
        let packed = kiln_net::Client::new(kiln_net::Config {
            connect_timeout,
            // So a connection that goes quiet ends some time
            timeout: Some(Duration::from_secs(60 * 60)),
            ..kiln_net::Config::default()
        });
        RegistryClient { source, json, packed }
    }

    /// Every app (none when a newer format wrote the list)
    pub fn apps(&self) -> Result<Vec<App>, RegistryError> {
        let json = self.read(APPS_FILE)?;
        Ok(from_json::<AppsFile>(APPS_FILE, &json)?.unwrap_or_default().apps)
    }

    /// The release to move to: newer than the installed build, not
    /// withdrawn, packed for its target and able to read its data. A registry
    /// in a newer format has none.
    pub fn newer_release(&self, installed: &InstalledBuild<'_>) -> Result<Option<Release>, RegistryError> {
        let app = installed.app;
        if !is_plain_name(app) {
            return Err(RegistryError::Refused(format!("{app:?} is not an app id")));
        }
        let latest_file = format!("{app}/{LATEST_FILE}");
        let Some(latest) = from_json::<LatestFile>(&latest_file, &self.read(&latest_file)?)? else {
            return Ok(None);
        };
        let Some(build) = latest.build.filter(|build| *build > installed.build && !latest.withdrawn.contains(build))
        else {
            return Ok(None);
        };
        let release_file = format!("{app}/releases/{build}.json");
        let Some(release) = from_json::<Release>(&release_file, &self.read(&release_file)?)? else {
            return Ok(None);
        };
        if release.app != app || release.build != build {
            let reason = format!("it is build {} of {:?}", release.build, release.app);
            return Err(RegistryError::Malformed { file: release_file, reason });
        }
        let reads_data = installed.data_version.is_none_or(|version| release.reads_data(version));
        let fits = reads_data && release.files.contains_key(installed.target);
        Ok(fits.then_some(release))
    }

    /// A packed app's bytes as they arrive. Nothing is checked: compare them
    /// with [`PackedFile::size`] and [`PackedFile::sha256`].
    pub fn open_packed(&self, app: &str, file: &PackedFile) -> Result<Box<dyn Read + Send>, RegistryError> {
        if !is_plain_name(app) || !stays_inside(&file.path) {
            let reason = "it is outside the app's folder".to_string();
            return Err(RegistryError::Malformed { file: file.path.clone(), reason });
        }
        let path = format!("{app}/{}", file.path);
        match &self.source {
            RegistrySource::Folder(folder) => match std::fs::File::open(folder.join(&path)) {
                Ok(file) => Ok(Box::new(file)),
                Err(err) if err.kind() == ErrorKind::NotFound => Err(RegistryError::Missing(path)),
                Err(err) => Err(err.into()),
            },
            RegistrySource::Web(base) => {
                let url = format!("{base}/{path}");
                let stream = self.packed.stream(&url, &[])?;
                check_status(&url, &path, stream.status)?;
                Ok(Box::new(stream.into_reader()))
            }
        }
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, RegistryError> {
        match &self.source {
            RegistrySource::Folder(folder) => match std::fs::read(folder.join(path)) {
                Ok(json) => Ok(json),
                Err(err) if err.kind() == ErrorKind::NotFound => Err(RegistryError::Missing(path.into())),
                Err(err) => Err(err.into()),
            },
            RegistrySource::Web(base) => {
                let url = format!("{base}/{path}");
                let response = self.json.get(&url, &[("Cache-Control", "no-cache")])?;
                check_status(&url, path, response.status)?;
                Ok(response.body)
            }
        }
    }
}

fn check_status(url: &str, path: &str, status: u16) -> Result<(), RegistryError> {
    match status {
        200 => Ok(()),
        404 => Err(RegistryError::Missing(path.into())),
        _ => Err(RegistryError::Status { url: kiln_net::redact(url).into(), status }),
    }
}
