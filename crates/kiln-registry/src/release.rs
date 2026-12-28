//! What the registry's JSON files hold.

use crate::RegistryError;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path};

/// The `format` this crate writes, and the newest it can read
pub(crate) const FORMAT: u32 = 1;

pub(crate) const APPS_FILE: &str = "apps.json";
pub(crate) const LATEST_FILE: &str = "latest.json";

/// An app in the registry
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    /// Lowercase letters, digits, `-` and `_`: it names the app's folder
    pub id: String,
    /// What people call it
    pub name: String,
}

/// `apps.json`
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct AppsFile {
    pub apps: Vec<App>,
}

/// `<app>/latest.json`
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct LatestFile {
    /// The build to offer (`None`: every release is withdrawn)
    pub build: Option<u64>,
    #[serde(default)]
    pub withdrawn: Vec<u64>,
}

/// One release of an app
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub app: String,
    /// Orders releases, alone
    pub build: u64,
    /// For people
    pub version: String,
    #[serde(default)]
    pub commit: String,
    /// `2026-12-28T04:00:00Z`
    #[serde(default)]
    pub published_at: String,
    /// What's new, a line each
    #[serde(default)]
    pub notes: Vec<String>,
    /// The shape of the data this build writes
    pub data_version: u32,
    /// The oldest shape of data it can bring up to date
    pub oldest_data_version: u32,
    /// The packed app for each target ([`this_target`])
    pub files: BTreeMap<String, PackedFile>,
}

/// An app's folder, packed
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedFile {
    /// Within the app's folder in the registry
    pub path: String,
    /// Of the packed file, in lowercase hex
    pub sha256: String,
    /// Of the packed file, in bytes
    pub size: u64,
}

impl Release {
    /// Can this build read data of this version, bringing it up to date if
    /// it's older?
    pub fn reads_data(&self, data_version: u32) -> bool {
        (self.oldest_data_version..=self.data_version).contains(&data_version)
    }
}

/// The kind of machine this program was built for: `macos-aarch64`,
/// `linux-x86_64`
pub fn this_target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Is `name` safe as one folder or file name: lowercase letters, digits, `-`
/// and `_`? App ids and targets are.
pub(crate) fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Does `path` stay in the folder it is joined to?
pub(crate) fn stays_inside(path: &str) -> bool {
    !path.is_empty() && Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))
}

/// A registry file with its `format`
#[derive(Serialize)]
struct WithFormat<'a, T> {
    format: u32,
    #[serde(flatten)]
    content: &'a T,
}

pub(crate) fn to_json<T: Serialize>(content: &T) -> Vec<u8> {
    let mut json =
        serde_json::to_vec_pretty(&WithFormat { format: FORMAT, content }).expect("registry files are plain JSON");
    json.push(b'\n');
    json
}

/// Read a registry file: `None` when a newer `format` wrote it
pub(crate) fn from_json<T: DeserializeOwned>(file: &str, json: &[u8]) -> Result<Option<T>, RegistryError> {
    #[derive(Deserialize)]
    struct Format {
        format: u32,
    }
    let malformed = |err: serde_json::Error| RegistryError::Malformed { file: file.into(), reason: err.to_string() };
    // Alone first: a newer format may have changed the shape of everything else
    let Format { format } = serde_json::from_slice(json).map_err(malformed)?;
    if format > FORMAT {
        return Ok(None);
    }
    serde_json::from_slice(json).map(Some).map_err(malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_design_docs_example_reads() {
        let json = br#"{ "format": 1, "app": "folio", "build": 1153, "version": "0.1.0", "commit": "34dfeed",
            "published_at": "2026-12-28T04:00:00Z", "notes": ["Several PDFs open as tabs"], "a_later_field": [1],
            "data_version": 7, "oldest_data_version": 1,
            "files": { "macos-aarch64": { "path": "files/1153/macos-aarch64.tar.zst", "sha256": "ab", "size": 1 } } }"#;
        let release: Release = from_json("x.json", json).unwrap().unwrap();
        assert_eq!((release.build, release.data_version), (1153, 7));
        assert!(release.reads_data(1) && release.reads_data(7) && !release.reads_data(0) && !release.reads_data(8));
        assert_eq!(from_json::<Release>("x.json", &to_json(&release)).unwrap().unwrap(), release);
    }

    #[test]
    fn a_newer_format_is_none_and_garbage_an_error() {
        assert!(from_json::<LatestFile>("x", br#"{"format": 2, "build": {"now": "an object"}}"#).unwrap().is_none());
        for garbage in ["", "<html>", "{}", "[]", r#"{"format":1,"build":"x"}"#] {
            let err = from_json::<LatestFile>("x", garbage.as_bytes()).err().unwrap();
            assert!(matches!(err, RegistryError::Malformed { .. }), "{garbage}: {err}");
        }
    }

    #[test]
    fn names_and_paths_that_leave_their_folder_are_told() {
        assert!(is_plain_name("macos-aarch64") && is_plain_name("linux-x86_64"));
        for bad in ["", ".", "..", "a/b", "/a", "A", "a b", "é"] {
            assert!(!is_plain_name(bad), "{bad}");
        }
        assert!(stays_inside("files/3/linux-x86_64.tar.zst"));
        for bad in ["", "../x", "files/../../x", "/etc/passwd", "."] {
            assert!(!stays_inside(bad), "{bad}");
        }
    }
}
