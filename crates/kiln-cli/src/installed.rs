//! The apps on this Mac, read from their folders. None is ever run to learn
//! about it: a build that doesn't know the question would just open.

use crate::places::{time_limits, Places, KILN};
use kiln_core::build_info;
use kiln_update::processes::running_from;
use kiln_update::{OtherApp, Updater};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One of Kiln's apps, or this tool, installed on this Mac
#[derive(Clone, Debug)]
pub struct Installed {
    pub id: String,
    /// What people call it
    pub name: String,
    pub folder: PathBuf,
    pub build: u64,
    pub version: String,
    /// `None` for a build from before the bundle said so
    pub data_version: Option<u32>,
}

/// What is in `build-info.json`
#[derive(Deserialize)]
struct BuildInfoFile {
    build: Option<u64>,
    version: String,
    data_version: u32,
}

/// Of a bundle's `Info.plist`
#[derive(Deserialize)]
struct BundleInfo {
    #[serde(rename = "CFBundleIdentifier")]
    identifier: String,
    /// The number of commits, as the build number in the registry is
    #[serde(rename = "CFBundleVersion", default)]
    build: String,
    #[serde(rename = "CFBundleShortVersionString", default)]
    version: String,
}

impl Installed {
    /// All of them by name, this tool last
    pub fn all(places: &Places) -> Vec<Installed> {
        let mut apps: Vec<Installed> = Vec::new();
        for folder in &places.applications {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if let Some(app) = Installed::app_in(&entry.path()) {
                    // One in /Applications comes before one in ~/Applications
                    if apps.iter().all(|other| other.id != app.id) {
                        apps.push(app);
                    }
                }
            }
        }
        apps.sort_by(|a, b| a.name.cmp(&b.name));
        apps.extend(Installed::kiln_in(&places.kilns_folder()));
        apps
    }

    /// The one with this id, as it is now
    pub fn find(places: &Places, id: &str) -> Option<Installed> {
        Installed::all(places).into_iter().find(|app| app.id == id)
    }

    /// The app in this bundle, if it is one of Kiln's
    fn app_in(bundle: &Path) -> Option<Installed> {
        let name = bundle.file_name()?.to_str()?.strip_suffix(".app")?;
        let id = name.to_lowercase();
        // Before anything slower: there may be hundreds of apps
        if !bundle.join(program(&id)).is_file() {
            return None;
        }
        let info: BundleInfo = {
            let info = bundle.join("Contents/Info.plist");
            let json = Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-"]).arg(info).output().ok()?;
            serde_json::from_slice(&json.stdout).ok()?
        };
        // `dev.kiln.Folio`, and as Flint and Markify had it before: `dev.flint.Flint`
        if ![format!("dev.kiln.{name}"), format!("dev.{id}.{name}")].contains(&info.identifier) {
            return None;
        }
        let build_info: Option<BuildInfoFile> =
            read_json(&bundle.join("Contents/Resources").join(build_info::FILE_NAME));
        Some(Installed {
            name: name.into(),
            folder: bundle.into(),
            build: info.build.parse().unwrap_or(0),
            version: info.version,
            data_version: build_info.map(|info| info.data_version),
            id,
        })
    }

    /// This tool, installed in `folder`
    pub fn kiln_in(folder: &Path) -> Option<Installed> {
        let info: BuildInfoFile = read_json(&folder.join(build_info::FILE_NAME))?;
        Some(Installed {
            id: KILN.into(),
            name: KILN.into(),
            folder: folder.into(),
            build: info.build.unwrap_or(0),
            version: info.version,
            data_version: Some(info.data_version),
        })
    }

    pub fn is_kiln(&self) -> bool {
        self.id == KILN
    }

    pub fn is_open(&self) -> bool {
        !self.is_kiln() && !running_from(&self.folder).is_empty()
    }

    pub fn updater(&self, places: &Places) -> Updater {
        updater(places, &self.id, self.folder.clone(), Some(self))
    }
}

/// The updater of an app in `folder`, or that is to be installed there
pub fn updater(places: &Places, id: &str, folder: PathBuf, installed: Option<&Installed>) -> Updater {
    Updater::for_other_app(OtherApp {
        id: id.into(),
        build: installed.map(|app| app.build),
        data_version: installed.and_then(|app| app.data_version),
        folder,
        program: program(id),
        data_paths: places.data_folder(id).into_iter().collect(),
        registry: places.registry.clone(),
        time_limits: time_limits(),
    })
}

/// An app's program within its folder, as `script/release` packs it
fn program(id: &str) -> PathBuf {
    if id == KILN {
        KILN.into()
    } else {
        Path::new("Contents/MacOS").join(id)
    }
}

fn read_json<T: DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}
