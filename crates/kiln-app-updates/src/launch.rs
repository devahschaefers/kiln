//! From an app's `main` to its updater.

use kiln_core::build_info::BuildInfo;
use kiln_update::{InstalledApp, Registry, TimeLimits, Updater, KILN_REGISTRY};
use std::path::{Path, PathBuf};

/// Debug builds only: the registry to ask in place of Kiln's, as
/// `<address> <public key>`, for checks of updates from end to end
const TEST_REGISTRY: &str = "KILN_TEST_REGISTRY";

/// What `main` is to do
pub enum Launch {
    /// Start, with an updater if this is an installed app that can be updated
    Start(Option<Updater>),
    /// Exit at once and touch nothing: this process was the updater's helper, or
    /// the helper is at work and opens the app itself when it is done
    Exit,
}

/// Call this before the app's log, its instance lock and its data.
///
/// Only a packaged build (it has a number) in the place an install puts it has
/// an updater, so `cargo run`, tests and checks never ask the network.
/// `data_paths` are what is put back if a newer build doesn't come up: see
/// [`InstalledApp::data_paths`].
pub fn launch(build: &BuildInfo, data_paths: Vec<PathBuf>) -> Launch {
    let Some(number) = build.build else { return Launch::Start(None) };
    let program = std::env::current_exe().and_then(|program| program.canonicalize()).unwrap_or_default();
    let folder = installed_folder(&program, build.app);
    let updater = kiln_update::launch(InstalledApp {
        id: build.app.into(),
        build: number,
        data_version: build.data_version,
        // The helper runs from elsewhere, and doesn't look at this
        folder: folder.clone().unwrap_or_else(|| "/nowhere/not-installed".into()),
        data_paths,
        registry: registry(),
        time_limits: TimeLimits::default(),
    });
    match updater {
        Some(updater) => Launch::Start(folder.map(|_| updater)),
        None => Launch::Exit,
    }
}

fn registry() -> Registry {
    if cfg!(debug_assertions) {
        if let Some(registry) = std::env::var(TEST_REGISTRY).ok().as_deref().and_then(|test| test.split_once(' ')) {
            return Registry::new(registry.0, registry.1);
        }
    }
    KILN_REGISTRY
}

/// The folder `program` is installed in: `X.app` on macOS, `lib/<id>` elsewhere.
/// Not one that the updater keeps beside it.
fn installed_folder(program: &Path, id: &str) -> Option<PathBuf> {
    let folder = if cfg!(target_os = "macos") {
        // X.app/Contents/MacOS/x
        kiln_core::dirs::is_installed_app(program).then(|| program.ancestors().nth(3)).flatten()?
    } else {
        program.parent().filter(|folder| folder.ends_with(Path::new("lib").join(id)))?
    };
    let kept_by_the_updater = folder.iter().any(|name| {
        let name = name.to_string_lossy();
        name.starts_with('.') && name.ends_with("-updates")
    });
    (!kept_by_the_updater).then(|| folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_installed_app_is_updated() {
        let (installed, folder, kept) = if cfg!(target_os = "macos") {
            (
                "/Applications/Notes.app/Contents/MacOS/notes",
                "/Applications/Notes.app",
                "/Applications/.Notes.app-updates/previous/Notes.app/Contents/MacOS/notes",
            )
        } else {
            ("/home/me/.local/lib/notes/notes", "/home/me/.local/lib/notes", "/home/me/.local/lib/.notes-updates/lib/notes/notes")
        };
        assert_eq!(installed_folder(Path::new(installed), "notes"), Some(folder.into()));
        let built = "/home/me/kiln/target/release/notes";
        let bundled = "/home/me/kiln/target/release/Notes.app/Contents/MacOS/notes";
        for elsewhere in [kept, built, bundled, ""] {
            assert_eq!(installed_folder(Path::new(elsewhere), "notes"), None, "{elsewhere}");
        }
    }

    #[test]
    fn a_development_build_has_no_updater() {
        let build = BuildInfo { app: "notes", build: None, version: "0.1.0", data_version: 1, oldest_data_version: 1, data_paths: &[] };
        assert!(matches!(launch(&build, vec![]), Launch::Start(None)));
        let packaged_but_not_installed = BuildInfo { build: Some(7), ..build };
        assert!(matches!(launch(&packaged_but_not_installed, vec![]), Launch::Start(None)));
    }
}
