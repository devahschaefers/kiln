//! Debug hooks for looking at the UI (the same idea as Flint's FLINT_OPEN /
//! FLINT_SHOT). The harness is Kiln's (`kiln-dev`): the variables, the step
//! runner, the screenshot and the steps every app has (`wait`, `quit`,
//! `scrollbench`, `mouse`, `click`, `pointer`, `keys`, `zoom`). Markify's own steps
//! and when it counts as ready or loading live here.
//!
//! - `MARKIFY_OPEN=<steps>` opens a screen once the library has loaded.
//!   Steps are comma-separated and run in order:
//!   `home`, `search:<query>`, `libsearch[:<query>]` (Library Search),
//!   `library[:playlists|albums|artists]`,
//!   `album:<n>`, `playlist:<n>`, `artist:<n>` (nth in the library),
//!   `artistliked:<n>` (that artist's liked songs, as their card opens them),
//!   `liked`, `localfiles`, `mix:<n>`, `setup` (Set up playback), `settings[:<name>]` (Settings, with that name typed for this Mac), `savename` (saved, as ↩ does), `renamenow` (its "Rename now"), `dragpreview` (the selection's drag ghost, drawn in place), `playlistdrag:<i>` / `playlistdrop:<i>` / `playlistdropfront:<i>` / `playlistdropsecond:<i>` (a sidebar playlist's drag ghost; dropped on the queue panel, its first row or its second), `likeddrop` (Liked Songs dropped on the queue), `liblist`, `libsort:<az|creator|year>`,
//!   `libfilter:<text>`, `play` (play the page's songs from the first),
//!   `play:<n>` (from row n), `pause`, `select:<n>`, `queue` (open the queue
//!   panel), `next:<n>` / `last:<n>` (queue the page's first n songs to the
//!   front / back), `lyrics`, `lyrics-scroll:<end|top|points>`, `nowplaying[:<album>]` / `nowplaying-ambient` / `nowplaying-menu`
//!   (the full-window Now Playing view, playing if nothing does), `palette[:<query>]`, `menu:<n>` (a row's
//!   context menu), `qmenu:<n>`, `nowmenu` (the bar's song), `devices` (the bar's device picker), `sidemenu:<i>` (a sidebar playlist), `sortmenu` (on Library), `reveal` (the bar's title clicked), `qselect:<n>`, `select:<a>-<b>`, `toast[:<text>]`, `shuffle`, `seek:<ms>`, `zoom:<factor>`, `keys:<keystrokes>` (space-separated, through
//!   the real key dispatcher), `signin` (the Sign in button pressed), `like` (⌘S: the playing song into Liked
//!   Songs or out), `likerow:<n>` (row n's song, the same), `addto:<i>`
//!   (the picked rows, else row 0, to the owner's i-th playlist),
//!   `removerow:<n>` (row n out of the playlist on screen), `submenu` (the
//!   open menu's "Add to playlist"), `fail-writes` (every later write fails
//!   as if offline; fixture runs), `lose-answers` (every later write lands and
//!   Spotify never says so; fixture runs), `slow-writes:<ms>` (every later write
//!   takes that long; fixture runs), `moverow:<n>x<delta>` (row n, or the
//!   selection it's in, moved as ⌥↑↓ do), `newplaylist[:<name>]` (the
//!   dialog; made at once with a name), `editplaylist:<i>` /
//!   `deleteplaylist:<i>` (their dialogs for a sidebar playlist),
//!   `cover:<file>` (that picture into the open dialog), `accept` (the
//!   dialog's ↩), `folder:<name>[/<name>]` (a playlist folder opened or
//!   shut), `recents:seed` (both search pages' Recent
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
//! - `MARKIFY_REMOTE_FIXTURE=playing|paused|none|here|offline|episode|fixed`
//!   (fixture runs): the Spotify Connect player over a pretend Spotify: a
//!   song on another device ("Playing on Pixel 9"), Markify's own with a
//!   queued song and autoplay (`here`), nothing anywhere, the phone's song
//!   with the network gone (`offline`), a podcast episode on the phone, or a
//!   phone whose volume can't be changed (`fixed`; see `elsewhere.rs`).
//! - `relatedall` (step) opens all of an artist page's "Fans also like".
//! - `volume:<percent>` (step) sets the volume as the slider would.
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
use kiln_dev::{DevApp, DevConfig, DevState, ScrollTarget, Step};
use markify_core::player::Command;
use markify_core::*;

