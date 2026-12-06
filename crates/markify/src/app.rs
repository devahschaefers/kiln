//! The app's state: where the owner is (route and back stack), what each page
//! loaded, the player's snapshot, art, and the keyboard.

use crate::art::{self, ArtStore, Decoded};
use crate::interact::*;
use markify_macos::{NowPlaying, RemoteCommand as Remote};
use crate::selection::Selection;
use crate::views::palette::Palette;
use crate::session::{Mode, Playback, Problem, Start};
use hearth::art::Cover;
use futures::StreamExt;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::*;
use markify_core::player::{Command, Player, PlayerState};
use markify_core::*;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub use crate::keys::*;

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
    /// What playback needs before it can start
    Setup,
}

pub enum Page {
    /// Home, search and the library draw from `MarkifyApp::library`
    Static,
    Loading,
    Failed(Problem),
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
    /// What those songs were played from (the mirror's plays with their
    /// context); None without a synced mirror, when Home shows albums
    pub played: Option<Vec<crate::mirror::Played>>,
    /// Personalized playlists (one quiet section on Home)
    pub mixes: Vec<Playlist>,
    /// Liked songs, most recent first (up to LIKED_PREVIEW), and the total
    pub liked: Vec<Track>,
    pub liked_count: usize,
    pub loaded: bool,
    /// Why the last load (or part of it) failed
    pub problem: Option<Problem>,
    /// The parts that failed ("playlists", "saved albums"...)
    pub failed: Vec<&'static str>,
    /// When the next try starts by itself (offline, rate limited)
    pub retry_at: Option<std::time::Instant>,
    /// Spotify can't be reached but the mirror had it all: when the mirror
    /// last synced (ms since the epoch), for "your library as of 2 hr ago"
    pub cached_since: Option<i64>,
    /// Bumped by every load, so a stale retry timer stands down
    seq: u64,
}

impl Library {
    /// Nothing at all came back
    pub fn is_blank(&self) -> bool {
        self.playlists.is_empty() && self.albums.is_empty() && self.artists.is_empty() && self.liked_count == 0
    }
}

pub struct SearchState {
    pub input: Entity<InputState>,
    /// The field's caret, drawn bigger and bluer than the input's own
    pub caret: Entity<hearth::caret::Caret>,
    pub results: Option<Rc<SearchResults>>,
    pub loading: bool,
    pub problem: Option<Problem>,
    /// What was last searched for (trimmed)
    pub query: String,
    /// The field has the keyboard: ↩ acts on the first song, so it shows
    pub focused: bool,
    /// The library's own songs that match (the mirror's full-text search,
    /// every song in every playlist); None without a synced mirror, when
    /// the liked songs in memory stand in
    pub mine: Option<Vec<Track>>,
    seq: u64,
    _debounce: Option<Task<()>>,
    _sub: Subscription,
}

