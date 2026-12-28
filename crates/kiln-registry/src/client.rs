//! Asking a registry what it has.

use crate::release::{stays_inside, APPS_FILE};
use crate::signed::{verify, PublicKey};
use crate::{App, PackedFile, Registry, RegistryError, Release};
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::Duration;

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
    registry: Registry,
    /// For `apps.json`
    json: kiln_net::Client,
    /// For packed apps
    packed: kiln_net::Client,
}

/// Longest `apps.json` read
const MAX_JSON: u64 = 4 * 1024 * 1024;

impl RegistryClient {
    pub fn new(registry: Registry) -> RegistryClient {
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
        RegistryClient { registry, json, packed }
    }

    /// Every app (`None`: a newer format than this can read)
    pub fn apps(&self) -> Result<Option<Vec<App>>, RegistryError> {
        // First: without a key there is no use in asking
        let public_key = PublicKey::parse(&self.registry.public_key)?;
        let json = match self.locate(APPS_FILE)? {
            Location::File(path) => std::fs::read(&path).map_err(|err| missing_or_io(APPS_FILE, err))?,
            Location::Web(url) => {
                let response = self.json.get(&url, &[("Cache-Control", "no-cache")])?;
                check_status(&url, response.status)?;
                response.body
            }
        };
        verify(&json, &public_key)
    }

    /// The release to move to: newer than the installed build, packed for its
    /// target and able to read its data. A registry in a newer format has none.
    pub fn newer_release(&self, installed: &InstalledBuild<'_>) -> Result<Option<Release>, RegistryError> {
        let apps = self.apps()?.unwrap_or_default();
        let release = apps.into_iter().find(|app| app.id == installed.app).map(|app| app.release);
        Ok(release.filter(|release| {
            release.build > installed.build
                && release.files.contains_key(installed.target)
                && installed.data_version.is_none_or(|version| release.reads_data(version))
        }))
    }

    /// A packed app's bytes as they arrive. Nothing is checked: compare them
    /// with [`PackedFile::size`] and [`PackedFile::sha256`].
    pub fn open_packed(&self, file: &PackedFile) -> Result<Box<dyn Read + Send>, RegistryError> {
        match self.locate(&file.url)? {
            Location::File(path) => {
                Ok(Box::new(std::fs::File::open(&path).map_err(|err| missing_or_io(&file.url, err))?))
            }
            Location::Web(url) => {
                let stream = self.packed.stream(&url, &[])?;
                check_status(&url, stream.status)?;
                Ok(Box::new(stream.into_reader()))
            }
        }
    }

    /// Where a file is that the registry calls `url`
    fn locate(&self, url: &str) -> Result<Location, RegistryError> {
        if is_web(url) {
            return Ok(Location::Web(url.into()));
        }
        if !stays_inside(url) {
            let reason = "it is outside the registry".to_string();
            return Err(RegistryError::Malformed { file: url.into(), reason });
        }
        let address = &self.registry.address;
        Ok(if is_web(address) {
            Location::Web(format!("{}/{url}", address.trim_end_matches('/')))
        } else {
            Location::File(Path::new(address.as_ref()).join(url))
        })
    }
}

enum Location {
    File(std::path::PathBuf),
    Web(String),
}

fn is_web(address: &str) -> bool {
    let lower = address.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn missing_or_io(file: &str, err: std::io::Error) -> RegistryError {
    match err.kind() {
        ErrorKind::NotFound => RegistryError::Missing(file.into()),
        _ => err.into(),
    }
}

fn check_status(url: &str, status: u16) -> Result<(), RegistryError> {
    let url = kiln_net::redact(url).to_string();
    match status {
        200 => Ok(()),
        404 => Err(RegistryError::Missing(url)),
        _ => Err(RegistryError::Status { url, status }),
    }
}
