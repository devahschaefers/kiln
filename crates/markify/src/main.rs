//! Markify: a native Spotify client in Flint's design language.
//!
//! Environment (see dev.rs and PLAN.md):
//! - `MARKIFY_FIXTURE=1`: the generated library, no network, no account, no sound
//! - `MARKIFY_OPEN=<screen>`: open a screen at start (debug aid)
//! - `MARKIFY_SHOT=<file.png>`: save the window's frame and quit (`screenshots` feature)
//! - `MARKIFY_AUDIO=1`: real sound; without it every run uses the null sink

// Fields and hooks only the `screenshots` feature or later milestones use
#![cfg_attr(not(feature = "screenshots"), allow(dead_code))]

mod app;
mod art;
mod dev;
mod interact;
mod keys;
mod mirror;
mod selection;
mod session;
mod views;
mod wash;

use app::MarkifyApp;
use gpui_kit::*;

fn main() {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,librespot=warn"),
    )
    .init();

    let start = session::start();

    gpui_kit::application()
        .with_assets(hearth::assets::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            app::bind_keys(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let (w, h) = dev::window_size();
            let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.), px(600.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Markify".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(20.), px(18.))),
                }),
                window_background: WindowBackgroundAppearance::Opaque,
                // A screenshot run floats, so a tiling window manager leaves its size alone
                kind: if dev::shot_requested() {
                    WindowKind::PopUp
                } else {
                    WindowKind::Normal
                },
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
