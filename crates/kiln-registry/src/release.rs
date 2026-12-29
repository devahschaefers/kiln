//! What a registry says about its apps.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path};

/// The one file a registry is read from
pub const APPS_FILE: &str = "apps.json";

/// Beside it: the registry's signature over the whole of that file, as
/// `ssh-keygen -Y verify` takes it. Kiln's own programs don't need it; the
/// script that first installs `kiln` has nothing else to check a signature with.
pub const APPS_SIGNATURE_FILE: &str = "apps.json.sig";

/// An app in the registry
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    /// Lowercase letters, digits, `-` and `_`
    pub id: String,
    /// What people call it
    pub name: String,
    /// The one to offer. Earlier ones aren't in the registry.
    pub release: Release,
}

/// One release of an app
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Orders releases, alone
    pub build: u64,
    /// For people
    pub version: String,
    /// The commit it was built from
    pub commit: String,
    /// `2026-12-28T04:00:00Z`
    pub published_at: String,
    /// What's new, a line each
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
    /// Where it is: a whole web address, or a path under the registry's
    pub url: String,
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

/// Is `name` safe as part of a file name: lowercase letters, digits, `-` and
/// `_`? App ids and targets are.
pub(crate) fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Does `path` stay in the folder it is joined to?
pub(crate) fn stays_inside(path: &str) -> bool {
    !path.is_empty() && Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_paths_that_leave_their_folder_are_told() {
        assert!(is_plain_name("macos-aarch64") && is_plain_name("linux-x86_64"));
        for bad in ["", ".", "..", "a/b", "/a", "A", "a b", "é"] {
            assert!(!is_plain_name(bad), "{bad}");
        }
        assert!(stays_inside("files/folio-3-linux-x86_64.tar.zst"));
        for bad in ["", "../x", "files/../../x", "/etc/passwd", "."] {
            assert!(!stays_inside(bad), "{bad}");
        }
    }
}
