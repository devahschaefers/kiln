//! `released-apps.json`, at the top of the repository: which of its apps are
//! released, and what they are built for.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

const FILE: &str = "released-apps.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleasedApps {
    pub apps: Vec<ReleasedApp>,
    /// What each is built for (`macos-aarch64`), and where
    pub targets: BTreeMap<String, Target>,
    /// Files and folders that every app is built from, beside its own
    shared_paths: Vec<String>,
}

/// It is in `apps/<id>`
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleasedApp {
    pub id: String,
    /// What people call it
    pub name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// The label of the GitHub runner that builds it
    pub runner: String,
}

impl ReleasedApps {
    pub fn read(repository: &Path) -> Result<ReleasedApps, String> {
        let json = std::fs::read(repository.join(FILE)).map_err(|err| format!("{FILE}: {err}"))?;
        serde_json::from_slice(&json).map_err(|err| format!("{FILE}: {err}"))
    }

    /// All that an app is built from
    pub fn paths(&self, app: &ReleasedApp) -> Vec<String> {
        [format!("apps/{}", app.id)].into_iter().chain(self.shared_paths.iter().cloned()).collect()
    }
}
