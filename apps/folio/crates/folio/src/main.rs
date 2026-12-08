//! Folio: a PDF viewer that opens and scrolls instantly. See docs/SPEC.md.
//!
//! The binary is also its own render worker (`--folio-worker …`, started by the engine).
//!
//! Environment (see dev.rs for the dev steps):
//! - `FOLIO_OPEN=<steps>`: dev steps after start (open, wait, page, zoom, fling, quit, …)
//! - `FOLIO_T0=<unix ns>`: when the launch began (benchmarks set it just before exec)
//! - `FOLIO_BENCH_OUT=<file>`: append one JSON line per measurement
//! - `FOLIO_HUD=1`: start with the perf HUD showing (F12 toggles it)
//! - `FOLIO_WORKERS`, `FOLIO_PREVIEW_MB`, `FOLIO_SHARP_MB`, `FOLIO_TILE_MB`,
//!   `FOLIO_PREVIEW_WINDOW`: the engine and the caches' budgets
//! - `FOLIO_PDFIUM=<libpdfium>`, `FOLIO_INSTANCE_DIR=<dir>`, `FOLIO_SIZE=<w>x<h>`
//! - `FOLIO_STORE=<file>`: the store (recents, places, bookmarks) instead of the data folder's
//! - `FOLIO_APPEARANCE=light|dark`: the chrome's appearance instead of the system's

mod app;
mod ask;
mod dev;
mod engine;
mod find;
mod message;
mod handoff;
mod hud;
mod panels;
mod settings;
mod signin;
mod text;
mod theme;
mod view;
mod place;
mod viewer;

use app::{FolioApp, OpenRequest};
use folio_engine::worker::{self, WorkerArgs};
use gpui_kit::*;
use kiln_ui::shell::{self, WindowSpec};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
/// When the window existed, ms after the launch began (for the open benchmark)
pub static WINDOW_MS: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

/// `FOLIO_TRACE=1`: log a launch milestone, ms since the launch began
pub fn trace(what: std::fmt::Arguments) {
    if *TRACE.get_or_init(|| kiln_core::env::flag("FOLIO_TRACE")) {
        let ms = T0.get().map_or(0., |t| t.elapsed().as_secs_f64() * 1000.);
        log::info!("trace {ms:7.1} ms  {what}");
    }
}

pub const DIRS: kiln_core::dirs::AppDirs = kiln_core::dirs::AppDirs::new("folio").logs_name("Folio");

fn main() {
    // As the OS gave them: a file's name needn't be UTF-8
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // A render worker: nothing of the app loads
    if let Some(w) = WorkerArgs::parse(&args) {
        std::process::exit(worker::run(w));
    }
    let t0 = launch_t0();
    let _ = T0.set(t0);
    init_logging();
    trace(format_args!("main"));

    let file = file_arg(&args);
    let t0_ns = kiln_core::env::parse::<u128>("FOLIO_T0");

    // One Folio: a second launch hands its file over and leaves before loading anything heavy
    let dir = handoff::dir();
    let mut first_copy = false;
    let listener = match handoff::claim(&dir) {
        handoff::Claim::Running(sock) => {
            let req = handoff::Request { path: file.clone().map(|f| std::fs::canonicalize(&f).unwrap_or(f)), t0_ns };
            match handoff::hand_off(&sock, &req) {
                Ok(()) => return,
                Err(e) => {
                    log::warn!("couldn't reach the running Folio ({e}); opening here");
                    None
                }
            }
        }
        handoff::Claim::First { lock, listener } => {
            // Held for the life of the process
            std::mem::forget(lock);
            first_copy = true;
            Some(listener)
        }
        handoff::Claim::Alone => None,
    };

    // The workers start loading pdfium while GPUI starts
    let (ev_tx, ev_rx) = futures::channel::mpsc::unbounded();
    let sink: folio_engine::Sink = Arc::new(move |e| {
        let _ = ev_tx.unbounded_send(e);
    });
    let mut engine = engine::Engine::start(sink);
    trace(format_args!("workers spawned"));
    let (ho_tx, ho_rx) = futures::channel::mpsc::unbounded::<OpenRequest>();
    // macOS hands files from Finder, the Dock and `open` to the running app as URLs (never as
    // arguments): they take the same path as a second launch's
    let finder_tx = ho_tx.clone();
    if let Some(listener) = listener {
        handoff::listen(listener, move |req| {
            let t0 = req.t0_ns.and_then(instant_of).unwrap_or_else(Instant::now);
            if let Some(path) = req.path {
                let _ = ho_tx.unbounded_send(OpenRequest { path, t0 });
            } else {
                let _ = ho_tx.unbounded_send(OpenRequest { path: PathBuf::new(), t0 });
            }
        });
    }
    // The workers start parsing the file now, while GPUI and the window come up
    let first = file.or_else(dev::first_file).map(|path| {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let doc = engine.open(&path);
        // And worker 0 renders the first page at the size the window will want, so it can be
        // sharp in the window's first frame
        let (w, _) = window_size();
        let scale = guess_scale();
        let cfg = folio_core::scheduler::Config::default();
        let pad = folio_core::layout::Layout::new(0, (1., 1.)).pad_x;
        let guess = engine.render_fit(0, f64::from(w), pad, scale, cfg.sharp_max_px).map(|id| viewer::FirstGuess {
            id,
            worker: 0,
            view_w: f64::from(w),
            scale,
        });
        (OpenRequest { path, t0 }, doc, guess)
    });

    // The store opens (and finds the first file in it, or the recents) on its own thread while
    // GPUI makes the window
    let (reply_tx, reply_rx) = futures::channel::mpsc::unbounded();
    let store = folio_core::store_thread::StoreThread::start(app::store_path(), move |r| {
        let _ = reply_tx.unbounded_send(r);
    });
    match first.as_ref() {
        Some((r, _, _)) => {
            let title = r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            store.send(folio_core::store_thread::Cmd::Open { id: 0, path: r.path.clone(), title });
        }
        None => store.send(folio_core::store_thread::Cmd::Recents { limit: 8 }),
    }
    let store = (store, reply_rx);

    let application = gpui_kit::application().with_assets(theme::ASSETS);
    application.on_open_urls(move |urls| {
        for path in urls.iter().filter_map(|u| file_of_url(u)) {
            let _ = finder_tx.unbounded_send(OpenRequest { path, t0: Instant::now() });
        }
    });
    application.run(move |cx: &mut App| {
        trace(format_args!("gpui running"));
        gpui_kit::init(cx);
        trace(format_args!("gpui-kit initialised"));
        theme::register_fonts(cx);
        trace(format_args!("fonts"));
        theme::install(cx);
        theme::set_reduce_motion(std::env::var_os("FOLIO_REDUCE_MOTION").is_some_and(|v| v == "1"));
        trace(format_args!("theme installed"));
        if first_copy {
            let dir = dir.clone();
            cx.on_app_quit(move |_| {
                handoff::release(&dir);
                async {}
            })
            .detach();
        }
        app::bind_keys(cx);
        shell::bind_app_menu_actions(cx);
        cx.set_menus(app::menus(&[]));
        shell::quit_when_last_window_closes(cx);

        trace(format_args!("keys and menus"));
        let (w, h) = window_size();
        let mut parts = Some((engine, ev_rx, ho_rx, first, store));
        let min = size(px(520.), px(380.));
        let spec = WindowSpec::new("Folio", size(px(w), px(h)), min)
            .transparent_titlebar(Some(point(px(16.), px(16.))))
            .kind(if dev::requested() { WindowKind::PopUp } else { WindowKind::Normal });
        let mut options = spec.options(cx);
        // Where the reader left it last time
        if let Some(b) = place::remembered(min, cx) {
            options.window_bounds = Some(b);
        }
        gpui_kit::open_window(options, cx, |window, cx| {
            trace(format_args!("window open"));
            let _ = WINDOW_MS.set(t0.elapsed().as_secs_f64() * 1000.);
            let (engine, ev_rx, ho_rx, first, store) = parts.take().expect("one window");
            cx.new(|cx| FolioApp::new(engine, ev_rx, ho_rx, first, store, window, cx))
        })
        .expect("open window");
        cx.activate(true);
    });
}

