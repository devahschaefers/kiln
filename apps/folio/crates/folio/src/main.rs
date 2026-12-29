//! Folio: a PDF viewer that opens and scrolls instantly. See docs/SPEC.md.
//!
//! The binary is also its own render worker (`--folio-worker …`, started by the engine), and says
//! what build it is (`--build-info`).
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
mod chats;
mod clip;
mod dev;
mod engine;
mod find;
mod message;
mod handoff;
mod hud;
mod marking;
mod markup;
mod panels;
mod settings;
mod signin;
mod tables;
mod tabs;
mod text;
mod texmath;
mod theme;
mod view;
mod place;
mod quit;
mod saver;
mod saving;
mod sign;
mod unlock;
mod update;
mod viewer;

use app::{FirstFiles, FolioApp, OpenRequest};
use folio_core::store_thread::{Cmd, Reply, StoreThread, Unreadable};
use folio_engine::worker::{self, WorkerArgs};
use gpui_kit::*;
use kiln_app_updates::{Launch, Updater};
use kiln_core::build_info::{build_number, BuildInfo};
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

/// What `folio --build-info` answers: read by whoever publishes this build
pub fn build_info() -> BuildInfo {
    BuildInfo {
        app: "folio",
        build: build_number(option_env!("KILN_BUILD_NUMBER")),
        version: env!("CARGO_PKG_VERSION"),
        data_version: folio_core::store::data_version(),
        oldest_data_version: folio_core::store::oldest_data_version(),
        data_paths: update::DATA_PATHS,
    }
}