pub struct MarkifyApp {
    pub mode: Mode,
    /// Whether anything can play (browsing and the queue work regardless)
    pub playback: Playback,
    /// Pages opened lately, newest first: route, title, kind, art (⌘K's "Recent")
    pub visited: Vec<(Route, String, &'static str, Art)>,
    /// The player error already told (a new one gets a toast)
    told_error: Option<String>,
    /// The wash of the page on screen (set while the page renders)
    pub page_tint: Option<hearth::art::Tint>,
    /// The page's wash and the bar's, crossfading when they change
    pub wash: crate::wash::Wash,
    pub bar_wash: crate::wash::Wash,
    /// The rows just queued, and when (the queue panel lights them)
    pub flash: Option<(std::time::Instant, Vec<String>)>,
    /// macOS Now Playing and the media keys (live runs only)
    now_playing: Option<NowPlaying>,
    /// The playing song's cover for Control Center, by song URI (fetched
    /// and PNG-encoded off the main thread once per song)
    np_cover: Option<(String, markify_macos::Artwork)>,
    np_cover_asked: Option<String>,
    pub source: Arc<dyn Source>,
    pub player: Player,
    pub now: PlayerState,
    pub art: ArtStore,
    pub library: Library,
    pub route: Route,
    pub history: Vec<Route>,
    /// Where Back came from, for Forward (cleared by any other navigation)
    pub forward: Vec<Route>,
    /// The artist page shows ten popular songs instead of five
    pub artist_more: bool,
    /// Every liked song by the artist, not just the first three
    pub artist_liked_all: bool,
    /// The page on screen is the mirror's copy: Spotify couldn't be asked
    /// for a fresh one (why, for the quiet note under the header)
    pub page_stale: Option<Problem>,
    /// A drag of songs has hovered the bar's queue button since then (the
    /// panel springs open after `SPRING`)
    pub queue_spring: Option<std::time::Instant>,
    /// The local library mirror and its background sync (live runs)
    pub mirror: Option<crate::mirror::Mirror>,
    pub sync: Option<SyncRun>,
    /// "Syncing Liked Songs · 3,000 of 17,000" while a sync runs
    pub sync_status: Option<String>,
    /// The bar's seek or volume line being dragged, and where it's at
    pub sliding: Option<(Slider, f32)>,
    /// Where the pointer rests over the seek line (0 to 1): a ghost to there
    /// and the time it would seek to
    pub seek_hover: Option<f32>,
    /// Where the keyboard's row or card was last drawn (a menu opened from
    /// the keyboard appears there)
    pub key_anchor: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// The volume before muting, for unmuting to
    pub unmute_to: Option<f32>,
    /// When queueing last started playback from nothing (until the player
    /// says a song is loaded, a second press queues instead of restarting)
    pub starting: Option<std::time::Instant>,
    /// The last song put into the mirror's plays
    pub recorded: Option<String>,
    /// When a queue edit was last sent (the player's can_undo may not
    /// say so yet)
    pub edited_at: std::cell::Cell<Option<std::time::Instant>>,
    /// The cards the page drew last frame (Home, Library, search tiles, an
    /// artist's liked songs), in order: what j/k walk when the page has no
    /// song rows
    pub cards: Vec<crate::views::pages::CardTarget>,
    /// The keyboard's card, an index into `cards`
    pub card_cursor: Option<usize>,
    /// How many of `cards` are drawn above the song rows (Search's tiles)
    pub cards_above: usize,
    /// The cursor just moved by key: its card scrolls into view once drawn
    pub card_scroll: std::rc::Rc<std::cell::Cell<bool>>,
    pub page: Page,
    page_seq: u64,
    /// Selection in the page's track list
    pub sel: Selection,
    /// Selection in the queue panel (indices into `now.upcoming`)
    pub queue_sel: Selection,
    /// Which list the keyboard works in
    pub area: Area,
    pub toast: Option<Toast>,
    pub context_menu: Option<ContextMenu>,
    pub palette: Option<Palette>,
    pub scroll: ScrollHandle,
    /// The sidebar's playlist list (⌥⌘↑↓ keeps the open one in view)
    pub sidebar_scroll: ScrollHandle,
    pub search: SearchState,
    /// The library page's sort, view and filter
    pub lib_view: crate::views::library::LibView,
    pub queue_open: bool,
    /// The full-window lyrics view (views/lyrics.rs)
    pub lyrics_open: bool,
    pub focus: FocusHandle,
    pub viewport: Size<Pixels>,
    /// Children of the page's scroll container before its first track row
    pub rows_start: usize,
    /// A song to point at once its page is up (the bar's title was clicked)
    pub reveal: Option<String>,
    /// Its row, to scroll into view on the next frame
    pub reveal_row: Option<usize>,
    /// The back / forward band for the page being drawn (see `page_frame`)
    /// Where the progress and volume lines were drawn (for click-to-seek)
    pub progress_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub volume_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub dev_open: Option<String>,
    pub dev_shot_scheduled: bool,
    pub dev_running: bool,
    /// A drag preview drawn in place (the `dragpreview` shot step)
    pub dev_drag: Option<Entity<crate::views::overlays::DragPreview>>,
    /// A redraw loop runs while covers fade in
    fade_pump: bool,
    _tasks: Vec<Task<()>>,
}

impl MarkifyApp {
    pub fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Start { mode, source, make_backend, playback, art: art_fetch, mirror, engine_check } = start;

        // The player's worker pings this channel on every change
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let player = Player::start(make_backend, move || {
            let _ = tx.unbounded_send(());
        });
        // On quit, stop playback and drop the engine (a Soloist process
        // must not outlive the app)
        cx.on_app_quit(|this, _| {
            if !this.player.shutdown(Duration::from_secs(2)) {
                log::warn!("the player didn't stop within 2 s of quitting");
            }
            this.stop_sync(Duration::from_secs(2));
            async {}
        })
        .detach();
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