/// The `MARKIFY_*` variables; a 1440×900 window and 400 ms before a shot.
/// The lines log where they did before kiln-dev, so `RUST_LOG=markify=…`
/// keeps them: steps and shots under `markify::dev`, frame stats and
/// `scrollbench:` under `markify::frame_stats`.
pub static DEV: DevConfig =
    DevConfig::new("MARKIFY").size(1440., 900.).shot_delay_ms(400).log_targets("markify::dev", "markify::frame_stats");

pub fn open_request() -> Option<String> {
    DEV.open_request()
}

pub fn shot_requested() -> bool {
    DEV.shot_requested()
}

/// A dev run (a screenshot or MARKIFY_OPEN) draws carets steady, so the
/// frame a capture grabs never lands in the blink's hidden half
pub fn still_caret() -> bool {
    DEV.still_caret()
}

/// Apply `MARKIFY_ZOOM`, if set (the harness's `<P>_ZOOM`)
pub fn apply_zoom() {
    kiln_dev::apply_zoom(&DEV);
}

pub fn window_size() -> (f32, f32) {
    DEV.window_size()
}

/// The runner's state for the app's view
pub fn state() -> DevState {
    DevState::new(&DEV)
}

impl MarkifyApp {
    /// Run the MARKIFY_OPEN steps once there's a library to open things in
    pub fn dev_open_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        kiln_dev::run_pending(self, window, cx);
    }
}

impl DevApp for MarkifyApp {
    fn dev(&self) -> &DevState {
        &self.dev
    }

    fn dev_mut(&mut self) -> &mut DevState {
        &mut self.dev
    }

    fn dev_ready(&self) -> bool {
        self.library.loaded
    }

    fn dev_loading(&self) -> bool {
        matches!(self.page, Page::Loading)
    }

    fn dev_shot_waiting(&self) -> bool {
        matches!(self.page, Page::Loading) || self.search.loading || self.lib_search.loading
    }

    /// Art decodes off the main thread
    fn dev_assets_loading(&self) -> usize {
        self.art.loading()
    }

    fn dev_scroll_target(&self) -> Option<ScrollTarget> {
        let rows = self.page_tracks().map(|(_, t)| t.len()).unwrap_or(0);
        Some(ScrollTarget { handle: self.scroll.clone(), label: format!("{:?}, {rows} rows", self.route) })
    }