fn main() {
    if build_info().print_if_asked() {
        return;
    }
    // As the OS gave them: a file's name needn't be UTF-8
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // A render worker: nothing of the app loads
    if let Some(w) = WorkerArgs::parse(&args) {
        std::process::exit(worker::run(w));
    }
    let t0 = launch_t0();
    let _ = T0.set(t0);
    let files = file_args(&args);
    let t0_ns = kiln_core::env::parse::<u128>("FOLIO_T0");

    // Before the lock, the log and the data: this may be the updater's helper, or a launch while
    // the helper moves Folio to another build, which is to end at once
    let updater = match kiln_app_updates::launch(&build_info(), update::data_paths()) {
        Launch::Start(updater) => updater,
        Launch::Exit => {
            // (The helper's own arguments, a flag first, are no files)
            if !files.is_empty() && !args[1].as_encoded_bytes().starts_with(b"--") {
                handoff::hand_off_during_update(&handoff::Request { paths: real_paths(&files), t0_ns: None });
            }
            return;
        }
    };
    init_logging();
    trace(format_args!("main"));

    // One Folio: a second launch hands its file over and leaves before loading anything heavy
    let dir = handoff::dir();
    let mut first_copy = false;
    let listener = match handoff::claim(&dir) {
        handoff::Claim::Running(sock) => {
            let req = handoff::Request { paths: real_paths(&files), t0_ns };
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
    // Files the system asks to open (macOS: Finder's Open With, a double-click when Folio is the
    // default, a drop on the Dock icon) go the same way as a second launch's
    let os_open = ho_tx.clone();
    if let Some(listener) = listener {
        // A build just installed may yet have to give way to the old one, and the files with it
        let trial = updater.clone().filter(Updater::is_on_trial);
        let trial_is_over = move || {
            while trial.as_ref().is_some_and(Updater::is_on_trial) {
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        handoff::listen(listener, trial_is_over, move |req| {
            let t0 = req.t0_ns.and_then(instant_of).unwrap_or_else(Instant::now);
            let _ = ho_tx.unbounded_send(OpenRequest { paths: req.paths, t0 });
        });
    }
    // The workers start parsing the file now, while GPUI and the window come up (of several, the
    // first; the others are tabs behind it)
    let mut files = real_paths(&files);
    if files.is_empty() {
        files.extend(dev::first_file().map(|f| std::fs::canonicalize(&f).unwrap_or(f)));
    }
    // What was open when Folio quit for an update is opened again, behind a file asked for now
    let mut front = 0;
    if let Some((reopened, was_front)) = updater.as_ref().and_then(|_| update::documents_to_reopen()) {
        if files.is_empty() {
            front = was_front;
        }
        files.extend(reopened);
    }
    let first = files.get(front).cloned().map(|path| {
        let doc = engine.open(&path, None);
        // And worker 0 renders the first page at the size the window will want, so it can be
        // sharp in the window's first frame
        let (w, _) = window_size();
        let scale = guess_scale();
        let cfg = folio_core::scheduler::Config::default();
        let pad = folio_core::layout::Layout::new(0, (1., 1.)).pad_x;
        let guess = engine.render_fit(0, doc, f64::from(w), pad, scale, cfg.sharp_max_px).map(|id| viewer::FirstGuess {
            id,
            worker: 0,
            view_w: f64::from(w),
            scale,
        });
        FirstFiles { paths: files, front, t0, doc, guess }
    });

    // The store opens (and finds the first file in it, or the recents) on its own thread while
    // GPUI makes the window
    let (reply_tx, reply_rx) = futures::channel::mpsc::unbounded();
    // A build just installed that can't read it ends, and the updater puts the old one back: set
    // aside, the store would be lost to that one
    let on_trial = updater.as_ref().is_some_and(Updater::is_on_trial);
    let unreadable = if on_trial { Unreadable::Leave } else { Unreadable::SetAside };
    let store = StoreThread::start(app::store_path(), unreadable, move |r| {
        if on_trial && matches!(r, Reply::Ready { failed: Some(_), .. }) {
            std::process::exit(1);
        }
        let _ = reply_tx.unbounded_send(r);
    });
    match first.as_ref() {
        Some(first) => {
            let path = &first.paths[first.front];
            let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            store.send(Cmd::Open { id: 0, path: path.clone(), title });
        }
        None => store.send(Cmd::Recents { limit: 8 }),
    }
    let store = (store, reply_rx);

    let application = gpui_kit::application().with_assets(theme::Assets);
    application.on_open_urls(move |urls| {
        let paths: Vec<PathBuf> = urls.iter().filter_map(|u| path_of_file_url(u)).collect();
        if !paths.is_empty() {
            let _ = os_open.unbounded_send(OpenRequest { paths, t0: Instant::now() });
        }
    });
    // Before the app runs: macOS reads its delegate's answers as it starts
    quit::install();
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
        cx.set_menus(app::menus(&[], &[], 0));
        shell::quit_when_last_window_closes(cx);

        trace(format_args!("keys and menus"));
        let min = size(px(ask::WINDOW_MIN.0), px(ask::WINDOW_MIN.1));
        // Never bigger than the screen's free area: a window taller than a laptop's screen (the
        // old 1040 pt default on a MacBook) has its bottom edge and corners off-screen, out of
        // reach for resizing
        let (w, h) = window_size();
        let (w, h) = match cx.primary_display().filter(|_| std::env::var_os("FOLIO_SIZE").is_none()) {
            Some(d) => place::fit(w, h, d.visible_bounds().size, min),
            None => (w, h),
        };
        let mut parts = Some((engine, ev_rx, ho_rx, first, store, updater));
        let spec = WindowSpec::new("Folio", size(px(w), px(h)), min)
            .transparent_titlebar(Some(point(px(16.), px(16.))))
            .kind(if dev::requested() { WindowKind::PopUp } else { WindowKind::Normal });
        let mut options = spec.options(cx);
        // Matches the launcher entry (dist/dev.kiln.Folio.desktop): its icon and name in docks
        options.app_id = Some(APP_ID.into());
        // Where the reader left it last time
        if let Some(b) = place::remembered(min, cx) {
            options.window_bounds = Some(b);
        }
        gpui_kit::open_window(options, cx, |window, cx| {
            trace(format_args!("window open"));
            let _ = WINDOW_MS.set(t0.elapsed().as_secs_f64() * 1000.);
            let (engine, ev_rx, ho_rx, first, store, updater) = parts.take().expect("one window");
            cx.new(|cx| {
                let mut app = FolioApp::new(engine, ev_rx, ho_rx, first, store, window, cx);
                app.follow_updates(updater, window, cx);
                app
            })
        })
        .expect("open window");
        cx.activate(true);
    });
}

/// Folio's application id, as macOS's bundle and Linux's launcher entry know it
const APP_ID: &str = "dev.kiln.Folio";

/// The file a `file://` URL names (percent-escapes undone), or None for any other URL
fn path_of_file_url(url: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = url.strip_prefix("file://")?;
    // file:///path, or file://localhost/path
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// Each file by its real path (as given, if there is none)
fn real_paths(files: &[PathBuf]) -> Vec<PathBuf> {
    files.iter().map(|f| std::fs::canonicalize(f).unwrap_or_else(|_| f.clone())).collect()
}

/// The files to open: the arguments that aren't `--flags`
fn file_args(args: &[std::ffi::OsString]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    args.iter().skip(1).filter(|a| !a.as_bytes().starts_with(b"--")).map(PathBuf::from).collect()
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
    use super::{file_args, path_of_file_url};
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    #[test]
    fn a_file_name_that_is_not_utf8_is_taken_as_it_is() {
        let name = OsStr::from_bytes(b"/tmp/caf\xe9 \xfc.pdf");
        let args = vec![OsString::from("folio"), OsString::from("--x"), name.to_owned()];
        assert_eq!(file_args(&args), [PathBuf::from(name)]);
        assert!(file_args(&[OsString::from("folio")]).is_empty());
        let two = ["folio", "a.pdf", "--flag", "b.pdf"].map(OsString::from);
        assert_eq!(file_args(&two), [PathBuf::from("a.pdf"), PathBuf::from("b.pdf")]);
    }

    #[test]
    fn file_urls_become_paths() {
        assert_eq!(path_of_file_url("file:///Users/r/Papers/A%20Study%20%E2%80%94%202024.pdf"), Some(PathBuf::from("/Users/r/Papers/A Study — 2024.pdf")));
        assert_eq!(path_of_file_url("file://localhost/tmp/x.pdf"), Some(PathBuf::from("/tmp/x.pdf")));
        assert_eq!(path_of_file_url("file:///tmp/100%.pdf"), Some(PathBuf::from("/tmp/100%.pdf")));
        assert_eq!(path_of_file_url("file:///tmp/caf%E9.pdf"), Some(PathBuf::from(OsStr::from_bytes(b"/tmp/caf\xe9.pdf"))));
        assert_eq!(path_of_file_url("https://example.com/x.pdf"), None);
        assert_eq!(path_of_file_url("file://server/share/x.pdf"), None);
    }
}
