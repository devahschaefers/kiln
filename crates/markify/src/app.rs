//! The app's state: where the owner is (route and back stack), what each page
//! loaded, the player's snapshot, art, and the keyboard.

use crate::art::{self, ArtStore, Decoded};
use crate::session::{Mode, Start};
use futures::StreamExt;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::*;
use markify_core::player::{Command, Player, PlayerState};
use markify_core::*;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

actions!(
    markify,
    [
        TogglePlay,
        NextTrack,
        PreviousTrack,
        FocusSearch,
        GoHome,
        GoLibrary,
        RowDown,
        RowUp,
        PlayRow,
        Back,
        ToggleQueue,
        ToggleLyrics,
        SeekForward,
        SeekBackward,
        ZoomIn,
        ZoomOut,
        ZoomReset,
    ]
);

pub const KEY_CONTEXT: &str = "Markify";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("space", TogglePlay, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-right", NextTrack, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-left", PreviousTrack, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-right", SeekForward, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-left", SeekBackward, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-f", FocusSearch, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-l", GoLibrary, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-1", GoHome, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-[", Back, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", Back, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-alt-q", ToggleQueue, Some(KEY_CONTEXT)),
        KeyBinding::new("l", ToggleLyrics, Some(KEY_CONTEXT)),
        KeyBinding::new("j", RowDown, Some(KEY_CONTEXT)),
        KeyBinding::new("k", RowUp, Some(KEY_CONTEXT)),
        KeyBinding::new("down", RowDown, Some(KEY_CONTEXT)),
        KeyBinding::new("up", RowUp, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", PlayRow, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomReset, None),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryTab {
    Playlists,
    Albums,
    Artists,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Home,
    Search,
    Library(LibraryTab),
    Album(String),
    Playlist(String),
    Artist(String),
}

pub enum Page {
    /// Home, search and the library draw from `MarkifyApp::library`
    Static,
    Loading,
    Failed(String),
    Album(Rc<Album>),
    Playlist(Rc<Playlist>),
    Artist(Rc<ArtistPage>),
}

#[derive(Default)]
pub struct Library {
    pub user: Option<User>,
    pub playlists: Vec<Playlist>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub recent: Vec<Track>,
    /// Personalized playlists (one quiet section on Home)
    pub mixes: Vec<Playlist>,
    pub loaded: bool,
    pub error: Option<String>,
}

pub struct SearchState {
    pub input: Entity<InputState>,
    pub results: Option<Rc<SearchResults>>,
    pub loading: bool,
    seq: u64,
    _debounce: Option<Task<()>>,
    _sub: Subscription,
}

pub struct MarkifyApp {
    pub mode: Mode,
    pub source: Arc<dyn Source>,
    pub player: Player,
    pub now: PlayerState,
    pub art: ArtStore,
    pub library: Library,
    pub route: Route,
    pub history: Vec<Route>,
    pub page: Page,
    page_seq: u64,
    /// Keyboard selection in the page's track list
    pub selected: Option<usize>,
    pub scroll: ScrollHandle,
    pub search: SearchState,
    pub queue_open: bool,
    /// The full-window lyrics view (views/lyrics.rs)
    pub lyrics_open: bool,
    pub focus: FocusHandle,
    pub viewport: Size<Pixels>,
    /// Children of the page's scroll container before its first track row
    pub rows_start: usize,
    /// Where the progress and volume lines were drawn (for click-to-seek)
    pub progress_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub volume_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub dev_open: Option<String>,
    pub dev_shot_scheduled: bool,
    pub dev_running: bool,
    _tasks: Vec<Task<()>>,
}

impl MarkifyApp {
    pub fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Start { mode, source, make_backend } = start;