    fn dev_step(&mut self, step: Step<'_>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (name, arg, n) = (step.name, step.arg, step.n());
        match name {
            "home" => self.navigate(Route::Home, cx),
            "setup" => self.navigate(Route::Setup, cx),
            // The Settings page; settings:<name> types a name there
            "settings" => {
                self.open_settings(window, cx);
                if !arg.is_empty() {
                    self.type_speaker_name(arg, window, cx);
                }
            }
            // Save what settings:<name> typed, as ↩ does; then "Rename now"
            "savename" => self.save_speaker_name(window, cx),
            "renamenow" => self.press_rename_now(cx),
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
                self.dev_drag = Some(cx.new(|_| crate::views::overlays::DragPreview { label: label.into(), covers, count, grabbed: None }));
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
            "localfiles" => self.navigate(Route::Playlist(markify_core::local_files::LOCAL_FILES.into()), cx),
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
            "like" => self.toggle_like_playing(cx),
            "likerow" => {
                if let Some((_, tracks)) = self.page_tracks() {
                    if let Some(t) = tracks.get(n).cloned() {
                        if let Some(liked) = self.liked_state(&t.uri) {
                            self.set_liked(vec![t], !liked, cx);
                        }
                    }
                }
            }
            "addto" => {
                let picked = if self.sel.is_empty() { self.page_tracks().and_then(|(_, t)| t.into_iter().next()).into_iter().collect() } else { self.selected_tracks() };
                if let Some(p) = self.playlist_targets().get(n).cloned() {
                    self.add_to_playlist(p, picked, cx);
                }
            }
            "removerow" => {
                if let Some(on) = self.editable_page() {
                    self.remove_from_playlist(on, vec![n], cx);
                }
            }
            "submenu" => {
                if let Some(menu) = self.context_menu.as_mut() {
                    if let Some(i) = menu.entries.iter().position(|e| matches!(e, crate::interact::MenuEntry::Submenu(..))) {
                        menu.open(i);
                    }
                }
                cx.notify();
            }
            "slow-writes" => markify_core::fixture::WRITE_MS.store(n as u64, std::sync::atomic::Ordering::Relaxed),
            // moverow:<n>x<delta>: row n picked (or the selection kept) and moved, as ⌥↑↓ do
            "moverow" => {
                if let Some((row, delta)) = arg.split_once('x') {
                    let (row, delta) = (row.parse().unwrap_or(0), delta.parse().unwrap_or(0));
                    if !self.sel.contains(row) {
                        self.sel.single(row);
                    }
                    self.step_rows(delta, cx);
                }
            }
            "newplaylist" if arg.is_empty() => self.new_playlist_dialog(Vec::new(), window, cx),
            "newplaylist" => self.create_playlist(arg.to_string(), String::new(), Vec::new(), cx),
            "editplaylist" | "deleteplaylist" => {
                if let Some(uri) = self.library.playlists.get(n).map(|p| p.uri.clone()) {
                    if name == "editplaylist" {
                        self.edit_playlist_dialog(&uri, window, cx);
                    } else {
                        self.delete_playlist_dialog(&uri, window, cx);
                    }
                }
            }
            "cover" => self.read_cover(arg.into(), cx),
            "accept" => self.accept_playlist_dialog(window, cx),
            "folder" => {
                self.folders.toggle(&arg.split('/').map(String::from).collect::<Vec<_>>());
                cx.notify();
            }
            "lose-answers" => markify_core::fixture::LOSE_ANSWERS.store(true, std::sync::atomic::Ordering::Relaxed),
            "fail-writes" => markify_core::fixture::FAIL_WRITES.store(true, std::sync::atomic::Ordering::Relaxed),
            // All of "Fans also like", as its "Show all" does
            "relatedall" => {
                self.related_all = true;
                cx.notify();
            }
            // The sign-out dialog; signout:go signs out (fixture runs only)
            "signin" => self.sign_in(cx),
            "signout" => {
                self.ask_sign_out(window, cx);
                if arg == "go" && crate::session::fixture_requested() {
                    self.confirm_sign_out(cx);
                }
            }
            "volume" => self.set_volume(n as f32 / 100.),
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
            // recents:seed fills both search pages' Recent with a mix of
            // the library (a screenshot run starts with none)
            "recents" if arg == "seed" => self.seed_recents(cx),
            _ => return false,
        }
        true
    }
}

/// In a screenshot run, draw frames on a timer instead of the display's
/// clock (kiln-dev's frame pump)
#[cfg(feature = "screenshots")]
pub fn pump_frames(window: &mut Window, cx: &mut Context<MarkifyApp>) {
    kiln_dev::shot::pump_frames(&DEV, window, cx);
}

#[cfg(feature = "screenshots")]
impl MarkifyApp {
    /// MARKIFY_SHOT=<path>: once the MARKIFY_OPEN steps ran and the art on
    /// screen has loaded, save the frame and quit
    pub fn dev_schedule_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        kiln_dev::shot::schedule_shot(self, window, cx);
    }
}
