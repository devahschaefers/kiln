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
mod quitting;
mod single;
mod theme;
mod updates;
mod util;
mod views;
mod zoom;

use app::FlintApp;
use flint_core::{Engine, Store};
use gpui_kit::*;
use kiln_app_updates::{Launch, Updater};
use kiln_core::build_info::{build_number, BuildInfo};
use kiln_ui::shell::{self, WindowSpec};

/// What `flint --build-info` answers: read by whoever publishes this build
pub fn build_info() -> BuildInfo {
    BuildInfo {
        app: "flint",
        build: build_number(option_env!("KILN_BUILD_NUMBER")),
        version: env!("CARGO_PKG_VERSION"),
        data_version: flint_core::db::data_version(),
        oldest_data_version: flint_core::db::oldest_data_version(),
        data_paths: updates::DATA_PATHS,
    }
}

fn main() {
    if build_info().print_if_asked() {
        return;
    }
    let path = Store::default_path();
    let updater = match kiln_app_updates::launch(&build_info(), updates::data_paths(&path)) {
        Launch::Start(updater) => updater,
        Launch::Exit => return,
    };
    kiln_core::log::init(&applog::setup());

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
    let engine = Engine::build(store, move || {
        let _ = tx.unbounded_send(());
    });
    images::init();
    // A build just installed may yet give way to the one before it, which
    // would send again what this one had sent: it starts once it is up
    if !updater.as_ref().is_some_and(Updater::is_on_trial) {
        start_background_work(&engine);
    }

    // Before the app runs: macOS reads its delegate's answers as it starts
    kiln_ui::quit::install();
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

        let mut for_the_window = Some((rx, updater));
        WindowSpec::new("Flint", size(px(1440.), px(900.)), size(px(800.), px(600.)))
            // The lights sit in the window's top-left margin, above the strip
            .transparent_titlebar(Some(point(px(20.), px(18.))))
            .open(cx, |window, cx| {
                let (rx, updater) = for_the_window.take().expect("one window");
                let engine = engine.clone();
                cx.new(|cx| FlintApp::new(engine, rx, updater, window, cx))
            });
    });
}

/// Sync, the outbox, and fetching images ahead
pub fn start_background_work(engine: &Engine) {
    engine.start_background_work();
    prefetch::start(engine.clone());
}