        // The media keys and Control Center, in a live run only (never an
        // agent's fixture or screenshot run)
        let now_playing = if matches!(mode, Mode::Live) && !crate::dev::shot_requested() {
            let (remote_tx, mut remote_rx) = futures::channel::mpsc::unbounded::<Remote>();
            tasks.push(cx.spawn(async move |this, cx| {
                while let Some(r) = remote_rx.next().await {
                    if this.update(cx, |this, cx| this.remote(r, cx)).is_err() {
                        break;
                    }
                }
            }));
            // None off the main thread (GPUI builds the app on it)
            NowPlaying::new(move |r| {
                let _ = remote_tx.unbounded_send(r);
            })
        } else {
            None
        };

        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Songs, albums, artists, playlists"));
        let caret = hearth::caret::Caret::new(&input, cx);
        let sub = cx.subscribe_in(&input, window, |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Focus | InputEvent::Blur) {
                this.search.focused = matches!(ev, InputEvent::Focus);
                cx.notify();
            }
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
            now_playing,
            np_cover: None,
            np_cover_asked: None,
            flash: None,
            page_tint: None,
            wash: Default::default(),
            bar_wash: Default::default(),
            mode,
            playback,
            visited: Vec::new(),
            told_error: None,
            source,
            player,
            art: ArtStore::with_fetch(art_fetch),
            library: Library::default(),
            route: Route::Home,
            history: Vec::new(),
            forward: Vec::new(),
            artist_more: false,
            artist_liked_all: false,
            page_stale: None,
            queue_spring: None,
            mirror,
            sync: None,
            sync_status: None,
            sliding: None,
            seek_hover: None,
            unmute_to: None,
            starting: None,
            recorded: None,
            edited_at: Default::default(),
            key_anchor: Default::default(),
            cards: Vec::new(),
            card_cursor: None,
            cards_above: 0,
            card_scroll: Default::default(),
            page: Page::Static,
            page_seq: 0,
            sel: Selection::default(),
            queue_sel: Selection::default(),
            area: Area::Page,
            toast: None,
            context_menu: None,
            palette: None,
            scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
            lib_view: crate::views::library::LibView::new(window, cx),
            search: SearchState { input, caret, results: None, loading: false, problem: None, query: String::new(), focused: false, mine: None, seq: 0, _debounce: None, _sub: sub },
            queue_open: false,
            lyrics_open: false,
            focus,
            viewport: window.viewport_size(),
            rows_start: 0,
            reveal: None,
            reveal_row: None,
            progress_bounds: Default::default(),
            volume_bounds: Default::default(),
            dev_open: crate::dev::open_request(),
            dev_shot_scheduled: false,
            dev_running: false,
            dev_drag: None,
            fade_pump: false,
            _tasks: tasks,
        };
        if let Some(check) = engine_check {
            let task = cx.background_executor().spawn(async move { check() });
            app.push_task(cx.spawn(async move |this, cx| {
                let playback = task.await;
                this.update(cx, |this, cx| {
                    this.playback = playback;
                    cx.notify();
                })
                .ok();
            }));
        }
        app.load_library(cx);
        app.start_sync(cx);
        #[cfg(feature = "screenshots")]
        crate::dev::pump_frames(window, cx);
        app
    }

    /// Note a play in the mirror (off the main thread), then refresh Home's
    /// Recently played from it
    fn record_play(&mut self, uri: String, context: Option<String>, cx: &mut Context<Self>) {
        let Some(m) = self.mirror.as_ref().map(|m| m.source.clone()) else { return };
        let task = cx.background_executor().spawn(async move { m.record_play(&uri, context.as_deref()).then(|| m.jump_back_in(8)).flatten() });
        self.push_task(cx.spawn(async move |this, cx| {
            if let Some(played) = task.await {
                this.update(cx, |this, cx| {
                    this.library.played = Some(played);
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    fn player_changed(&mut self, cx: &mut Context<Self>) {
        self.now = self.player.state();
        if self.now.track.is_some() || self.now.error.is_some() {
            self.starting = None;
        }
        // A song that started playing goes into the mirror's plays (once)
        if let Some(t) = self.now.track.as_ref().filter(|_| self.now.playing && !self.now.loading) {
            if self.recorded.as_deref() != Some(t.uri.as_str()) {
                self.recorded = Some(t.uri.clone());
                let (uri, context) = (t.uri.clone(), self.now.context_uri.clone());
                self.record_play(uri, context, cx);
            }
        }
        // A playback failure is told once, quietly, in the toast
        if self.now.error != self.told_error {
            self.told_error = self.now.error.clone();
            if let Some(e) = self.now.error.clone() {
                self.tell_playback_problem(&e, cx);
            }
        }
        self.update_system_now_playing(cx);
        // Repeat's wrap-around rows can't be edited, so they can't be picked
        self.queue_sel.clamp(self.now.editable);
        cx.notify();
    }

    /// Tell macOS what's playing (Control Center, the lock screen). Called on
    /// every player change: `update` only talks to macOS when the song, its
    /// cover, play/pause or a seek changed.
    fn update_system_now_playing(&mut self, cx: &mut Context<Self>) {
        if self.now_playing.is_none() {
            return;
        }
        let Some(t) = self.now.track.clone() else {
            self.np_cover = None;
            self.np_cover_asked = None;
            if let Some(np) = &mut self.now_playing {
                np.clear();
            }
            return;
        };
        if self.np_cover_asked.as_deref() != Some(t.uri.as_str()) {
            self.fetch_np_cover(&t, cx);
        }
        let info = markify_macos::TrackInfo {
            id: t.uri.clone(),
            title: t.name.clone(),
            artist: t.artist_names(),
            album: t.album.name.clone(),
            duration_ms: t.duration_ms,
            artwork: self.np_cover.as_ref().filter(|(uri, _)| *uri == t.uri).map(|(_, a)| a.clone()),
        };
        let (position, playing) = (self.now.position_ms(), self.now.playing);
        if let Some(np) = &mut self.now_playing {
            np.update(&info, position, playing);
        }
    }

    /// The cover for Control Center: 600 px, encoded on the fetcher thread.
    /// The title goes up first; `update` pushes again when this lands.
    fn fetch_np_cover(&mut self, t: &Track, cx: &mut Context<Self>) {
        let uri = t.uri.clone();
        // Asked for once per song, even before it arrives
        self.np_cover_asked = Some(uri.clone());
        let (tx, rx) = futures::channel::oneshot::channel();
        let done: markify_core::artwork::Done = Box::new(move |img| {
            let _ = tx.send(img.and_then(|i| markify_macos::Artwork::from_rgba(&i)));
        });
        let ready = markify_core::artwork::Artwork::global().get(&t.album.art, 600, done);
        let task = cx.spawn(async move |this, cx| {
            let art = match ready {
                Some(img) => cx.background_executor().spawn(async move { markify_macos::Artwork::from_rgba(&img) }).await,
                None => rx.await.ok().flatten(),
            };
            if let Some(art) = art {
                this.update(cx, |this, cx| {
                    if this.now.track.as_ref().is_some_and(|t| t.uri == uri) {
                        this.np_cover = Some((uri, art));
                        this.update_system_now_playing(cx);
                    }
                })
                .ok();
            }
        });
        self.push_task(task);
    }

    /// A media key, AirPods or Control Center
    fn remote(&mut self, remote: Remote, cx: &mut Context<Self>) {
        match remote {
            // Nothing loaded: what space does (the queue, the cursor's row,
            // or the songs played last)
            Remote::Play | Remote::Toggle if self.now.track.is_none() => self.resume(cx),
            Remote::Play => self.send(Command::Play),
            Remote::Pause => self.send(Command::Pause),
            Remote::Toggle => self.send(Command::Toggle),
            Remote::Next => self.send(Command::Next),
            Remote::Previous => self.send(Command::Previous),
            Remote::Seek(ms) => self.send(Command::Seek(ms)),
        }
    }

    pub fn signed_out(&self) -> Option<&str> {
        match &self.mode {
            Mode::SignedOut(why) => Some(why),
            _ => None,
        }
    }

    // Data

    /// Load (or reload) the owner's library. What loads stays even if
    /// another part fails; a failure the app can wait out (offline, rate
    /// limited) tries again by itself.
    pub fn load_library(&mut self, cx: &mut Context<Self>) {
        self.library.seq += 1;
        self.library.retry_at = None;
        let seq = self.library.seq;
        let source = self.source.clone();
        let mirror = self.mirror.as_ref().map(|m| m.source.clone());
        let task = cx.background_executor().spawn(async move {
            // The one call a synced mirror still makes to Spotify, so it's
            // also how an offline run finds out
            let user = source.me();
            let synced_at = mirror.as_ref().filter(|m| m.is_ready()).and_then(|m| m.library().stats().ok()?.last_sync_at);
            let played = mirror.as_ref().and_then(|m| m.jump_back_in(8));
            let playlists = source.playlists();
            let albums = source.saved_albums();
            let artists = source.followed_artists();
            let recent = source.recently_played();
            let mixes = source.made_for_you();
            // A few first (the cover and the count); the rest after
            let liked = source.liked_preview(LIKED_FIRST);
            (user, synced_at, played, playlists, albums, artists, recent, mixes, liked)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let (user, synced_at, played, playlists, albums, artists, recent, mixes, liked) = task.await;
            this.update(cx, |this, cx| {
                if this.library.seq != seq {
                    return;
                }
                let mut errors: Vec<(&'static str, anyhow::Error)> = Vec::new();
                let lib = &mut this.library;
                let me_problem = match user {
                    Ok(user) => {
                        lib.user = Some(user);
                        None
                    }
                    Err(e) => Some(Problem::classify(&e)),
                };
                match playlists {
                    Ok(p) => lib.playlists = p,
                    Err(e) => errors.push(("playlists", e)),
                }
                match albums {
                    Ok(a) => lib.albums = a,
                    Err(e) => errors.push(("saved albums", e)),
                }
                match artists {
                    Ok(a) => lib.artists = a,
                    Err(e) => errors.push(("artists", e)),
                }
                // A failed read keeps what Home shows
                if played.is_some() {
                    lib.played = played;
                }
                match recent {
                    Ok(r) => lib.recent = r,
                    Err(e) => errors.push(("recently played", e)),
                }
                match mixes {
                    Ok(m) => lib.mixes = m,
                    Err(e) => errors.push(("made for you", e)),
                }
                let mut more_liked = false;
                match liked {
                    Ok((count, tracks)) => {
                        more_liked = count > tracks.len();
                        lib.liked_count = count;
                        lib.liked = tracks;
                    }
                    Err(e) => errors.push(("liked songs", e)),
                }
                for (what, e) in &errors {
                    log::warn!("library: {what}: {e:#}");
                }
                lib.problem = errors.first().map(|(_, e)| Problem::classify(e));
                lib.failed = errors.iter().map(|(what, _)| *what).collect();
                // Everything came from the mirror, but Spotify itself is out
                // of reach: keep the library, say so, and keep trying
                lib.cached_since = None;
                if lib.problem.is_none() {
                    if let (Some(p @ (Problem::Offline | Problem::RateLimited(_))), Some(at)) = (me_problem, synced_at) {
                        log::info!("library: showing the mirror ({})", p.title());
                        lib.problem = Some(p);
                        lib.cached_since = Some(at);
                    }
                }
                lib.loaded = true;
                let retry = lib.problem.as_ref().and_then(Problem::retry_in);
                if more_liked {
                    this.load_more_liked(seq, cx);
                }
                if let Some(wait) = retry {
                    this.retry_library(wait, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The rest of the liked songs' preview (artist pages' "Your liked songs by")
    fn load_more_liked(&mut self, seq: u64, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let task = cx.background_executor().spawn(async move { source.liked_preview(LIKED_PREVIEW) });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.library.seq != seq {
                    return;
                }
                match result {
                    Ok((count, tracks)) => {
                        this.library.liked_count = count;
                        this.library.liked = tracks;
                        cx.notify();
                    }
                    Err(e) => log::warn!("library: more liked songs: {e:#}"),
                }
            })
            .ok();
        }));
    }

    /// Count down (the page shows it) and load the library again
    fn retry_library(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let seq = self.library.seq;
        let at = std::time::Instant::now() + wait;
        self.library.retry_at = Some(at);
        self._tasks.push(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let go_on = this
                .update(cx, |this, cx| {
                    if this.library.seq != seq {
                        return false;
                    }
                    if std::time::Instant::now() >= at {
                        this.load_library(cx);
                        return false;
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !go_on {
                break;
            }
        }));
    }

    /// Try the page on screen again
    pub fn reload_page(&mut self, cx: &mut Context<Self>) {
        self.open_route(cx);
    }

    /// Take away what covers the page (Now Playing, lyrics): going
    /// anywhere shows where you went, and the keys reach it
    pub fn uncover(&mut self, cx: &mut Context<Self>) {
        self.dismiss_now_playing(cx);
        self.close_lyrics(cx);
    }

    /// Lyrics step aside: esc, their corner button, or going anywhere
    pub fn close_lyrics(&mut self, cx: &mut Context<Self>) {
        if self.lyrics_open {
            self.lyrics_open = false;
            cx.notify();
        }
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        // Going anywhere (⌘F, ⌘L, the palette) uncovers the page
        self.uncover(cx);
        if route == self.route {
            return;
        }
        let from = std::mem::replace(&mut self.route, route);
        self.history.push(from);
        self.forward.clear();
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.open_route(cx);
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.history.pop() {
            let from = std::mem::replace(&mut self.route, prev);
            self.forward.push(from);
            self.uncover(cx);
            self.open_route(cx);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.forward.pop() {
            let from = std::mem::replace(&mut self.route, next);
            self.history.push(from);
            self.uncover(cx);
            self.open_route(cx);
        }
    }

    fn open_route(&mut self, cx: &mut Context<Self>) {
        self.sel.clear();
        self.artist_more = false;
        self.artist_liked_all = false;
        self.page_stale = None;
        self.card_cursor = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.page_seq += 1;
        let seq = self.page_seq;
        let source = self.source.clone();
        enum Loaded {
            Album(Album),
            Playlist(Playlist),
            /// The mirror's copy, after Spotify failed
            StalePlaylist(Playlist, Problem),
            Artist(ArtistPage),
        }
        let load: Option<Task<anyhow::Result<Loaded>>> = match self.route.clone() {
            Route::Home | Route::Search | Route::Library(_) | Route::Setup => None,
            Route::Album(uri) => Some(cx.background_executor().spawn(async move { source.album(&uri).map(Loaded::Album) })),
            Route::Playlist(uri) => {
                let mirror = self.mirror.as_ref().map(|m| m.source.clone());
                Some(cx.background_executor().spawn(async move {
                    match source.playlist(&uri) {
                        Ok(p) => Ok(Loaded::Playlist(p)),
                        // Spotify failed too: what the mirror has beats an error page
                        Err(e) => match mirror.and_then(|m| m.stored_playlist(&uri)) {
                            Some(p) => {
                                log::warn!("page: {e:#}; showing the mirror's copy");
                                Ok(Loaded::StalePlaylist(p, Problem::classify(&e)))
                            }
                            None => Err(e),
                        },
                    }
                }))
            }
            Route::Artist(uri) => Some(cx.background_executor().spawn(async move { source.artist(&uri).map(Loaded::Artist) })),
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
                        if let Ok(loaded) = &result {
                            let (route, title, kind, art) = match loaded {
                                Loaded::Album(a) => (Route::Album(a.uri.clone()), a.name.clone(), "Album", a.art.clone()),
                                Loaded::Playlist(p) | Loaded::StalePlaylist(p, _) => {
                                    (Route::Playlist(p.uri.clone()), p.name.clone(), "Playlist", p.art.clone())
                                }
                                Loaded::Artist(a) => {
                                    (Route::Artist(a.artist.uri.clone()), a.artist.name.clone(), "Artist", a.artist.art.clone())
                                }
                            };
                            this.visited.retain(|v| v.0 != route);
                            this.visited.insert(0, (route, title, kind, art));
                            this.visited.truncate(8);
                        }
                        this.page = match result {
                            Ok(Loaded::Album(a)) => Page::Album(Rc::new(a)),
                            Ok(Loaded::Playlist(p)) => {
                                // A playlist listed without art (no custom image) has a
                                // cover now; the sidebar and grids take it too
                                if !p.art.is_none() {
                                    if let Some(listed) =
                                        this.library.playlists.iter_mut().find(|l| l.uri == p.uri && l.art.is_none())
                                    {
                                        listed.art = p.art.clone();
                                    }
                                }
                                Page::Playlist(Rc::new(p))
                            }
                            Ok(Loaded::StalePlaylist(p, why)) => {
                                this.page_stale = Some(why);
                                Page::Playlist(Rc::new(p))
                            }
                            Ok(Loaded::Artist(a)) => Page::Artist(Rc::new(a)),
                            Err(e) => {
                                log::warn!("page: {e:#}");
                                Page::Failed(Problem::classify(&e))
                            }
                        };
                        this.apply_reveal();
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
        self.search.query = query.clone();
        if query.is_empty() {
            self.search.results = None;
            self.search.mine = None;
            self.search.loading = false;
            self.search.problem = None;
            cx.notify();
            return;
        }
        // The last query's library songs would list under this one, and a
        // cursor on them would point at a different song once they go
        self.search.mine = None;
        self.sel.clear();
        self.card_cursor = None;
        // The library first: local, so it lands before Spotify answers
        if let Some(m) = self.mirror.as_ref().map(|m| m.source.clone()) {
            let q = query.clone();
            let local = cx.background_executor().spawn(async move { m.search_songs(&q, SEARCH_LIKED) });
            // Detached, not kept: each checks its seq, and every keystroke makes two
            self.push_task(cx.spawn(async move |this, cx| {
                let mine = local.await;
                this.update(cx, |this, cx| {
                    if this.search.seq == seq {
                        let at = this.search_pick();
                        this.search.mine = mine;
                        this.keep_search_pick(at);
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        self.search.loading = true;
        let source = self.source.clone();
        let task = cx.background_executor().spawn(async move { source.search(&query) });
        self.push_task(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.search.seq != seq {
                    return;
                }
                let at = this.search_pick();
                this.search.loading = false;
                match result {
                    Ok(r) => {
                        this.search.results = Some(Rc::new(r));
                        this.search.problem = None;
                    }
                    Err(e) => {
                        log::warn!("search: {e:#}");
                        this.search.problem = Some(Problem::classify(&e));
                        // The last query's catalog songs don't belong under this one
                        this.search.results = None;
                    }
                }
                // The list grew or reordered under the cursor: keep it on its song
                this.keep_search_pick(at);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Cover art at `size` points, loading it if it isn't here yet; the
    /// cover's dominant color comes along once known
    pub fn cover(&mut self, art: &Art, size: f32, cx: &mut Context<Self>) -> (Cover, Option<u32>) {
        let (image, start) = self.art.lookup(art, size);
        if start {
            let art = art.clone();
            let px = art::bucket(size);
            let fetch = self.art.fetch.clone();
            let asked = std::time::Instant::now();
            // A mosaic asks for its four covers at half size and puts them
            // together once they're all here
            let tile_px = px.div_ceil(2);
            let tiles = match (&art, fetch.as_ref()) {
                (Art::Mosaic(urls), Some(fetch)) => Some(
                    urls.iter()
                        .map(|url| {
                            let (tx, rx) = futures::channel::oneshot::channel();
                            let done: art::Done = Box::new(move |img| {
                                let _ = tx.send(img);
                            });
                            (fetch(&Art::Urls(vec![(url.clone(), 0)]), tile_px, done), rx)
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            };
            // Real covers: ask the cache and await its callback (no thread
            // waits on the network); generated ones are drawn here
            let pending = match (&art, fetch) {
                (Art::Urls(_), Some(fetch)) => {
                    let (tx, rx) = futures::channel::oneshot::channel();
                    let done: art::Done = Box::new(move |img| {
                        let _ = tx.send(img);
                    });
                    Some((fetch(&art, px, done), rx))
                }
                _ => None,
            };
            let task = cx.background_executor().spawn({
                let art = art.clone();
                async move {
                    let rgba = match (pending, tiles) {
                        (Some((Some(now), _)), _) => Some(art::fitted(&now, px)),
                        (Some((None, later)), _) => later.await.ok().flatten().map(|img| art::fitted(&img, px)),
                        (None, Some(tiles)) => {
                            let mut got = Vec::with_capacity(tiles.len());
                            for (now, later) in tiles {
                                let img = match now {
                                    Some(img) => Some(img),
                                    None => later.await.ok().flatten(),
                                };
                                got.push(img.map(|img| art::fitted(&img, tile_px)));
                            }
                            art::mosaic(&got, px)
                        }
                        (None, None) => art::generated(&art, px),
                    };
                    art::decode(rgba)
                }
            });
            cx.spawn(async move |this, cx| {
                let decoded: Decoded = task.await;
                // Quick loads (memory, disk, generated) just appear; slow
                // ones were drawn as an empty tile first and fade in
                let fade = asked.elapsed() > std::time::Duration::from_millis(60);
                this.update(cx, |this, cx| {
                    this.art.finish(art, px, decoded, fade);
                    if fade {
                        this.pump_fades(cx);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        (image, self.art.color(art))
    }

    /// Keep drawing while a cover fades in (one pump at a time)
    pub fn pump_fades(&mut self, cx: &mut Context<Self>) {
        if self.fade_pump {
            return;
        }
        self.fade_pump = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
            let more = this
                .update(cx, |this, cx| {
                    cx.notify();
                    let more = this.art.fading() || this.wash.moving() || this.bar_wash.moving();
                    this.fade_pump = more;
                    more
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        })
        .detach();
    }

    // Playback

    pub fn play_tracks(&mut self, context_uri: Option<String>, tracks: Vec<Track>, index: usize, cx: &mut Context<Self>) {
        if !self.can_play(cx) {
            return;
        }
        self.player.send(Command::PlayContext { context_uri, tracks, index });
    }

    /// False (and the toast says why, with "Set up") when nothing can play
    /// yet. Browsing, search and the queue don't ask.
    pub fn can_play(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.playback {
            Playback::Ready => true,
            Playback::NeedsSetup { reason, .. } => {
                let reason = reason.clone();
                // A toast is a line, not a sentence: no full stop
                self.show_toast_with(reason.trim_end_matches('.').to_string(), ToastAction::SetUp, cx);
                false
            }
        }
    }

    pub fn send(&self, command: Command) {
        if is_queue_edit(&command) {
            self.edited_at.set(Some(std::time::Instant::now()));
        }
        self.player.send(command);
    }

    /// The song the search page's cursor is on
    fn search_pick(&self) -> SearchPick {
        let list = self.search_tracks().1;
        let uri = |i: usize| list.get(i).map(|t| t.uri.clone());
        let picked = if self.sel.is_empty() { Vec::new() } else { self.sel.indices().into_iter().filter_map(uri).collect() };
        (picked, self.sel.cursor.and_then(uri))
    }

    /// Put the search cursor back on `uri` in the list as it is now (or
    /// drop it if the song's gone), so ↩ plays what it showed
    fn keep_search_pick(&mut self, (picked, cursor): SearchPick) {
        let list = self.search_tracks().1;
        let uris: Vec<&str> = list.iter().map(|t| t.uri.as_str()).collect();
        let rows: Vec<usize> = picked.iter().filter_map(|u| crate::selection::position_of(uris.iter().copied(), Some(u))).collect();
        let cursor = crate::selection::position_of(uris.iter().copied(), cursor.as_deref());
        self.sel.restore(rows, cursor);
    }

    /// The songs a search lists: the owner's liked songs that match first
    /// (how many is the first value), then Spotify's, without repeats
    pub fn search_tracks(&self) -> (usize, Vec<Track>) {
        let words: Vec<String> = self.search.query.split_whitespace().map(str::to_lowercase).collect();
        let mut list: Vec<Track> = Vec::new();
        if let (false, Some(mine)) = (words.is_empty(), &self.search.mine) {
            list.extend(mine.iter().take(SEARCH_LIKED).cloned());
        } else if !words.is_empty() {
            let mut liked: Vec<(u8, &Track)> = self
                .library
                .liked
                .iter()
                .filter_map(|t| {
                    let also = format!("{} {}", t.artist_names(), t.album.name);
                    crate::views::pages::word_match(&words, &t.name, &also).map(|r| (r, t))
                })
                .collect();
            // Title matches before artist or album ones; newest liked first within each
            liked.sort_by_key(|(r, _)| *r);
            list.extend(liked.into_iter().take(SEARCH_LIKED).map(|(_, t)| t.clone()));
        }
        let n = list.len();
        if let Some(r) = &self.search.results {
            let rest: Vec<Track> = r.tracks.iter().filter(|t| !list.iter().any(|l| l.uri == t.uri)).take(SEARCH_TRACKS).cloned().collect();
            list.extend(rest);
        }
        (n, list)
    }

    /// The tracks the current page lists, and the context they play in
    pub fn page_tracks(&self) -> Option<(Option<String>, Vec<Track>)> {
        match (&self.route, &self.page) {
            (_, Page::Album(a)) => {
                // Album pages list tracks without their album; put it back for the player
                Some((Some(a.uri.clone()), a.tracks.clone()))
            }
            (_, Page::Playlist(p)) => Some((Some(p.uri.clone()), p.tracks.clone())),
            (_, Page::Artist(a)) => Some((Some(a.artist.uri.clone()), self.artist_tracks(a).1)),
            (Route::Search, _) => Some((None, self.search_tracks().1)).filter(|(_, t)| !t.is_empty()),
            _ => None,
        }
    }

    /// Search lists cards (albums, artists, playlists) after its songs, and
    /// j / k walks on from the last song into them; an artist page too (its
    /// liked-songs card above the songs, its albums below)
    pub fn cards_follow_rows(&self) -> bool {
        matches!(self.route, Route::Search) || matches!(self.page, Page::Artist(_))
    }

    /// A song row has the keyboard's cursor: elsewhere on the page the
    /// card cursor goes dark (pages with songs and no walk into their cards
    /// keep the keys on the songs)
    pub fn rows_hold_keys(&self) -> bool {
        self.page_track_count() > 0 && !(self.cards_follow_rows() && self.sel.cursor.is_none())
    }

    /// The card the keyboard is on, when one is
    pub fn keyed_card(&self) -> Option<crate::views::pages::CardTarget> {
        if self.rows_hold_keys() {
            return None;
        }
        self.card_cursor.and_then(|k| self.cards.get(k).cloned())
    }

    /// How many tracks `page_tracks` would give, without copying them
    pub fn page_track_count(&self) -> usize {
        match (&self.route, &self.page) {
            (_, Page::Album(a)) => a.tracks.len(),
            (_, Page::Playlist(p)) => p.tracks.len(),
            (_, Page::Artist(a)) => self.artist_tracks(a).1.len(),
            (Route::Search, _) => self.search_tracks().1.len(),
            _ => 0,
        }
    }

    pub fn play_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((context, tracks)) = self.page_tracks() {
            if index < tracks.len() {
                self.sel.single(index);
                self.area = Area::Page;
                self.play_tracks(context, tracks, index, cx);
                cx.notify();
            }
        }
    }

    /// Fire and forget: the task holds only a weak handle to the app
    pub fn push_task(&mut self, task: Task<()>) {
        task.detach();
    }
}

/// The search page's picked songs and the cursor's, by URI
type SearchPick = (Vec<String>, Option<String>);

/// The commands that leave an undo step
pub fn is_queue_edit(command: &Command) -> bool {
    matches!(
        command,
        Command::PlayNext(_)
            | Command::AddToQueue(_)
            | Command::RemoveQueuedMany(_)
            | Command::MoveQueued { .. }
            | Command::InsertQueued { .. }
            | Command::MoveQueuedMany { .. }
            | Command::ClearQueue
    )
}

/// How many liked songs the library keeps at hand
pub const LIKED_PREVIEW: usize = 500;
/// How many liked songs the first load reads (the Liked Songs cover needs four
/// distinct albums)
pub const LIKED_FIRST: usize = 24;
/// Songs listed on the search page
pub const SEARCH_TRACKS: usize = 8;
/// The owner's songs that match a search (liked ones, or with the mirror
/// anything in the library), listed before Spotify's
pub const SEARCH_LIKED: usize = 5;

impl Drop for MarkifyApp {
    fn drop(&mut self) {
        self.player.send(Command::Shutdown);
    }
}

/// The bar's two sliders
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slider {
    Progress,
    Volume,
}

/// A library sync running on its own thread
pub struct SyncRun {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// How long between background syncs
const SYNC_EVERY: Duration = Duration::from_secs(15 * 60);

impl MarkifyApp {
    /// Sync the mirror in the background (one at a time), show its
    /// progress quietly, and reload what's on screen when it lands.
    /// `MARKIFY_NO_SYNC=1` skips it on a live run. The fixture's fake
    /// library never reaches Spotify, so it syncs either way.
    pub fn start_sync(&mut self, cx: &mut Context<Self>) {
        let Some(mirror) = self.mirror.clone() else { return };
        let no_sync = std::env::var("MARKIFY_NO_SYNC").is_ok_and(|v| !v.is_empty() && v != "0");
        if self.sync.is_some() || (no_sync && matches!(self.mode, Mode::Live)) {
            return;
        }
        let crate::mirror::SyncHandle { cancel, events, thread } = (mirror.start)();
        self.sync = Some(SyncRun { cancel, thread: Some(thread) });
        // Said at once; the first page can take a moment
        self.sync_status = Some("Syncing your library".into());
        let task = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let mut progress = None;
            let mut done = None;
            loop {
                match events.try_recv() {
                    Ok(crate::mirror::SyncEvent::Progress(p)) => progress = Some(p),
                    Ok(crate::mirror::SyncEvent::Done(r)) => {
                        done = Some(r);
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        done = Some(Err("the sync stopped".into()));
                        break;
                    }
                }
            }
            let finished = this.update(cx, |this, cx| {
                if let Some(p) = &progress {
                    this.sync_status = Some(crate::mirror::status_line(p));
                    cx.notify();
                }
                match done {
                    Some(result) => {
                        this.sync_done(result, cx);
                        true
                    }
                    None => false,
                }
            });
            if finished.unwrap_or(true) {
                break;
            }
        });
        self.push_task(task);
    }

    fn sync_done(&mut self, result: Result<markify_library::SyncReport, String>, cx: &mut Context<Self>) {
        if let Some(mut run) = self.sync.take() {
            if let Some(t) = run.thread.take() {
                let _ = t.join();
            }
        }
        self.sync_status = None;
        match result {
            Ok(_) => {
                if let Some(m) = &self.mirror {
                    m.source.mark_synced();
                }
                // What's on screen now comes from the fresh mirror
                self.load_library(cx);
                if !matches!(self.route, Route::Search) {
                    self.reload_page(cx);
                }
            }
            // The mirror keeps showing what it has; the next sync resumes
            Err(e) => log::warn!("library sync: {e}"),
        }
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SYNC_EVERY).await;
            this.update(cx, |this, cx| this.start_sync(cx)).ok();
        });
        self.push_task(task);
    }

    /// Ask a running sync to stop at its next page and wait up to `wait`
    /// for it (quit). The database stays consistent either way.
    pub fn stop_sync(&mut self, wait: Duration) {
        let Some(mut run) = self.sync.take() else { return };
        run.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let Some(thread) = run.thread.take() else { return };
        let start = std::time::Instant::now();
        while !thread.is_finished() && start.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(20));
        }
        if thread.is_finished() {
            let _ = thread.join();
        } else {
            log::warn!("the library sync didn't stop within {wait:?} of quitting");
        }
    }
}
