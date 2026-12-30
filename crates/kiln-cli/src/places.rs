//! Where the registry, the apps and their data are on this Mac.

use kiln_core::dirs::AppDirs;
use kiln_core::env;
use kiln_update::{Registry, TimeLimits, KILN_REGISTRY};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// This tool's own id in the registry
pub const KILN: &str = "kiln";

/// Those `kiln` works with
pub struct Places {
    pub registry: Registry,
    /// Folders with apps. A new one goes into the first that can be written.
    pub applications: Vec<PathBuf>,
    pub home: PathBuf,
}

impl Places {
    /// The variables are for trying things out away from the real apps
    pub fn from_environment() -> Result<Places, String> {
        let home = kiln_core::dirs::home().ok_or("there is no $HOME")?;
        let text = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let registry = match (text("KILN_REGISTRY_ADDRESS"), text("KILN_REGISTRY_PUBLIC_KEY")) {
            (None, None) => KILN_REGISTRY,
            (Some(address), Some(public_key)) => Registry::new(address, public_key),
            _ => return Err("KILN_REGISTRY_ADDRESS and KILN_REGISTRY_PUBLIC_KEY go together".into()),
        };
        let applications = match env::path("KILN_APPLICATIONS") {
            Some(folder) => vec![folder],
            None => vec!["/Applications".into(), home.join("Applications")],
        };
        Ok(Places { registry, applications, home })
    }

    /// Where `script/install-kiln` puts this tool
    pub fn kilns_folder(&self) -> PathBuf {
        self.home.join(".local/lib/kiln")
    }

    /// What the shell finds it by
    pub fn kilns_link(&self) -> PathBuf {
        self.home.join(".local/bin/kiln")
    }

    /// Where an app keeps its data: each of Kiln's apps has its folder from
    /// [`AppDirs`], under its id. This tool keeps none.
    pub fn data_folder(&self, id: &str) -> Option<PathBuf> {
        // (`AppDirs` are constants in the apps, hence the leak)
        (id != KILN).then(|| AppDirs::new(String::leak(id.into())).data_dir_in(&self.home))
    }

    /// `path` for people: `~/Library/…`
    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(inside) => format!("~/{}", inside.display()),
            Err(_) => path.display().to_string(),
        }
    }
}

/// How long to wait for an app, or as many seconds as `KILN_TIME_LIMIT` says
pub fn time_limits() -> TimeLimits {
    match env::parse("KILN_TIME_LIMIT").map(Duration::from_secs) {
        Some(limit) => TimeLimits { quit: limit, start: limit, start_with_data_change: limit, sign: limit },
        None => TimeLimits::default(),
    }
}
