//! Where an app keeps its files, keyed by the app's id.
//!
//! | | macOS | elsewhere |
//! |---|---|---|
//! | [`AppDirs::data_dir`] | `~/Library/Application Support/<id>` | `$XDG_CONFIG_HOME/<id>` or `~/.config/<id>` |
//! | [`AppDirs::cache_dir`] | `~/Library/Caches/<id>` | `$XDG_CACHE_HOME/<id>` or `~/.cache/<id>` |
//! | [`AppDirs::log_dir`] | `~/Library/Logs/<logs name>` | the same (only a bundled `.app` logs to a file) |
//!
//! `~` is `$HOME`, or `.` when it is unset. An `XDG_*` variable that is empty
//! or a relative path counts as unset, as the XDG spec has it: it would name
//! another folder in every working directory.
//!
//! An app can also name a *profile* variable ([`AppDirs::profile_env`]):
//! when it points at a file (Flint's `FLINT_DB`), the app keeps that run's
//! files beside it instead. How it names them stays the app's business; this
//! only reads the variable.
//!
//! ```
//! use kiln_core::dirs::AppDirs;
//! const DIRS: AppDirs = AppDirs::new("notes").logs_name("Notes").profile_env("NOTES_DB");
//! let db = DIRS.profile().unwrap_or_else(|| DIRS.data_dir().join("notes.db"));
//! # let _ = db;
//! ```

use std::path::{Path, PathBuf};

/// One app's folders. Cheap and `const`, so an app declares one constant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppDirs {
    id: &'static str,
    logs: &'static str,
    profile_env: Option<&'static str>,
}

impl AppDirs {
    /// Folders named `id` (lowercase by convention); the log folder too,
    /// unless [`logs_name`](Self::logs_name) says otherwise
    pub const fn new(id: &'static str) -> AppDirs {
        AppDirs { id, logs: id, profile_env: None }
    }

    /// The log folder's name (macOS shows `~/Library/Logs/<name>` in
    /// Console, so apps use their display name there)
    pub const fn logs_name(mut self, name: &'static str) -> AppDirs {
        self.logs = name;
        self
    }

    /// The environment variable that, when set, points at a profile file
    /// the app keeps a run's files beside (see [`profile`](Self::profile))
    pub const fn profile_env(mut self, var: &'static str) -> AppDirs {
        self.profile_env = Some(var);
        self
    }

