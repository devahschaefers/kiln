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

mod app;
mod art;
mod dev;
mod elsewhere;
mod frame_stats;
mod interact;
mod keys;
mod links;
mod mirror;
mod prefetch;
mod recents;
mod selection;
mod session;
mod views;
mod wash;

use app::MarkifyApp;
use gpui_kit::*;

fn main() {
    init_logging();

    let start = session::start();

    gpui_kit::application().with_assets(hearth::assets::Assets).run(move |cx: &mut App| {
        gpui_kit::init(cx);
        // Dev runs: carets a capture can always see
        if dev::shot_requested() || dev::open_request().is_some() {
            hearth::caret::show_in_inactive_windows(true);
        }
        if dev::still_caret() {
            gpui_kit::base::Theme::global_mut(cx).cursor_blink = gpui_kit::base::input::CursorBlink::steady();
        }
        app::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        dev::apply_zoom();
        let (w, h) = dev::window_size();
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(hearth::zoom::MIN_WINDOW.0), px(hearth::zoom::MIN_WINDOW.1))),
            titlebar: Some(TitlebarOptions {
                title: Some("Markify".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(20.), px(18.))),
            }),
            window_background: WindowBackgroundAppearance::Opaque,
            // A screenshot run floats, so a tiling window manager leaves its size alone
            kind: if dev::shot_requested() { WindowKind::PopUp } else { WindowKind::Normal },
            ..Default::default()
        };
        let mut start = Some(start);
        gpui_kit::open_window(options, cx, |window, cx| {
            let start = start.take().expect("one window");
            cx.new(|cx| MarkifyApp::new(start, window, cx))
        })
        .expect("open window");
        cx.activate(true);
    });
}

/// Logs go to stderr, except in the installed app opened from Finder,
/// Spotlight or `open` (stderr isn't a terminal there and goes nowhere):
/// that one writes `~/Library/Logs/Markify/markify.log`, keeping the previous
/// launch's as `markify.previous.log`. Soloist's events are logged there too
/// until its protocol has been checked against a real session.
fn init_logging() {
    use std::io::IsTerminal;
    let installed = std::env::current_exe().is_ok_and(|exe| markify_core::live_player::is_installed_app(&exe));
    let filter = if installed { "info,librespot=warn,markify_core::soloist=debug" } else { "info,librespot=warn" };
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(filter));
    if installed && !std::io::stderr().is_terminal() {
        if let Some(file) = log_file() {
            builder.target(env_logger::Target::Pipe(Box::new(file)));
        }
    }
    builder.init();
}

fn log_file() -> Option<std::fs::File> {
    let dir = std::path::PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/Markify");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("markify.log");
    let _ = std::fs::rename(&path, dir.join("markify.previous.log"));
    std::fs::File::create(path).ok()
}
