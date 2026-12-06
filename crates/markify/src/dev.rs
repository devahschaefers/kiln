//! Debug hooks for looking at the UI (the same idea as Flint's FLINT_OPEN /
//! FLINT_SHOT):
//!
//! - `MARKIFY_OPEN=<steps>` opens a screen once the library has loaded.
//!   Steps are comma-separated and run in order:
//!   `home`, `search:<query>`, `libsearch[:<query>]` (Library Search),
//!   `library[:playlists|albums|artists]`,
//!   `album:<n>`, `playlist:<n>`, `artist:<n>` (nth in the library),
//!   `artistliked:<n>` (that artist's liked songs, as their card opens them),
//!   `liked`, `mix:<n>`, `setup` (Set up playback), `dragpreview` (the selection's drag ghost, drawn in place), `playlistdrag:<i>` / `playlistdrop:<i>` / `playlistdropfront:<i>` / `playlistdropsecond:<i>` (a sidebar playlist's drag ghost; dropped on the queue panel, its first row or its second), `likeddrop` (Liked Songs dropped on the queue), `liblist`, `libsort:<az|creator|year>`,
//!   `libfilter:<text>`, `play` (play the page's songs from the first),
//!   `play:<n>` (from row n), `pause`, `select:<n>`, `queue` (open the queue
//!   panel), `next:<n>` / `last:<n>` (queue the page's first n songs to the
//!   front / back), `lyrics`, `lyrics-scroll:<end|top|points>`, `nowplaying[:<album>]` / `nowplaying-ambient` / `nowplaying-menu`
//!   (the full-window Now Playing view, playing if nothing does), `palette[:<query>]`, `menu:<n>` (a row's
//!   context menu), `qmenu:<n>`, `nowmenu` (the bar's song), `devices` (the bar's device picker), `sidemenu:<i>` (a sidebar playlist), `sortmenu` (on Library), `reveal` (the bar's title clicked), `qselect:<n>`, `select:<a>-<b>`, `toast[:<text>]`, `shuffle`, `seek:<ms>`, `zoom:<factor>`, `keys:<keystrokes>` (space-separated, through
//!   the real key dispatcher), `recents:seed` (both search pages' Recent
//!   filled from the library), `pointer:<x>/<y>` (the mouse rests there, in
//!   points, for hover), `wait:<ms>`, `scrollbench[:<pt per frame>]`
//!   (scroll the page down and back, timing each frame: see
//!   `frame_stats.rs`), `quit`.
//! - `MARKIFY_SHOT=<file.png>` saves the window's frame once the screen is up
//!   and its art has loaded, then quits (`--features screenshots`).
//! - `MARKIFY_SHOT_NOW=1` shoots without waiting for the library or a
//!   page to load (for the loading states; pair with
//!   `MARKIFY_FIXTURE_DELAY` / `MARKIFY_FIXTURE_PAGE_DELAY`).
//! - `mouse:<x>x<y>` / `click:<x>x<y>` (steps) move the pointer to, or
//!   click at, that point of the window in points (a link's hover, a click
//!   on it), through the real mouse dispatch.
//! - `MARKIFY_SIZE=<w>x<h>` sizes the window (default 1440×900).
//! - `MARKIFY_REMOTE_FIXTURE=playing|paused|none|here` (fixture runs): the
//!   Spotify Connect player over a pretend Spotify: a song on another
//!   device ("Playing on Pixel 9"), Markify's own with a queued song and
//!   autoplay (`here`), or nothing anywhere (see `elsewhere.rs`).
//! - `MARKIFY_HOUR=<0..23>` fixes Home's greeting (for stable screenshots).
//! - Whenever `MARKIFY_SHOT` or `MARKIFY_OPEN` is set, a focused field's
//!   caret shows even in a window that isn't active (as on a bare X server)
//!   and holds still instead of blinking, so a frame always has it.
//!   `MARKIFY_BLINK=1` keeps the blink.
//! - `MARKIFY_ZOOM=<factor>` starts at that interface zoom (snapped to a ⌘ +/−
//!   step, 0.5–3); the step `zoom:<factor>` sets it mid-run.