    pub const fn id(&self) -> &'static str {
        self.id
    }

    /// The profile file, when the profile variable is set and not empty
    pub fn profile(&self) -> Option<PathBuf> {
        crate::env::path(self.profile_env?)
    }

    /// Settings and data that must survive (the app's database, sign-in)
    pub fn data_dir(&self) -> PathBuf {
        self.data_dir_in(&home_or_dot())
    }

    /// [`data_dir`](Self::data_dir) under a given home folder
    pub fn data_dir_in(&self, home: &Path) -> PathBuf {
        data_dir(home, self.id, cfg!(target_os = "macos"), std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
    }

    /// What can be fetched or rebuilt again (images, lyrics, audio)
    pub fn cache_dir(&self) -> PathBuf {
        self.cache_dir_in(&home_or_dot())
    }

    /// [`cache_dir`](Self::cache_dir) under a given home folder
    pub fn cache_dir_in(&self, home: &Path) -> PathBuf {
        cache_dir(home, self.id, cfg!(target_os = "macos"), std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
    }

    /// Where a bundled app's log goes
    pub fn log_dir(&self) -> PathBuf {
        self.log_dir_in(&home_or_dot())
    }

    /// [`log_dir`](Self::log_dir) under a given home folder
    pub fn log_dir_in(&self, home: &Path) -> PathBuf {
        home.join("Library/Logs").join(self.logs)
    }
}

/// `$HOME` as set (`None` when unset)
pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `$HOME`, or `.` when it is unset
pub fn home_or_dot() -> PathBuf {
    home().unwrap_or_else(|| PathBuf::from("."))
}

/// `~/Downloads`
pub fn downloads_dir() -> PathBuf {
    home_or_dot().join("Downloads")
}

/// Is `exe` an installed app: inside a `.app` bundle (`X.app/Contents/MacOS/exe`)
/// that isn't in one of cargo's target folders, where `script/app --bundle-only`
/// leaves one? Such a folder is called `target`, or has cargo's `CACHEDIR.TAG`.
pub fn is_installed_app(exe: &Path) -> bool {
    let in_bundle = exe.parent().is_some_and(|macos| {
        macos.ends_with("Contents/MacOS")
            && macos.parent().and_then(|c| c.parent()).is_some_and(|app| app.extension().is_some_and(|e| e == "app"))
    });
    let is_target = |folder: &Path| folder.ends_with("target") || folder.join("CACHEDIR.TAG").exists();
    in_bundle && !exe.ancestors().any(is_target)
}

/// Does `exe`'s path run through an app bundle (`.app/Contents/MacOS/`)?
/// Flint's test: unlike [`is_installed_app`], a bundle under `target/` counts.
pub fn in_app_bundle(exe: &Path) -> bool {
    exe.to_string_lossy().contains(".app/Contents/MacOS/")
}

fn data_dir(home: &Path, id: &str, macos: bool, xdg_config: Option<PathBuf>) -> PathBuf {
    if macos {
        home.join("Library/Application Support").join(id)
    } else {
        xdg(xdg_config).unwrap_or_else(|| home.join(".config")).join(id)
    }
}

fn cache_dir(home: &Path, id: &str, macos: bool, xdg_cache: Option<PathBuf>) -> PathBuf {
    if macos {
        home.join("Library/Caches").join(id)
    } else {
        xdg(xdg_cache).unwrap_or_else(|| home.join(".cache")).join(id)
    }
}

/// An `XDG_*` folder, if it's one the spec allows
fn xdg(dir: Option<PathBuf>) -> Option<PathBuf> {
    dir.filter(|d| d.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: AppDirs = AppDirs::new("demo").logs_name("Demo").profile_env("KILN_CORE_TEST_PROFILE");

    #[test]
    fn macos_folders() {
        let home = Path::new("/Users/me");
        assert_eq!(data_dir(home, "demo", true, Some("/x".into())), Path::new("/Users/me/Library/Application Support/demo"));
        assert_eq!(cache_dir(home, "demo", true, Some("/x".into())), Path::new("/Users/me/Library/Caches/demo"));
        assert_eq!(APP.log_dir_in(home), Path::new("/Users/me/Library/Logs/Demo"));
    }

    #[test]
    fn xdg_folders() {
        let home = Path::new("/home/me");
        assert_eq!(data_dir(home, "demo", false, None), Path::new("/home/me/.config/demo"));
        assert_eq!(cache_dir(home, "demo", false, None), Path::new("/home/me/.cache/demo"));
        assert_eq!(data_dir(home, "demo", false, Some("/cfg".into())), Path::new("/cfg/demo"));
        assert_eq!(cache_dir(home, "demo", false, Some("/c".into())), Path::new("/c/demo"));
        for not_a_folder in ["", ".", "cache", "../cache"] {
            assert_eq!(data_dir(home, "demo", false, Some(not_a_folder.into())), Path::new("/home/me/.config/demo"));
            assert_eq!(cache_dir(home, "demo", false, Some(not_a_folder.into())), Path::new("/home/me/.cache/demo"));
        }
    }

    #[test]
    fn installed_app_or_any_bundle() {
        let installed = Path::new("/Applications/Markify.app/Contents/MacOS/markify");
        let home = Path::new("/Users/me/Applications/Markify.app/Contents/MacOS/markify");
        let bundle_only = Path::new("/Users/me/src/Markify/target/release/Markify.app/Contents/MacOS/markify");
        let cargo_run = Path::new("/Users/me/src/Markify/target/debug/markify");
        let not_app = Path::new("/opt/Markify.bundle/Contents/MacOS/markify");
        assert!(is_installed_app(installed) && is_installed_app(home));
        assert!(!is_installed_app(bundle_only) && !is_installed_app(cargo_run) && !is_installed_app(not_app));
        assert!(in_app_bundle(installed) && in_app_bundle(bundle_only));
        assert!(!in_app_bundle(cargo_run) && !in_app_bundle(not_app));
    }

    #[test]
    fn a_bundle_in_a_target_folder_by_another_name_is_not_installed() {
        let folder = std::env::temp_dir().join(format!("kiln-core-dirs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let bundled = folder.join("release/Markify.app/Contents/MacOS/markify");
        assert!(is_installed_app(&bundled));
        std::fs::write(folder.join("CACHEDIR.TAG"), "").unwrap();
        assert!(!is_installed_app(&bundled));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_log_folder_defaults_to_the_id() {
        assert_eq!(AppDirs::new("demo").log_dir_in(Path::new("/h")), Path::new("/h/Library/Logs/demo"));
    }

    #[test]
    fn a_profile_is_read_only_when_named_and_set() {
        assert_eq!(AppDirs::new("demo").profile(), None);
        std::env::set_var("KILN_CORE_TEST_PROFILE", "");
        assert_eq!(APP.profile(), None);
        std::env::set_var("KILN_CORE_TEST_PROFILE", "/tmp/demo.db");
        assert_eq!(APP.profile(), Some(PathBuf::from("/tmp/demo.db")));
        std::env::remove_var("KILN_CORE_TEST_PROFILE");
    }
}
