//! Markify: a native Spotify client in Flint's design language.
//!
//! Environment (see dev.rs and PLAN.md):
//! - `MARKIFY_FIXTURE=1`: the generated library, no network, no account, no sound
//! - `MARKIFY_OPEN=<screen>`: open a screen at start (debug aid)
//! - `MARKIFY_SHOT=<file.png>`: save the window's frame and quit (`screenshots` feature)
//! - `MARKIFY_AUDIO=1`: real sound; without it only the installed app plays
//!   sound (`MARKIFY_AUDIO=0` silences that too) and every other run uses the null sink

// Fields and hooks only the `screenshots` feature or later milestones use
#![cfg_attr(not(feature = "screenshots"), allow(dead_code))]

mod account;
mod app;
mod art;
mod dev;
mod edits;
mod elsewhere;
mod folders;
mod frame_stats;
mod interact;
mod keys;
mod links;
mod local_files;
mod mirror;
mod playlist_edits;
#[cfg(all(test, feature = "screenshots"))]
mod local_files_tests;
#[cfg(all(test, feature = "screenshots"))]
mod sign_in_tests;
#[cfg(all(test, feature = "screenshots"))]
mod devices_menu_tests;
#[cfg(all(test, feature = "screenshots"))]
mod playlist_tests;
mod prefetch;
mod recents;
mod selection;
mod session;
mod sign_in;
#[cfg(all(test, feature = "screenshots"))]
mod sign_out_tests;
mod song_drag;
mod updates;
mod views;
mod wash;

use gpui_kit::*;
use kiln_app_updates::{Launch, Updater};
use kiln_core::build_info::{build_number, BuildInfo};
use kiln_ui::shell::{self, WindowSpec};

/// What `markify --build-info` answers: read by whoever publishes this build
fn build_info() -> BuildInfo {
    BuildInfo {
        app: "markify",
        build: build_number(option_env!("KILN_BUILD_NUMBER")),
        version: env!("CARGO_PKG_VERSION"),
        data_version: markify_library::data_version(),
        oldest_data_version: markify_library::oldest_data_version(),
        data_paths: updates::DATA_PATHS,
    }
}

fn main() {
    if build_info().print_if_asked() {
        return;
    }
    let updater = match kiln_app_updates::launch(&build_info(), updates::data_paths()) {
        Launch::Start(updater) => updater,
        Launch::Exit => return,
    };
    init_logging();
    if updater.as_ref().is_some_and(Updater::is_on_trial) {
        updates::end_unless_library_opens();
    }

    let start = session::start();

    gpui_kit::application().with_assets(hearth::assets::ASSETS).run(move |cx: &mut App| {
        gpui_kit::init(cx);
        // Projected onto gpui-kit's theme too: its inputs' placeholder and
        // selection, and the blink hearth's caret follows (docs/projection.md)
        let mut theme = hearth::theme::kiln_theme();
        // Dev runs: carets a capture can always see, held still (through the
        // projection, which owns gpui-base's theme)
        if dev::still_caret() {
            theme.motion.caret_blink = false;
        }
        kiln_ui::install_with(theme, kiln_ui::theme::InstallOptions { project_gpui_kit: kiln_ui::theme::ProjectGpuiKit::Yes }, cx);
        if dev::shot_requested() || dev::open_request().is_some() {
            hearth::caret::show_in_inactive_windows(true);
        }
        app::bind_keys(cx);
        // The app menu: Settings…, Sign Out… (dimmed while there's nobody
        // signed in), then the usual Hide and Quit
        shell::bind_app_menu_actions(cx);
        let own = [
            MenuItem::action("Settings…", keys::OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Sign Out…", keys::SignOut),
            MenuItem::separator(),
        ];
        cx.set_menus([shell::app_menu("Markify", own)]);
        shell::quit_when_last_window_closes(cx);

        dev::apply_zoom();
        let (w, h) = dev::window_size();
        let mut for_the_window = Some((start, updater));
        WindowSpec::new("Markify", size(px(w), px(h)), size(px(hearth::zoom::MIN_WINDOW.0), px(hearth::zoom::MIN_WINDOW.1)))
            .transparent_titlebar(Some(point(px(20.), px(18.))))
            // A screenshot run floats, so a tiling window manager leaves its size alone
            .kind(dev::DEV.window_kind())
            .open(cx, |window, cx| {
                let (start, updater) = for_the_window.take().expect("one window");
                let updates = updates::start(updater, start.mirror.as_ref(), window, cx);
                cx.new(|cx| account::Shell::new(start, updates, window, cx))
            });
    });
}

/// Logs go to stderr, except in the installed app opened from Finder,
/// Spotlight or `open` (stderr isn't a terminal there and goes nowhere):
/// that one writes `~/Library/Logs/Markify/markify.log`, keeping the previous
/// launch's as `markify.previous.log`. Soloist's events are logged there too
/// until its protocol has been checked against a real session.
/// (The steps are `kiln_core::log`'s. Only log records reach the file, and
/// it starts empty.)
fn init_logging() {
    use kiln_core::log::{is_installed_app, Capture, Setup};
    let installed = std::env::current_exe().is_ok_and(|exe| is_installed_app(&exe));
    let filter = if installed { "info,librespot=warn,markify_core::soloist=debug" } else { "info,librespot=warn" };
    let setup = Setup::new(filter).file(log_path()).is_app(is_installed_app).capture(Capture::Records).append(false);
    kiln_core::log::init(&setup);
}

/// `~/Library/Logs/Markify/markify.log`; none when HOME is unset
fn log_path() -> Option<std::path::PathBuf> {
    let home = kiln_core::dirs::home()?;
    Some(markify_core::session::DIRS.log_dir_in(&home).join("markify.log"))
}
