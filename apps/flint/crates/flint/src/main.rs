//! Flint: opens the SQLite mail store, starts sync, and draws the app with
//! GPUI. Only one copy may run at a time (see single.rs).

mod app;
mod applog;
mod assets;
mod attachments;
mod dev;
mod http;
mod images;
mod markdown;
mod menus;
mod prefetch;
mod single;
mod theme;
mod util;
mod views;
mod zoom;

use app::FlintApp;
use flint_core::{Engine, Store};
use gpui_kit::*;
use kiln_core::build_info::{build_number, BuildInfo};
use kiln_ui::shell::{self, WindowSpec};

/// What `flint --build-info` answers: read by whoever publishes this build
fn build_info() -> BuildInfo {
    BuildInfo {
        app: "flint",
        build: build_number(option_env!("KILN_BUILD_NUMBER")),
        version: env!("CARGO_PKG_VERSION"),
        data_version: flint_core::db::data_version(),
        oldest_data_version: flint_core::db::oldest_data_version(),
    }
}

fn main() {
    if build_info().print_if_asked() {
        return;
    }
    kiln_core::log::init(&applog::setup());

    let path = Store::default_path();
    let _instance = match single::acquire(&path) {
        Ok(lock) => lock,
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    };
    let store = match Store::open(&path) {
        Ok(store) => store,
        Err(err) => {
            eprintln!("Flint could not open its mail store at {}: {err:#}", path.display());
            std::process::exit(1);
        }
    };
    let (tx, rx) = futures::channel::mpsc::unbounded::<()>();
    let engine = Engine::start(store, move || {
        let _ = tx.unbounded_send(());
    });
    images::init();
    prefetch::start(engine.clone());

    gpui_kit::application()
        .with_assets(assets::ASSETS)
        .with_http_client(std::sync::Arc::new(http::ImageFetcher::new()))
        .run(move |cx: &mut App| {
        gpui_kit::init(cx);
        // Projected onto gpui-kit's theme too: its inputs' caret, placeholder
        // and selection, and its textareas' scrollbars (docs/projection.md)
        let mut theme = theme::kiln_theme();
        // Dev runs (FLINT_OPEN, FLINT_SHOT): carets hold still, so a capture
        // never lands in the blink's hidden half
        if cfg!(debug_assertions) && (std::env::var_os("FLINT_OPEN").is_some() || std::env::var_os("FLINT_SHOT").is_some()) {
            theme.motion.caret_blink = false;
        }
        kiln_ui::install_with(theme, kiln_ui::theme::InstallOptions { project_gpui_kit: kiln_ui::theme::ProjectGpuiKit::Yes }, cx);
        app::bind_keys(cx);
        menus::install(cx);
        shell::quit_when_last_window_closes(cx);

        let mut changes = Some(rx);
        WindowSpec::new("Flint", size(px(1440.), px(900.)), size(px(800.), px(600.)))
            // The lights sit in the window's top-left margin, above the strip
            .transparent_titlebar(Some(point(px(20.), px(18.))))
            .open(cx, |window, cx| {
                let rx = changes.take().expect("one window");
                let engine = engine.clone();
                cx.new(|cx| FlintApp::new(engine, rx, window, cx))
            });
    });
}