/// The file a `file://` URL names (as macOS sends them), or None for any other URL
fn file_of_url(u: &str) -> Option<PathBuf> {
    let url = url::Url::parse(u).ok()?;
    (url.scheme() == "file").then(|| url.to_file_path().ok()).flatten()
}

/// The file to open: the first argument that isn't a `--flag`
fn file_arg(args: &[std::ffi::OsString]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    args.iter().skip(1).find(|a| !a.as_bytes().starts_with(b"--")).map(PathBuf::from)
}

/// The window's scale factor, before there is a window: what GPUI will use on X11 when it's
/// told (as under Xvfb), else 1 (2 on macOS, where nearly every screen is Retina). A wrong guess
/// costs one wasted render.
fn guess_scale() -> f64 {
    if cfg!(target_os = "macos") {
        return 2.;
    }
    kiln_core::env::parse::<f64>("GPUI_X11_SCALE_FACTOR").filter(|s| *s > 0.).unwrap_or(1.)
}

/// When the launch began: FOLIO_T0 (set by a benchmark just before exec) or now
fn launch_t0() -> Instant {
    kiln_core::env::parse::<u128>("FOLIO_T0").and_then(instant_of).unwrap_or_else(Instant::now)
}

/// The Instant for a wall-clock time in Unix nanoseconds (an earlier one, by how long ago it was)
fn instant_of(ns: u128) -> Option<Instant> {
    let now_ns = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_nanos();
    let ago = now_ns.checked_sub(ns)?;
    if ago > 60_000_000_000 {
        return None;
    }
    Instant::now().checked_sub(Duration::from_nanos(ago as u64))
}

fn window_size() -> (f32, f32) {
    let parsed = kiln_core::env::value("FOLIO_SIZE").and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
    });
    parsed.unwrap_or((960., 1040.))
}

fn init_logging() {
    use kiln_core::log::{Capture, Setup};
    let log = kiln_core::dirs::home().map(|h| DIRS.log_dir_in(&h).join("folio.log"));
    let setup = Setup::new("info").file(log).is_app(kiln_core::dirs::is_installed_app).capture(Capture::Records).append(false);
    kiln_core::log::init(&setup);
}

#[cfg(test)]
mod tests {
    use super::file_arg;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    #[test]
    fn a_file_name_that_is_not_utf8_is_taken_as_it_is() {
        let name = OsStr::from_bytes(b"/tmp/caf\xe9 \xfc.pdf");
        let args = vec![OsString::from("folio"), OsString::from("--x"), name.to_owned()];
        assert_eq!(file_arg(&args), Some(PathBuf::from(name)));
        assert_eq!(file_arg(&[OsString::from("folio")]), None);
    }
}