use crate::app::*;
use crate::interact::*;
use gpui_kit::*;
use markify_core::player::Command;
use markify_core::*;
use std::time::Duration;

pub fn open_request() -> Option<String> {
    std::env::var("MARKIFY_OPEN").ok().filter(|s| !s.trim().is_empty())
}

pub fn shot_requested() -> bool {
    cfg!(feature = "screenshots") && std::env::var_os("MARKIFY_SHOT").is_some()
}

/// A dev run (a screenshot or MARKIFY_OPEN) draws carets steady, so the
/// frame a capture grabs never lands in the blink's hidden half
pub fn still_caret() -> bool {
    (shot_requested() || open_request().is_some()) && std::env::var("MARKIFY_BLINK").map_or(true, |v| v != "1")
}

/// Apply `MARKIFY_ZOOM`, if set
pub fn apply_zoom() {
    if let Some(z) = std::env::var("MARKIFY_ZOOM").ok().and_then(|z| z.trim().parse::<f32>().ok()) {
        hearth::zoom::set_zoom(z);
    }
}

pub fn window_size() -> (f32, f32) {
    std::env::var("MARKIFY_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        })
        .unwrap_or((1440., 900.))
}

impl MarkifyApp {
    /// Run the MARKIFY_OPEN steps once there's a library to open things in
    pub fn dev_open_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.library.loaded || self.dev_running {
            return;
        }
        let Some(steps) = self.dev_open.clone() else { return };
        self.dev_running = true;
        let steps: Vec<String> = steps.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        cx.spawn_in(window, async move |this, cx| {
            for step in steps {
                let wait = if let Some(ms) = step.strip_prefix("wait:") {
                    ms.parse().unwrap_or(500)
                } else if let Some(arg) = step.strip_prefix("scrollbench") {
                    crate::frame_stats::scroll_bench(&this, arg.trim_start_matches(':'), cx).await;
                    0
                } else if step == "quit" {
                    cx.update(|_, cx| cx.quit()).ok();
                    return;
                } else {
                    let step = step.clone();
                    this.update_in(cx, |this, window, cx| this.dev_step(&step, window, cx)).ok();
                    150
                };
                cx.background_executor().timer(Duration::from_millis(wait)).await;
                // Let a page that's loading land before the next step
                for _ in 0..100 {
                    let loading = this.update(cx, |this, _| matches!(this.page, Page::Loading)).unwrap_or(false);
                    if !loading {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
            }
            this.update(cx, |this, cx| {
                this.dev_open = None;
                this.dev_running = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn dev_step(&mut self, step: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, arg) = step.split_once(':').unwrap_or((step, ""));
        let n: usize = arg.parse().unwrap_or(0);
        match name {
            "home" => self.navigate(Route::Home, cx),
            "setup" => self.navigate(Route::Setup, cx),
            "dragpreview" => {
                // What dragging the selection looks like (drags can't be shot)
                let tracks = self.selected_tracks();
                let mut seen: Vec<Art> = Vec::new();
                let covers = tracks
                    .iter()
                    .filter(|t| {
                        let fresh = !seen.contains(&t.album.art);
                        seen.push(t.album.art.clone());
                        fresh
                    })
                    .take(3)
                    .map(|t| (self.art.peek(&t.album.art, hearth::theme::ROW_ART), self.art.color(&t.album.art)))
                    .collect();
                let label = match tracks.as_slice() {
                    [one] => format!("{} · {}", one.name, one.artist_names()),
                    [first, rest @ ..] => format!("{} and {} more", first.name, rest.len()),
                    [] => String::new(),
                };
                let count = tracks.len();
                self.dev_drag = Some(cx.new(|_| crate::views::overlays::DragPreview { label: label.into(), covers, count }));
            }
            // A sidebar playlist's drag ghost (drawn in place), and dropping
            // it on the queue panel or onto the queue's first row
            "playlistdrag" => {
                if let Some(p) = self.library.playlists.get(n).cloned() {
                    let d = crate::interact::DraggedCollection::new(self, Route::Playlist(p.uri.clone()), p.name.clone(), &p.art);
                    self.dev_drag = Some(cx.new(|_| d.preview()));
                }
            }
            "playlistdrop" | "playlistdropfront" | "playlistdropsecond" => {
                if let Some(p) = self.library.playlists.get(n).cloned() {
                    let at = match name {
                        "playlistdropfront" => Some(0),
                        "playlistdropsecond" => Some(1),
                        _ => None,
                    };
                    self.drop_collection_on_queue(Route::Playlist(p.uri.clone()), at, cx);
                }
            }
            "likeddrop" => self.drop_collection_on_queue(Route::Playlist(markify_core::model::LIKED_SONGS.into()), None, cx),
            "liblist" => {
                self.lib_view.list = true;
                cx.notify();
            }
            "libsort" => {
                use crate::views::library::LibSort;
                let sort = match arg {
                    "az" => LibSort::Az,
                    "creator" => LibSort::Creator,
                    "year" => LibSort::Year,
                    _ => LibSort::Recent,
                };
                let i = match self.route {
                    Route::Library(LibraryTab::Albums) => 1,
                    Route::Library(LibraryTab::Artists) => 2,
                    _ => 0,
                };
                self.lib_view.sorts[i] = sort;
                cx.notify();
            }
            "libfilter" => {
                self.focus_library_filter(window, cx);
                let filter = self.lib_view.filter.clone();
                let q = arg.to_string();
                filter.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                self.lib_view.query = q;
            }
            "search" => {
                self.focus_search(window, cx);
                let input = self.search.input.clone();
                let q = arg.to_string();
                input.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                self.run_search(q, cx);
            }
            "libsearch" => {
                self.focus_library_search(window, cx);
                let input = self.lib_search.input.clone();
                let q = arg.to_string();
                input.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                self.run_library_search(q, cx);
            }
            "library" => {
                let tab = match arg {
                    "albums" => LibraryTab::Albums,
                    "artists" => LibraryTab::Artists,
                    _ => LibraryTab::Playlists,
                };
                self.navigate(Route::Library(tab), cx);
            }
            "album" => {
                if let Some(a) = self.library.albums.get(n) {
                    self.navigate(Route::Album(a.uri.clone()), cx);
                }
            }
            "playlist" => {
                if let Some(p) = self.library.playlists.get(n) {
                    self.navigate(Route::Playlist(p.uri.clone()), cx);
                }
            }
            "mix" => {
                if let Some(p) = self.library.mixes.get(n) {
                    self.navigate(Route::Playlist(p.uri.clone()), cx);
                }
            }
            "artist" => {
                if let Some(a) = self.library.artists.get(n) {
                    self.navigate(Route::Artist(a.uri.clone()), cx);
                }
            }
            // An artist's liked songs, as their card on the artist page opens them
            "artistliked" => {
                if let Some(a) = self.library.artists.get(n) {
                    self.navigate(Route::ArtistLiked(a.uri.clone()), cx);
                }
            }
            "liked" => self.navigate(Route::Playlist(LIKED_SONGS.into()), cx),
            "play" => self.play_row(n, cx),
            "pause" => self.send(Command::Pause),
            // As if the bar's title were clicked
            "reveal" => self.reveal_playing(cx),
            // Scroll the page down n pt
            "scroll" => self.scroll.set_offset(point(px(0.), px(-(n as f32)))),
            // Hold the seek line at n per mille, as if dragged there
            "scrub" => self.sliding = Some((Slider::Progress, (n as f32 / 1000.).clamp(0., 1.))),
            // Rest the pointer over the seek line at n per mille
            "seekhover" => self.seek_hover = Some((n as f32 / 1000.).clamp(0., 1.)),
            "seek" => self.send(Command::Seek(n as u32)),
            "select" => {
                // select:3 or select:2-5
                match arg.split_once('-') {
                    Some((a, b)) => {
                        self.sel.single(a.parse().unwrap_or(0));
                        self.sel.extend_to(b.parse().unwrap_or(0));
                    }
                    None => self.sel.single(n),
                }
                self.area = Area::Page;
                cx.notify();
            }
            "qselect" => {
                self.queue_sel.single(n);
                self.area = Area::Queue;
                cx.notify();
            }
            "palette" => {
                self.toggle_palette(window, cx);
                if !arg.is_empty() {
                    if let Some(p) = &self.palette {
                        let input = p.input.clone();
                        let q = arg.to_string();
                        input.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                        // set_value doesn't emit a change: tell the palette too
                        self.palette_query(q, cx);
                    }
                }
            }
            "menu" => {
                let pos = point(px(900.), px(420.));
                self.row_menu(n, pos, cx);
            }
            "sortmenu" => {
                if let Route::Library(tab) = self.route.clone() {
                    self.sort_menu(tab, point(px(1100.), px(110.)), cx);
                }
            }
            // The bar's song menu, and a sidebar playlist's (sidemenu:<i>)
            "nowmenu" => self.now_menu(point(px(120.), px(760.)), cx),
            // The bar's device picker, opened from its button
            "devices" => {
                let (w, h) = (f32::from(self.viewport.width) / hearth::zoom::zoom(), f32::from(self.viewport.height) / hearth::zoom::zoom());
                self.devices_menu(point(px(w - 180.), px(h - 50.)), cx)
            }
            "sidemenu" => {
                if let Some(p) = self.library.playlists.get(n) {
                    let route = Route::Playlist(p.uri.clone());
                    self.sidebar_menu(route, point(px(140.), px(240. + 34. * n as f32)), cx);
                }
            }
            "qmenu" => {
                let pos = point(px(1100.), px(300.));
                self.queue_menu(n, pos, cx);
            }
            // toast:n plays row n next for real (the toast and the queue's flash
            // come from the edit); toast:<text> shows just a note
            "toast" => match arg.parse::<usize>() {
                Ok(i) => self.row_place(i, Placement::Next, cx),
                Err(_) => self.show_toast(if arg.is_empty() { "Added to queue".into() } else { arg.to_string() }, false, cx),
            },
            "shuffle" => self.send(Command::Shuffle(true)),
            "queue" => {
                self.queue_open = true;
                cx.notify();
            }
            "next" | "last" => {
                if let Some((_, tracks)) = self.page_tracks() {
                    let tracks: Vec<Track> = tracks.into_iter().take(n.max(1)).collect();
                    self.send(if name == "next" { Command::PlayNext(tracks) } else { Command::AddToQueue(tracks) });
                }
            }
            "nowplaying" | "nowplaying-ambient" | "nowplaying-menu" => self.dev_now_playing(n, name, window, cx),
            // lyrics, or lyrics:<seconds> (decimals allowed) to open them at
            // that point of the playing song
            "lyrics" => {
                self.lyrics_open = true;
                if let Ok(secs) = arg.parse::<f64>() {
                    self.send(Command::Seek((secs.max(0.) * 1000.) as u32));
                }
                cx.notify();
            }
            // lyrics-scroll:end / top / <points down>: the wheel on the open lyrics
            "lyrics-scroll" => {
                let down = match arg {
                    "end" => 1e7,
                    "top" => -1e7,
                    _ => arg.parse().unwrap_or(0.0),
                };
                crate::views::lyrics::dev_scroll(down, cx);
            }
            // The pointer through the real mouse dispatch (hover and links):
            // `mouse:<x>x<y>` moves it there, `click:<x>x<y>` clicks there
            "mouse" | "click" => {
                let at = arg.split_once('x').and_then(|(x, y)| Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?)));
                let Some((x, y)) = at else { return log::warn!("MARKIFY_OPEN {name}: want <x>x<y>, got {arg}") };
                let (position, modifiers) = (point(gpui_kit::px(x), gpui_kit::px(y)), Modifiers::default());
                let mut events = vec![PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers })];
                if name == "click" {
                    let button = MouseButton::Left;
                    events.push(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
                    events.push(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
                }
                // After this update: the events update the app again
                window.defer(cx, move |window, cx| {
                    for e in events {
                        window.dispatch_event(e, cx);
                    }
                });
            }
            "zoom" => {
                hearth::zoom::set_zoom(arg.parse().unwrap_or(1.0));
                cx.notify();
            }
            "keys" => {
                for k in arg.split_whitespace() {
                    let k: &'static str = Box::leak(k.to_string().into_boxed_str());
                    match Keystroke::parse(k) {
                        // After this update: the key's action updates the app again
                        Ok(ks) => window.defer(cx, move |window, cx| {
                            window.dispatch_keystroke(ks, cx);
                        }),
                        Err(e) => log::warn!("MARKIFY_OPEN keys: {k}: {e}"),
                    }
                }
            }
            // recents:seed fills both search pages' Recent with a mix of
            // the library (a screenshot run starts with none)
            "recents" if arg == "seed" => self.seed_recents(cx),
            // pointer:<x>/<y>: the mouse rests there (in points), for hover
            "pointer" => {
                let (x, y) = arg.split_once('/').unwrap_or(("0", "0"));
                let position = point(px(x.parse().unwrap_or(0.)), px(y.parse().unwrap_or(0.)));
                window.defer(cx, move |window, cx| {
                    let ev = MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() };
                    window.dispatch_event(PlatformInput::MouseMove(ev), cx);
                    window.refresh();
                });
            }
            _ => log::warn!("MARKIFY_OPEN: unknown step {step}"),
        }
    }
}

/// In a screenshot run, draw frames on a timer instead of the display's
/// clock, so screenshots work with the display asleep (or on a machine
/// without one). The window still opens; it just doesn't wait for vsync.
#[cfg(feature = "screenshots")]
pub fn pump_frames(window: &mut Window, cx: &mut Context<MarkifyApp>) {
    if !shot_requested() {
        return;
    }
    cx.spawn_in(window, async move |_, cx| loop {
        cx.background_executor().timer(Duration::from_millis(50)).await;
        if cx.update(|window, cx| window.draw(cx).clear(cx)).is_err() {
            break;
        }
    })
    .detach();
}

#[cfg(feature = "screenshots")]
impl MarkifyApp {
    /// MARKIFY_SHOT=<path>: once the MARKIFY_OPEN steps ran and the art on
    /// screen has loaded, save the frame and quit
    pub fn dev_schedule_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(path) = std::env::var("MARKIFY_SHOT") else { return };
        let now = std::env::var("MARKIFY_SHOT_NOW").is_ok_and(|v| v == "1");
        let waiting = if now {
            // Steps run only once the library is in; until then, shoot what's there
            self.library.loaded && self.dev_open.is_some()
        } else {
            !self.library.loaded || self.dev_open.is_some() || matches!(self.page, Page::Loading) || self.search.loading || self.lib_search.loading
        };
        if self.dev_shot_scheduled || waiting {
            return;
        }
        self.dev_shot_scheduled = true;
        let delay = std::env::var("MARKIFY_SHOT_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(400);
        cx.spawn_in(window, async move |this, cx| {
            // Art decodes off the main thread; wait for what's on screen (at most ~10 s)
            for _ in 0..200 {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let busy = this.update(cx, |this, _| this.art.loading()).unwrap_or(0);
                if busy == 0 {
                    break;
                }
            }
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            // Draw here rather than wait for the display: a sleeping display
            // sends no frames, and this needs none
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                match window.render_to_image() {
                    Ok(img) => match img.save(&path) {
                        Ok(()) => log::info!("screenshot saved to {path}"),
                        Err(err) => log::error!("screenshot save failed: {err}"),
                    },
                    Err(err) => log::error!("screenshot failed: {err:#}"),
                }
                cx.quit();
            })
            .ok();
        })
        .detach();
    }
}