        // The player's worker pings this channel on every change
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let player = Player::start(make_backend, move || {
            let _ = tx.unbounded_send(());
        });
        let mut tasks = Vec::new();
        tasks.push(cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                // Coalesce bursts
                while rx.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.player_changed(cx)).is_err() {
                    break;
                }
            }
        }));
        // The progress line and clock move while playing
        tasks.push(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let alive = this.update(cx, |this, cx| {
                if this.now.playing {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        }));

        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Songs, albums, artists, playlists"));
        let sub = cx.subscribe_in(&input, window, |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let query = state.read(cx).value().trim().to_string();
                this.search._debounce = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    this.update(cx, |this, cx| this.run_search(query, cx)).ok();
                }));
            }
        });

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut app = MarkifyApp {
            now: player.state(),
            mode,
            source,
            player,
            art: ArtStore::default(),
            library: Library::default(),
            route: Route::Home,
            history: Vec::new(),
            page: Page::Static,
            page_seq: 0,
            selected: None,
            scroll: ScrollHandle::new(),
            search: SearchState { input, results: None, loading: false, seq: 0, _debounce: None, _sub: sub },
            queue_open: false,
            lyrics_open: false,
            focus,
            viewport: window.viewport_size(),
            rows_start: 0,
            progress_bounds: Default::default(),
            volume_bounds: Default::default(),
            dev_open: crate::dev::open_request(),
            dev_shot_scheduled: false,
            dev_running: false,
            _tasks: tasks,
        };
        app.load_library(cx);
        app
    }

    pub fn set_art_fetcher(&mut self, fetch: art::Fetch) {
        self.art.fetch = Some(fetch);
    }

    fn player_changed(&mut self, cx: &mut Context<Self>) {
        self.now = self.player.state();
        cx.notify();
    }

    pub fn signed_out(&self) -> Option<&str> {
        match &self.mode {
            Mode::SignedOut(why) => Some(why),
            _ => None,
        }
    }

    // Data

    fn load_library(&mut self, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let task = cx.background_executor().spawn(async move {
            let user = source.me().ok();
            let playlists = source.playlists();
            let albums = source.saved_albums();
            let artists = source.followed_artists();
            let recent = source.recently_played();
            let mixes = source.made_for_you();
            (user, playlists, albums, artists, recent, mixes)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let (user, playlists, albums, artists, recent, mixes) = task.await;
            this.update(cx, |this, cx| {
                let mut errors = Vec::new();
                let lib = &mut this.library;
                lib.user = user;
                match playlists {
                    Ok(p) => lib.playlists = p,
                    Err(e) => errors.push(format!("playlists: {e:#}")),
                }
                match albums {
                    Ok(a) => lib.albums = a,
                    Err(e) => errors.push(format!("albums: {e:#}")),
                }
                match artists {
                    Ok(a) => lib.artists = a,
                    Err(e) => errors.push(format!("artists: {e:#}")),
                }
                match recent {
                    Ok(r) => lib.recent = r,
                    Err(e) => errors.push(format!("recently played: {e:#}")),
                }
                match mixes {
                    Ok(m) => lib.mixes = m,
                    Err(e) => errors.push(format!("made for you: {e:#}")),
                }
                for e in &errors {
                    log::warn!("library: {e}");
                }
                lib.error = errors.into_iter().next();
                lib.loaded = true;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        let from = std::mem::replace(&mut self.route, route);
        self.history.push(from);
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.open_route(cx);
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.history.pop() {
            self.route = prev;
            self.open_route(cx);
        }
    }

    fn open_route(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.page_seq += 1;
        let seq = self.page_seq;
        let source = self.source.clone();
        enum Loaded {
            Album(Album),
            Playlist(Playlist),
            Artist(ArtistPage),
        }
        let load: Option<Task<Result<Loaded, String>>> = match self.route.clone() {
            Route::Home | Route::Search | Route::Library(_) => None,
            Route::Album(uri) => Some(cx.background_executor().spawn(async move {
                source.album(&uri).map(Loaded::Album).map_err(|e| format!("{e:#}"))
            })),
            Route::Playlist(uri) => Some(cx.background_executor().spawn(async move {
                source.playlist(&uri).map(Loaded::Playlist).map_err(|e| format!("{e:#}"))
            })),
            Route::Artist(uri) => Some(cx.background_executor().spawn(async move {
                source.artist(&uri).map(Loaded::Artist).map_err(|e| format!("{e:#}"))
            })),
        };
        match load {
            None => self.page = Page::Static,
            Some(task) => {
                self.page = Page::Loading;
                self._tasks.push(cx.spawn(async move |this, cx| {
                    let result = task.await;
                    this.update(cx, |this, cx| {
                        if this.page_seq != seq {
                            return;
                        }
                        this.page = match result {
                            Ok(Loaded::Album(a)) => Page::Album(Rc::new(a)),
                            Ok(Loaded::Playlist(p)) => Page::Playlist(Rc::new(p)),
                            Ok(Loaded::Artist(a)) => Page::Artist(Rc::new(a)),
                            Err(e) => Page::Failed(e),
                        };
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        cx.notify();
    }

    pub fn run_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search.seq += 1;
        let seq = self.search.seq;
        if query.is_empty() {
            self.search.results = None;
            self.search.loading = false;
            cx.notify();
            return;
        }
        self.search.loading = true;
        let source = self.source.clone();
        let task = cx.background_executor().spawn(async move { source.search(&query) });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.search.seq != seq {
                    return;
                }
                this.search.loading = false;
                match result {
                    Ok(r) => this.search.results = Some(Rc::new(r)),
                    Err(e) => log::warn!("search: {e:#}"),
                }
                this.selected = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Cover art at `size` points, loading it if it isn't here yet; the
    /// cover's dominant color comes along once known
    pub fn cover(&mut self, art: &Art, size: f32, cx: &mut Context<Self>) -> (Option<Arc<RenderImage>>, Option<u32>) {
        let (image, start) = self.art.lookup(art, size);
        if start {
            let art = art.clone();
            let px = art::bucket(size);
            let fetch = self.art.fetch.clone();
            let task = cx.background_executor().spawn({
                let art = art.clone();
                async move { art::decode(&art, px, fetch.as_ref()) }
            });
            self._tasks.push(cx.spawn(async move |this, cx| {
                let decoded: Decoded = task.await;
                this.update(cx, |this, cx| {
                    this.art.finish(art, px, decoded);
                    cx.notify();
                })
                .ok();
            }));
        }
        (image, self.art.color(art))
    }

    // Playback

    pub fn play_tracks(&mut self, context_uri: Option<String>, tracks: Vec<Track>, index: usize) {
        self.player.send(Command::PlayContext { context_uri, tracks, index });
    }

    pub fn send(&self, command: Command) {
        self.player.send(command);
    }

    /// The tracks the current page lists, and the context they play in
    pub fn page_tracks(&self) -> Option<(Option<String>, Vec<Track>)> {
        match (&self.route, &self.page) {
            (_, Page::Album(a)) => {
                // Album pages list tracks without their album; put it back for the player
                Some((Some(a.uri.clone()), a.tracks.clone()))
            }
            (_, Page::Playlist(p)) => Some((Some(p.uri.clone()).filter(|u| u != LIKED_SONGS), p.tracks.clone())),
            (_, Page::Artist(a)) => Some((Some(a.artist.uri.clone()), a.top_tracks.clone())),
            (Route::Search, _) => self.search.results.as_ref().map(|r| (None, r.tracks.iter().take(SEARCH_TRACKS).cloned().collect())),
            (Route::Home, _) => Some((None, self.library.recent.iter().take(HOME_RECENT_ROWS).cloned().collect())),
            _ => None,
        }
    }

    pub fn play_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((context, tracks)) = self.page_tracks() {
            if index < tracks.len() {
                self.selected = Some(index);
                self.play_tracks(context, tracks, index);
                cx.notify();
            }
        }
    }

    // Actions

    /// True when typing goes to the search field: single keys stay text there
    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.search.input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn on_toggle_play(&mut self, _: &TogglePlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            cx.propagate();
            return;
        }
        if self.now.track.is_none() {
            // Nothing loaded: start the page's tracks
            self.play_row(self.selected.unwrap_or(0), cx);
        } else {
            self.send(Command::Toggle);
        }
    }

    pub fn on_next(&mut self, _: &NextTrack, _: &mut Window, _: &mut Context<Self>) {
        self.send(Command::Next);
    }

    pub fn on_previous(&mut self, _: &PreviousTrack, _: &mut Window, _: &mut Context<Self>) {
        self.send(Command::Previous);
    }

    pub fn on_seek_forward(&mut self, _: &SeekForward, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            cx.propagate();
            return;
        }
        self.send(Command::Seek(self.now.position_ms().saturating_add(10_000)));
    }

    pub fn on_seek_backward(&mut self, _: &SeekBackward, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            cx.propagate();
            return;
        }
        self.send(Command::Seek(self.now.position_ms().saturating_sub(10_000)));
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Search, cx);
        let input = self.search.input.clone();
        input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn on_focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_search(window, cx);
    }

    pub fn on_go_home(&mut self, _: &GoHome, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.navigate(Route::Home, cx);
    }

    pub fn on_go_library(&mut self, _: &GoLibrary, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let tab = match self.route {
            Route::Library(tab) => tab,
            _ => LibraryTab::Playlists,
        };
        self.navigate(Route::Library(tab), cx);
    }

    pub fn on_back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            // Escape leaves the field first
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.lyrics_open {
            self.lyrics_open = false;
            cx.notify();
            return;
        }
        if self.queue_open {
            self.queue_open = false;
            cx.notify();
            return;
        }
        self.go_back(cx);
    }

    pub fn on_toggle_lyrics(&mut self, _: &ToggleLyrics, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            cx.propagate();
            return;
        }
        self.lyrics_open = !self.lyrics_open;
        cx.notify();
    }

    /// More MARKIFY_OPEN steps (palette, menus); false if `name` isn't one
    pub fn dev_step_more(&mut self, _name: &str, _arg: &str, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        false
    }

    pub fn on_toggle_queue(&mut self, _: &ToggleQueue, _: &mut Window, cx: &mut Context<Self>) {
        self.queue_open = !self.queue_open;
        cx.notify();
    }

    fn move_selection(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let typing = self.typing(window, cx);
        let n = self.page_tracks().map(|(_, t)| t.len()).unwrap_or(0);
        if n == 0 {
            cx.propagate();
            return;
        }
        if typing {
            // Down from the search field moves into the results
            window.focus(&self.focus, cx);
        }
        let next = match self.selected {
            None => 0,
            Some(i) => (i as i32 + delta).clamp(0, n as i32 - 1) as usize,
        };
        self.selected = Some(next);
        self.scroll_to_row(next);
        cx.notify();
    }

    /// Keep the selected row in view. Track rows are direct children of the
    /// page's scroll container, after `row_offset` header children.
    fn scroll_to_row(&mut self, index: usize) {
        self.scroll.scroll_to_item(self.rows_start + index);
    }

    pub fn on_row_down(&mut self, _: &RowDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) && !self.search.results.as_ref().is_some_and(|r| !r.tracks.is_empty()) {
            cx.propagate();
            return;
        }
        if self.typing(window, cx) && window.modifiers().shift {
            cx.propagate();
            return;
        }
        self.move_selection(1, window, cx);
    }

    pub fn on_row_up(&mut self, _: &RowUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            cx.propagate();
            return;
        }
        self.move_selection(-1, window, cx);
    }

    pub fn on_play_row(&mut self, _: &PlayRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            // Enter in the search field plays the first song
            if self.search.results.as_ref().is_some_and(|r| !r.tracks.is_empty()) {
                self.play_row(0, cx);
            } else {
                cx.propagate();
            }
            return;
        }
        match self.selected {
            Some(i) => self.play_row(i, cx),
            None => cx.propagate(),
        }
    }

    pub fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        hearth::zoom::step(1);
        cx.notify();
    }

    pub fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        hearth::zoom::step(-1);
        cx.notify();
    }

    pub fn on_zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        hearth::zoom::set_zoom(1.0);
        cx.notify();
    }
}

/// Songs listed on the search page
pub const SEARCH_TRACKS: usize = 8;
/// Recently played rows on Home
pub const HOME_RECENT_ROWS: usize = 6;

impl Drop for MarkifyApp {
    fn drop(&mut self) {
        self.player.send(Command::Shutdown);
    }
}
