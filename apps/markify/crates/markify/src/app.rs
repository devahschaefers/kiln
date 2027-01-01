//! The app's state: where the owner is (route and back stack), what each page
//! loaded, the player's snapshot, art, and the keyboard.

use crate::art::{self, ArtStore, Decoded};
use crate::interact::*;
use markify_macos::{NowPlaying, RemoteCommand as Remote};
use crate::selection::Selection;
use crate::views::palette::Palette;
use crate::session::{Mode, Playback, PlayerKind, Problem, Start};
use hearth::art::Cover;
use kiln_app_updates::AppUpdates;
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
    /// Search inside the owner's library only (the Library page's search)
    LibrarySearch,
    Album(String),
    Playlist(String),
    Artist(String),
    /// The owner's liked songs by an artist (the artist's URI): the artist
    /// page's "Liked songs" card opens it
    ArtistLiked(String),
    /// What playback needs before it can start
    Setup,
    /// Opened with [`MarkifyApp::open_settings`], which readies its fields
    Settings,
}

pub enum Page {
    /// Home, search and the library draw from `MarkifyApp::library`
    Static,
    Loading,
    Failed(Problem),
    Album(Rc<Album>),
    Playlist(Rc<Playlist>),
    Artist(Rc<ArtistPage>),
    /// Whose liked songs `Route::ArtistLiked` lists (the songs come from
    /// `Library::liked`)
    ArtistLiked(Rc<Artist>),
}

#[derive(Default)]
pub struct Library {
    pub user: Option<User>,
    pub playlists: Vec<Playlist>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub recent: Vec<Track>,
    /// The album, playlist or artist `recent`'s first song was played
    /// from, when known: where the bar's Resume plays it
    pub recent_context: Option<String>,
    /// What those songs were played from (the mirror's plays with their
    /// context); None without a synced mirror, when Home shows albums
    pub played: Option<Vec<crate::mirror::Played>>,
    /// Personalized playlists (one quiet section on Home)
    pub mixes: Vec<Playlist>,
    /// Liked songs, most recent first (up to LIKED_PREVIEW), and the total
    pub liked: Vec<Track>,
    pub liked_count: usize,
    /// Every liked song's URI: the bar's heart, and whether a song's menu
    /// offers to save it or to take it out
    pub liked_uris: std::collections::HashSet<String>,
    /// `liked_uris` has been read: until then a song's heart says nothing
    /// (a save then would move an already liked song to the top)
    pub liked_known: bool,
    /// Songs whose like or unlike is still on its way: another waits
    pub liking: std::collections::HashSet<String>,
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
    /// Nothing at all came back (Local Files doesn't come from Spotify)
    pub fn is_blank(&self) -> bool {
        self.playlists.len() == self.first_of_spotifys() && self.albums.is_empty() && self.artists.is_empty() && self.liked_count == 0
    }
}

/// Which of the two search pages: Search (Spotify's catalog) or Library
/// Search (the owner's library). Same field, layout and keys; different
/// answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchScope {
    Spotify,
    Library,
}

impl SearchScope {
    pub fn route(self) -> Route {
        match self {
            SearchScope::Spotify => Route::Search,
            SearchScope::Library => Route::LibrarySearch,
        }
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
    seq: u64,
    _debounce: Option<Task<()>>,
    _sub: Subscription,
}

impl SearchState {
    fn new(scope: SearchScope, placeholder: &'static str, window: &mut Window, cx: &mut Context<MarkifyApp>) -> SearchState {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let caret = hearth::caret::Caret::new(&input, cx);
        let sub = cx.subscribe_in(&input, window, move |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Focus | InputEvent::Blur) {
                this.search_state_mut(scope).focused = matches!(ev, InputEvent::Focus);
                cx.notify();
            }
            if matches!(ev, InputEvent::Change) {
                let query = state.read(cx).value().trim().to_string();
                this.search_state_mut(scope)._debounce = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    this.update(cx, |this, cx| this.run_search_in(scope, query, cx)).ok();
                }));
            }
        });
        SearchState { input, caret, results: None, loading: false, problem: None, query: String::new(), focused: false, seq: 0, _debounce: None, _sub: sub }
    }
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
    /// The owner's own music files (local_files.rs)
    pub local_songs: Option<markify_core::local_files::LocalSongs>,
    pub player: Player,
    pub now: PlayerState,
    /// What the account plays on another device ("Playing on Kitchen")
    /// The player is Spotify Connect's (the account's playback), not a
    /// local queue
    pub spotify_connect: bool,
    pub art: ArtStore,
    pub library: Library,
    pub route: Route,
    pub history: Vec<Route>,
    /// Where Back came from, for Forward (cleared by any other navigation)
    pub forward: Vec<Route>,
    /// The artist page shows ten popular songs instead of five
    pub artist_more: bool,
    /// The page on screen is the mirror's copy: Spotify couldn't be asked
    /// for a fresh one (why, for the quiet note under the header)
    pub page_stale: Option<Problem>,
    /// A drag of songs has hovered the bar's queue button since then (the
    /// panel springs open after `SPRING`)
    pub queue_spring: Option<std::time::Instant>,
    /// Songs being dragged, for the sidebar and a playlist's own rows
    pub song_drag: Option<crate::song_drag::SongDrag>,
    /// Which playlist folders are open
    pub folders: crate::folders::OpenFolders,
    /// The changes to playlists on their way
    pub writes: crate::playlist_edits::Writes,
    /// "New playlist", "Edit details" or "Delete" over the window
    pub playlist_dialog: Option<crate::views::playlist_dialog::PlaylistDialog>,
    /// The Settings page, once opened
    pub settings: Option<crate::views::settings::Settings>,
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
    /// The volume before muting, for unmuting to, and the device it was
    /// muted on (None: Markify's own speaker)
    pub unmute_to: Option<(Option<String>, f32)>,
    /// The volume last set by hand for Markify's own speaker (kept at quit)
    pub speaker_volume: Option<f32>,
    /// When queueing last started playback from nothing (until the player
    /// says a song is loaded, a second press queues instead of restarting)
    pub starting: Option<std::time::Instant>,
    /// The last song put into the mirror's plays
    pub recorded: Option<String>,
    /// When a queue edit was last sent (the player's can_undo may not
    /// say so yet)
    pub edited_at: std::cell::Cell<Option<std::time::Instant>>,
    /// While set, commands are kept here instead of sent (see
    /// [`MarkifyApp::play_pause`])
    pub held_back: std::cell::RefCell<Option<Vec<Command>>>,
    /// Queue edits sent so far (counted as the player counts them, see
    /// `PlayerState::queue_settled`)
    pub queue_sent: std::cell::Cell<u64>,
    /// A "queued" note waiting for Spotify to show the edit: its text,
    /// whether it offers undo, the edit's number, when it was made
    pub queued_note: Option<(String, bool, u64, std::time::Instant)>,
    /// The cards the page drew last frame (Home, Library, search tiles, an
    /// artist's liked songs), in order: what j/k walk when the page has no
    /// song rows
    pub cards: Vec<crate::views::pages::CardTarget>,
    /// The keyboard's card, an index into `cards`
    pub card_cursor: Option<usize>,
    /// How many of `cards` are drawn above the song rows (an artist's
    /// liked-songs card)
    pub cards_above: usize,
    /// The cursor just moved by key: its card scrolls into view once drawn
    pub card_scroll: std::rc::Rc<std::cell::Cell<bool>>,
    pub page: Page,
    page_seq: u64,
    /// Artist pages fetched lately (Back draws them at once)
    pub artist_pages: crate::prefetch::ArtistPages,
    /// Their "Fans also like"
    pub related: crate::prefetch::Related,
    /// The artist page shows all of them, not one row
    pub related_all: bool,
    /// The artist page fetched ahead of a click
    pub prefetch: crate::prefetch::Prefetch,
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
    /// Library Search: the same page, over the owner's library only
    pub lib_search: SearchState,
    /// What was picked from each search page's results (its "Recent")
    pub recents: crate::recents::RecentStore,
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
    /// A row the keyboard moved to, to scroll into view on the next frame
    /// (page_frame knows which of the page's children it is)
    pub scroll_row: Option<usize>,
    /// The same for the sidebar's list (0 is Liked Songs)
    pub sidebar_scroll_row: Option<usize>,
    /// Which of the page's track rows to build this frame (the rest are
    /// spacers), see `views::root::RowWindow`
    pub row_window: Option<crate::views::root::RowWindow>,
    /// The rows the last frame's page laid out: its route and row count, so
    /// the scroll container's child bounds can be trusted for this one
    pub rows_laid_out: Option<(Route, usize)>,
    /// The back / forward band for the page being drawn (see `page_frame`)
    /// Where the progress and volume lines were drawn (for click-to-seek)
    pub progress_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub volume_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub dev: kiln_dev::DevState,
    /// A drag preview drawn in place (the `dragpreview` shot step)
    pub dev_drag: Option<Entity<crate::views::overlays::DragPreview>>,
    /// A redraw loop runs while covers fade in
    fade_pump: bool,
    _tasks: Vec<Task<()>>,
    /// The account signed in to, until it's signed out
    pub account: Option<crate::account::Account>,
    /// Signing in, in the browser
    pub sign_in: crate::sign_in::SignInStep,
    pub sign_in_means: crate::sign_in::SignInMeans,
    /// The sign-out dialog
    pub sign_out: Option<crate::account::SignOutStep>,
    /// The thread that signs out
    pub leaving: Option<std::thread::JoinHandle<()>>,
    /// What replaces this app in its window (`account::Shell`)
    pub next: Option<crate::account::Next>,
    /// Markify's own updates (updates.rs)
    pub updates: Entity<AppUpdates>,
    /// Keys that are held down (keys.rs)
    pub held_keys: crate::keys::HeldKeys,
    /// The wait before the next sync
    next_sync: Option<Task<()>>,
}

impl MarkifyApp {
    pub fn new(start: Start, updates: Entity<AppUpdates>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::follow_updates(&updates, cx);
        let Start { mode, source, local_songs, player, playback, art: art_fetch, mirror, account, sign_in_means } = start;

        // The player's worker pings this channel on every change
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let changed = move || {
            let _ = tx.unbounded_send(());
        };
        let spotify_connect = matches!(player, PlayerKind::Connect { .. });
        let player = match player {
            PlayerKind::Local(make_backend) => Player::start(make_backend, changed),
            PlayerKind::Connect { connect, speaker, local: Some(local) } => markify_core::local_files::mixed_player::start(connect, speaker, local, changed),
            PlayerKind::Connect { connect, speaker, local: None } => markify_core::connect::player::start(connect, speaker, changed),
        };
        // On quit, stop playback and drop the engine (a Soloist process
        // must not outlive the app)
        cx.on_app_quit(|this, cx| {
            this.drop_sign_in();
            this.keep_speaker_volume();
            // Edits still on their way get their time while the rest stops
            let edits = this.send_last_edits(crate::account::EDITS_WAIT);
            // The DELETE that takes Markify's controller off the account goes
            // out first thing; the wait covers its round trip and Soloist stopping
            if !this.player.shutdown(Duration::from_secs(2)) {
                log::warn!("the player didn't stop within 2 s of quitting");
            }
            this.stop_sync(Duration::from_secs(2));
            if let Some(edits) = edits {
                edits.wait();
            }
            this.finish_leaving(Duration::from_secs(6), cx);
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

        let search = SearchState::new(SearchScope::Spotify, "Songs, albums, artists, playlists", window, cx);
        let lib_search = SearchState::new(SearchScope::Library, "Search your library", window, cx);

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut app = MarkifyApp {
            spotify_connect,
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
            local_songs,
            player,
            art: ArtStore::with_fetch(art_fetch),
            library: Library::default(),
            route: Route::Home,
            history: Vec::new(),
            forward: Vec::new(),
            artist_more: false,
            page_stale: None,
            queue_spring: None,
            song_drag: None,
            folders: crate::folders::OpenFolders::load(crate::folders::store_path()),
            writes: Default::default(),
            playlist_dialog: None,
            settings: None,
            mirror,
            sync: None,
            sync_status: None,
            sliding: None,
            seek_hover: None,
            unmute_to: None,
            speaker_volume: None,
            starting: None,
            recorded: None,
            edited_at: Default::default(),
            held_back: Default::default(),
            queue_sent: Default::default(),
            queued_note: None,
            key_anchor: Default::default(),
            cards: Vec::new(),
            card_cursor: None,
            cards_above: 0,
            card_scroll: Default::default(),
            page: Page::Static,
            page_seq: 0,
            artist_pages: Default::default(),
            related: Default::default(),
            related_all: false,
            prefetch: Default::default(),
            sel: Selection::default(),
            queue_sel: Selection::default(),
            area: Area::Page,
            toast: None,
            context_menu: None,
            palette: None,
            scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
            lib_view: crate::views::library::LibView::new(window, cx),
            search,
            lib_search,
            recents: crate::recents::RecentStore::load(crate::recents::store_path()),
            queue_open: false,
            lyrics_open: false,
            focus,
            viewport: window.viewport_size(),
            rows_start: 0,
            reveal: None,
            reveal_row: None,
            scroll_row: None,
            sidebar_scroll_row: None,
            row_window: None,
            rows_laid_out: None,
            progress_bounds: Default::default(),
            volume_bounds: Default::default(),
            dev: crate::dev::state(),
            dev_drag: None,
            fade_pump: false,
            _tasks: tasks,
            account,
            sign_in: Default::default(),
            sign_in_means,
            sign_out: None,
            leaving: None,
            next: None,
            updates,
            held_keys: crate::keys::HeldKeys::watch(window, cx),
            next_sync: None,
        };
        app.follow_local_files(cx);
        app.load_library(cx);
        app.start_sync(cx);
        app.watch_sign_in(cx);
        #[cfg(feature = "screenshots")]
        crate::dev::pump_frames(window, cx);
        app
    }

    /// Note a play in the mirror (off the main thread), then refresh Home's
    /// Recently played from it
    fn record_play(&mut self, uri: String, context: Option<String>, cx: &mut Context<Self>) {
        let Some(m) = self.mirror.as_ref().map(|m| m.source.clone()) else { return };
        // Spotify has no such list, and neither has the mirror
        if context.as_deref() == Some(markify_core::local_files::LOCAL_FILES) {
            return;
        }
        // An artist's liked songs go down as the artist (Home's Recently
        // played has no card for them)
        let context = context.map(|c| crate::views::pages::liked_context_artist(&c).unwrap_or(c));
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
        if self.now.loaded() || self.now.error.is_some() {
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
        let mut told = false;
        if self.now.error != self.told_error {
            self.told_error = self.now.error.clone();
            if let Some(e) = self.now.error.clone() {
                self.tell_playback_problem(&e, cx);
                told = true;
            }
        }
        // A "queued" note shows once Spotify has the edit; an error told
        // meanwhile replaces it
        if let Some((text, undo, edit, at)) = self.queued_note.clone() {
            if told || at.elapsed() > QUEUED_NOTE_WAIT {
                self.queued_note = None;
            } else if self.now.queue_settled >= edit {
                self.queued_note = None;
                // (Told before, the same error is no news to the check above)
                match self.now.error.clone() {
                    _ if !self.now.queue_refused => self.show_toast(text, undo, cx),
                    Some(why) => self.tell_playback_problem(&why, cx),
                    // The held song has gone out since, and the error with it
                    None => self.show_toast_with("Not added to queue".into(), ToastAction::None, cx),
                }
            }
        }
        self.update_system_now_playing(cx);
        // Repeat's wrap-around rows can't be edited, so they can't be picked
        self.queue_sel.clamp(self.now.editable);
        cx.notify();
    }

    /// The volume last set by hand for Markify's own speaker, for next time
    pub fn keep_speaker_volume(&self) {
        if let Some(v) = self.speaker_volume.filter(|_| self.spotify_connect) {
            crate::session::save_volume(&crate::session::volume_file(), v);
        }
    }

    /// Off Control Center and the media keys for good (signing out)
    pub fn clear_now_playing(&mut self) {
        self.now_playing = None;
        self.np_cover = None;
        self.np_cover_asked = None;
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
            // Only Markify's own playback: never another device's, and
            // never a start from nothing (AirPods connecting send Play)
            _ if !self.media_keys_reach() => {}
            // Nothing loaded: what space does (the queue, the cursor's row,
            // or the songs played last)
            Remote::Play | Remote::Toggle if !self.now.loaded() => self.resume(cx),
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
        let writes = self.writes.finished();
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
            let recent = source.recently_played_from();
            let mixes = source.made_for_you();
            // A few first (the cover and the count); the rest after
            let liked = source.liked_preview(LIKED_FIRST);
            let liked_uris = source.liked_uris();
            (user, synced_at, played, playlists, albums, artists, recent, mixes, liked, liked_uris)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let (user, synced_at, played, playlists, albums, artists, recent, mixes, liked, liked_uris) = task.await;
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
                // Read before a change to a playlist was through: not over
                // what shows it
                let outdated = this.writes.busy() || this.writes.finished() != writes;
                match playlists {
                    Ok(_) if outdated => {}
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
                    Ok(r) => {
                        lib.recent_context = r.first().and_then(|(_, c)| c.clone());
                        lib.recent = r.into_iter().map(|(t, _)| t).collect();
                    }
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
                // A failed read keeps the hearts as they were
                match liked_uris {
                    Ok(u) => {
                        lib.liked_uris = u;
                        lib.liked_known = true;
                    }
                    Err(e) => log::warn!("library: liked songs' URIs: {e:#}"),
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
                    if let (Some(p @ (Problem::Offline | Problem::RateLimited(_) | Problem::SignedOut)), Some(at)) = (me_problem, synced_at) {
                        log::info!("library: showing the mirror ({})", p.title());
                        lib.problem = Some(p);
                        lib.cached_since = Some(at);
                    }
                }
                lib.loaded = true;
                this.list_local_files();
                let lib = &mut this.library;
                let retry = lib.problem.as_ref().and_then(Problem::retry_in);
                if outdated {
                    this.reread(cx);
                }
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
        // The queue's drawer too: what goes somewhere shows the page
        if self.queue_drawer() {
            self.queue_open = false;
            self.area = Area::Page;
            cx.notify();
        }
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
        // Songs moved with ⌥↑↓ a moment ago: sent before the page goes
        self.send_move(cx);
        self.sel.clear();
        self.artist_more = false;
        self.related_all = false;
        self.page_stale = None;
        self.card_cursor = None;
        // A dwell started on the page we're leaving must not fire: the link
        // under the pointer is gone, and removal sends no hover-off
        self.prefetch.focus(None);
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
            ArtistLiked(Artist),
        }
        // An artist page fetched lately draws at once; one being fetched
        // ahead (the pointer rested on its link) is waited for, not asked
        // for again
        if let Route::Artist(uri) = &self.route {
            if let Some(page) = self.artist_pages.get(uri, std::time::Instant::now()) {
                log::debug!("[page] {uri}: fetched lately");
                self.show_artist(page, cx);
                return;
            }
            if self.prefetch.in_flight() == Some(uri.as_str()) {
                log::debug!("[page] {uri}: waiting for its prefetch");
                self.page = Page::Loading;
                self.prefetch.adopt = Some(seq);
                cx.notify();
                return;
            }
        }
        // The liked songs' artist is often at hand (their page was just
        // open, or they're followed): no load
        if let Route::ArtistLiked(uri) = &self.route {
            let known = match &self.page {
                Page::Artist(a) if &a.artist.uri == uri => Some(a.artist.clone()),
                Page::ArtistLiked(a) if &a.uri == uri => Some((**a).clone()),
                _ => self.library.artists.iter().find(|a| &a.uri == uri).cloned(),
            }
            .or_else(|| self.artist_pages.get(uri, std::time::Instant::now()).map(|p| p.artist.clone()));
            if let Some(a) = known {
                self.page = Page::ArtistLiked(Rc::new(a));
                // ⌘J's song, as a loaded page applies it
                self.apply_reveal();
                cx.notify();
                return;
            }
        }
        let load: Option<Task<anyhow::Result<Loaded>>> = match self.route.clone() {
            Route::Home | Route::Search | Route::LibrarySearch | Route::Library(_) | Route::Setup | Route::Settings => None,
            Route::Album(uri) => Some(cx.background_executor().spawn(async move { source.album(&uri).map(Loaded::Album) })),
            // One Spotify hasn't named yet: what's shown of it is all there is
            Route::Playlist(uri) if crate::playlist_edits::being_made(&uri) => {
                self.page = self.library.playlists.iter().find(|p| p.uri == uri).map_or(Page::Static, |p| Page::Playlist(Rc::new(p.clone())));
                cx.notify();
                return;
            }
            Route::Playlist(uri) => {
                let stored = self.stored_playlists();
                // Not for ever, when Spotify has just left a change unanswered
                let end = self.writes.unsure.then(|| std::time::Instant::now() + crate::playlist_edits::REREAD_WAIT);
                Some(cx.background_executor().spawn(async move {
                    match markify_core::deadline::until(end, || source.playlist(&uri)) {
                        Ok(p) => Ok(Loaded::Playlist(p)),
                        // Spotify failed too: what the mirror has beats an error page
                        Err(e) => match stored(&uri) {
                            Some(p) => {
                                log::warn!("page: {e:#}; showing the mirror's copy");
                                Ok(Loaded::StalePlaylist(p, Problem::classify(&e)))
                            }
                            None => Err(e),
                        },
                    }
                }))
            }
            Route::Artist(uri) => {
                log::debug!("[page] {uri}: loading");
                Some(cx.background_executor().spawn(async move { source.artist(&uri).map(Loaded::Artist) }))
            }
            Route::ArtistLiked(uri) => Some(cx.background_executor().spawn(async move { source.artist(&uri).map(|p| Loaded::ArtistLiked(p.artist)) })),
        };
        match load {
            None => self.page = Page::Static,
            Some(task) => {
                self.page = Page::Loading;
                let playlist = match &self.route {
                    Route::Playlist(uri) => uri.clone(),
                    _ => String::new(),
                };
                let writes = self.writes.on(&playlist);
                self._tasks.push(cx.spawn(async move |this, cx| {
                    let result = task.await;
                    this.update(cx, |this, cx| {
                        if this.page_seq != seq {
                            return;
                        }
                        // Read around a change to this playlist: read it
                        // again once that's through
                        let now = this.writes.on(&playlist);
                        if now.0 || now != writes {
                            this.reread(cx);
                            return;
                        }
                        if let Ok(loaded) = &result {
                            let visit = match loaded {
                                Loaded::Album(a) => Some((Route::Album(a.uri.clone()), a.name.clone(), "Album", a.art.clone())),
                                Loaded::Playlist(p) | Loaded::StalePlaylist(p, _) => {
                                    Some((Route::Playlist(p.uri.clone()), p.name.clone(), "Playlist", p.art.clone()))
                                }
                                Loaded::Artist(a) => {
                                    Some((Route::Artist(a.artist.uri.clone()), a.artist.name.clone(), "Artist", a.artist.art.clone()))
                                }
                                // ⌘K's Recent lists the artist's own page, not this one
                                Loaded::ArtistLiked(_) => None,
                            };
                            if let Some((route, title, kind, art)) = visit {
                                this.visit(route, title, kind, art);
                            }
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
                            Ok(Loaded::Artist(a)) => {
                                let a = Rc::new(a);
                                this.artist_pages.put(a.clone(), std::time::Instant::now());
                                this.load_related(a.artist.uri.clone(), cx);
                                Page::Artist(a)
                            }
                            Ok(Loaded::ArtistLiked(a)) => Page::ArtistLiked(Rc::new(a)),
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

    /// ⌘K's Recent: a page just opened goes first
    fn visit(&mut self, route: Route, title: String, kind: &'static str, art: Art) {
        self.visited.retain(|v| v.0 != route);
        self.visited.insert(0, (route, title, kind, art));
        self.visited.truncate(8);
    }

    /// An artist page that's at hand, on screen now
    fn show_artist(&mut self, page: Rc<ArtistPage>, cx: &mut Context<Self>) {
        let a = &page.artist;
        self.visit(Route::Artist(a.uri.clone()), a.name.clone(), "Artist", a.art.clone());
        self.load_related(a.uri.clone(), cx);
        self.page = Page::Artist(page);
        self.apply_reveal();
        cx.notify();
    }

    /// "Fans also like", once the artist's page is up. It fails quietly:
    /// the page has no such shelf then.
    fn load_related(&mut self, uri: String, cx: &mut Context<Self>) {
        if !self.related.may_start(&uri) {
            return;
        }
        let source = self.source.clone();
        let task = cx.background_executor().spawn({
            let uri = uri.clone();
            async move { source.related_artists(&uri) }
        });
        cx.spawn(async move |this, cx| {
            let found = task.await.inspect_err(|e| log::warn!("[page] {uri}: related artists: {e:#}")).ok();
            this.update(cx, |this, cx| {
                this.related.finished(&uri, found);
                if this.route == Route::Artist(uri) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The pointer moved onto (`on`) or off an artist's name or card: their
    /// page is fetched if it rests there (see `prefetch`)
    pub fn artist_hover(&mut self, uri: &str, on: bool, cx: &mut Context<Self>) {
        if self.prefetch.hover(uri, on) {
            self.dwell(uri.to_string(), cx);
        }
    }

    /// The keyboard's card moved: an artist's page is fetched if it rests there
    pub fn card_focused(&mut self, cx: &mut Context<Self>) {
        let artist = match self.card_cursor.and_then(|k| self.cards.get(k)) {
            Some(crate::views::pages::CardTarget::Page(Route::Artist(uri))) => Some(uri.clone()),
            _ => None,
        };
        if self.prefetch.focus(artist.as_deref()) {
            if let Some(uri) = artist {
                self.dwell(uri, cx);
            }
        }
    }

    fn dwell(&mut self, uri: String, cx: &mut Context<Self>) {
        if self.route == Route::Artist(uri.clone()) || self.artist_pages.get(&uri, std::time::Instant::now()).is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::prefetch::DWELL).await;
            this.update(cx, |this, cx| this.start_prefetch(uri, cx)).ok();
        })
        .detach();
    }

    fn start_prefetch(&mut self, uri: String, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        if self.route == Route::Artist(uri.clone()) || self.artist_pages.get(&uri, now).is_some() || !self.prefetch.may_start(&uri, now) {
            return;
        }
        log::debug!("[prefetch] {uri}: fetching");
        let source = self.source.clone();
        let task = cx.background_executor().spawn({
            let uri = uri.clone();
            async move { source.artist(&uri) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| this.prefetched(uri, result, cx)).ok();
        })
        .detach();
    }

    fn prefetched(&mut self, uri: String, result: anyhow::Result<ArtistPage>, cx: &mut Context<Self>) {
        self.prefetch.finished();
        // The page opened while this ran, and still waits for it
        let adopted = self.prefetch.adopt.take().is_some_and(|seq| seq == self.page_seq && self.route == Route::Artist(uri.clone()));
        match result {
            Ok(page) => {
                let page = Rc::new(page);
                self.artist_pages.put(page.clone(), std::time::Instant::now());
                self.warm_covers(&page);
                log::debug!("[prefetch] {uri}: ready{}", if adopted { ", showing it" } else { "" });
                if adopted {
                    self.show_artist(page, cx);
                }
            }
            Err(e) => {
                log::debug!("[prefetch] {uri}: {e:#}");
                // The page's own load, with its error page if it fails too
                if adopted {
                    self.open_route(cx);
                }
            }
        }
    }

    /// Ask for the covers an artist page shows first (its picture, the
    /// first songs', the first row of releases), so they're decoded by the
    /// time it opens
    fn warm_covers(&self, page: &ArtistPage) {
        let Some(fetch) = self.art.fetch.clone() else { return };
        let (columns, card) = self.card_art();
        let first: Vec<(&Art, f32)> = std::iter::once((&page.artist.art, crate::views::pages::HEADER))
            .chain(page.top_tracks.iter().take(5).map(|t| (&t.album.art, hearth::theme::ROW_ART)))
            .chain(page.albums.iter().chain(&page.singles).take(columns).map(|a| (&a.art, card)))
            .collect();
        for (art, size) in first {
            if matches!(art, Art::Urls(_)) {
                fetch(art, art::bucket(size), Box::new(|_| {}));
            }
        }
    }

    /// Search Spotify's catalog (the Search page)
    pub fn run_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.run_search_in(SearchScope::Spotify, query, cx);
    }

    /// Search the owner's library (Library Search)
    pub fn run_library_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.run_search_in(SearchScope::Library, query, cx);
    }

    pub fn search_state(&self, scope: SearchScope) -> &SearchState {
        match scope {
            SearchScope::Spotify => &self.search,
            SearchScope::Library => &self.lib_search,
        }
    }

    pub fn search_state_mut(&mut self, scope: SearchScope) -> &mut SearchState {
        match scope {
            SearchScope::Spotify => &mut self.search,
            SearchScope::Library => &mut self.lib_search,
        }
    }

    /// The search page on screen, if one is
    pub fn search_scope(&self) -> Option<SearchScope> {
        match self.route {
            Route::Search => Some(SearchScope::Spotify),
            Route::LibrarySearch => Some(SearchScope::Library),
            _ => None,
        }
    }

    pub fn run_search_in(&mut self, scope: SearchScope, query: String, cx: &mut Context<Self>) {
        let on_screen = self.search_scope() == Some(scope);
        let st = self.search_state_mut(scope);
        st.seq += 1;
        let seq = st.seq;
        st.query = query.clone();
        if query.is_empty() {
            st.results = None;
            st.loading = false;
            st.problem = None;
            // The cards under a cursor give way to the recents
            if on_screen {
                self.card_cursor = None;
            }
            cx.notify();
            return;
        }
        // A cursor on the last query's songs would point at different ones
        if on_screen {
            self.sel.clear();
            self.card_cursor = None;
        }
        // The library without a synced mirror: what's in memory, at once
        let mirror = self.mirror.as_ref().map(|m| m.source.clone()).filter(|m| m.is_ready());
        if scope == SearchScope::Library && mirror.is_none() {
            let r = self.with_local_matches(&query, local_library_search(&self.library, &query));
            let st = self.search_state_mut(scope);
            st.results = Some(Rc::new(r));
            st.loading = false;
            st.problem = None;
            cx.notify();
            return;
        }
        self.search_state_mut(scope).loading = true;
        let source = self.source.clone();
        let task = cx.background_executor().spawn(async move { search_job(scope, &query, &*source, mirror.as_deref()) });
        self.push_task(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.search_state(scope).seq != seq {
                    return;
                }
                let at = this.search_pick(scope);
                // Library Search before the mirror's first sync (or without
                // one): the library already in memory
                let result = result.map(|r| match r {
                    None if scope == SearchScope::Library => Some(local_library_search(&this.library, &this.lib_search.query)),
                    r => r,
                });
                let result = result.map(|r| match r {
                    Some(r) if scope == SearchScope::Library => Some(this.with_local_matches(&this.lib_search.query, r)),
                    r => r,
                });
                let st = this.search_state_mut(scope);
                st.loading = false;
                match result {
                    Ok(r) => {
                        st.results = Some(Rc::new(r.unwrap_or_default()));
                        st.problem = None;
                    }
                    Err(e) => {
                        log::warn!("search: {e:#}");
                        st.problem = Some(Problem::classify(&e));
                        // The last query's songs don't belong under this one
                        st.results = None;
                    }
                }
                // The list grew or reordered under the cursor: keep it on its song
                this.keep_search_pick(scope, at);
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
            // together once they're all here (art::compose_mosaic)
            let mosaic = match (&art, fetch.as_ref()) {
                (Art::Mosaic(urls), Some(fetch)) => Some(art::compose_mosaic(fetch.clone(), urls.clone(), px)),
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
                    let rgba = match (pending, mosaic) {
                        (Some((Some(now), _)), _) => Some(art::fitted(&now, px)),
                        (Some((None, later)), _) => later.await.ok().flatten().map(|img| art::fitted(&img, px)),
                        (None, Some(mosaic)) => mosaic.await,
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
        if !self.can_play_song(tracks.get(index), cx) {
            return;
        }
        self.send(Command::PlayContext { context_uri, tracks, index });
    }

    /// False (and the toast says why, with "Set up") when nothing can play
    /// yet. Browsing, search and the queue don't ask.
    pub fn can_play(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.playback {
            Playback::Ready => true,
            // Another device plays: commands go there
            Playback::NeedsSetup { .. } if self.playing_elsewhere().is_some() => true,
            Playback::NeedsSetup { reason, .. } => {
                let reason = reason.clone();
                // A toast is a line, not a sentence: no full stop
                self.show_toast_with(reason.trim_end_matches('.').to_string(), ToastAction::SetUp, cx);
                false
            }
        }
    }

    pub fn send(&self, command: Command) {
        if let Some(held) = self.held_back.borrow_mut().as_mut() {
            held.push(command);
            return;
        }
        if is_queue_edit(&command) {
            self.edited_at.set(Some(std::time::Instant::now()));
            self.queue_sent.set(self.queue_sent.get() + 1);
        }
        self.player.send(command);
    }

    /// The song the search page's cursor is on (none when `scope`'s page
    /// isn't the one on screen: the cursor is another page's)
    fn search_pick(&self, scope: SearchScope) -> SearchPick {
        if self.search_scope() != Some(scope) {
            return (Vec::new(), None);
        }
        let list = self.search_tracks();
        let uri = |i: usize| list.get(i).map(|t| t.uri.clone());
        let picked = if self.sel.is_empty() { Vec::new() } else { self.sel.indices().into_iter().filter_map(uri).collect() };
        (picked, self.sel.cursor.and_then(uri))
    }

    /// Put the search cursor back on `uri` in the list as it is now (or
    /// drop it if the song's gone), so ↩ plays what it showed
    fn keep_search_pick(&mut self, scope: SearchScope, (picked, cursor): SearchPick) {
        if self.search_scope() != Some(scope) {
            return;
        }
        let list = self.search_tracks();
        let uris: Vec<&str> = list.iter().map(|t| t.uri.as_str()).collect();
        let rows: Vec<usize> = picked.iter().filter_map(|u| crate::selection::position_of(uris.iter().copied(), Some(u))).collect();
        let cursor = crate::selection::position_of(uris.iter().copied(), cursor.as_deref());
        self.sel.restore(rows, cursor);
    }

    /// The songs the search page on screen lists
    pub fn search_tracks(&self) -> Vec<Track> {
        let Some(scope) = self.search_scope() else { return Vec::new() };
        let limit = match scope {
            SearchScope::Spotify => SEARCH_TRACKS,
            SearchScope::Library => LIB_SEARCH_SONGS,
        };
        self.search_state(scope).results.as_ref().map(|r| r.tracks.iter().take(limit).cloned().collect()).unwrap_or_default()
    }

    /// The playlist on screen
    pub fn page_playlist(&self) -> Option<&Playlist> {
        match &self.page {
            Page::Playlist(p) => Some(p),
            _ => None,
        }
    }

    /// The tracks the current page lists, and the context they play in
    pub fn page_tracks(&self) -> Option<(Option<String>, Vec<Track>)> {
        match (&self.route, &self.page) {
            (_, Page::Album(a)) => {
                // Album pages list tracks without their album; put it back for the player
                Some((Some(a.uri.clone()), a.tracks.clone()))
            }
            (_, Page::Playlist(p)) => Some((Some(p.uri.clone()), p.tracks.clone())),
            (_, Page::Artist(a)) => Some((Some(a.artist.uri.clone()), self.artist_tracks(a))),
            (_, Page::ArtistLiked(a)) => Some(crate::interact::artist_liked_play(&self.library.liked, &a.uri)),
            (Route::Search | Route::LibrarySearch, _) => Some((None, self.search_tracks())).filter(|(_, t)| !t.is_empty()),
            _ => None,
        }
    }

    /// Search lists cards (albums, artists, playlists) after its songs, and
    /// j / k walks on from the last song into them; an artist page too (its
    /// liked-songs card above the songs, its albums below)
    pub fn cards_follow_rows(&self) -> bool {
        self.search_scope().is_some() || matches!(self.page, Page::Artist(_))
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
            (_, Page::Artist(a)) => self.artist_tracks(a).len(),
            (_, Page::ArtistLiked(a)) => crate::views::pages::liked_by(&self.library.liked, &a.uri).len(),
            (Route::Search | Route::LibrarySearch, _) => self.search_tracks().len(),
            _ => 0,
        }
    }

    pub fn play_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((context, tracks)) = self.page_tracks() {
            if index < tracks.len() {
                if tracks[index].playable {
                    self.note_search_pick(&tracks[index].uri, cx);
                }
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
    command.is_queue_edit()
}

/// How long a "queued" note waits for Spotify before it's dropped
pub const QUEUED_NOTE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How many liked songs the library keeps at hand
pub const LIKED_PREVIEW: usize = 500;
/// How many liked songs the first load reads (the Liked Songs cover needs four
/// distinct albums)
pub const LIKED_FIRST: usize = 24;
/// Songs listed on the search page
pub const SEARCH_TRACKS: usize = 8;
/// Songs Library Search lists (as many as Search, so its cards show
/// without scrolling)
pub const LIB_SEARCH_SONGS: usize = SEARCH_TRACKS;
/// Albums, artists and playlists Library Search lists (each)
pub const LIB_SEARCH_CARDS: usize = 12;

/// What a search asks, off the main thread. Search asks Spotify's catalog
/// alone (never the mirror); Library Search asks the mirror alone (never
/// Spotify), and None means the mirror couldn't answer.
pub fn search_job(
    scope: SearchScope,
    query: &str,
    source: &dyn Source,
    mirror: Option<&crate::mirror::MirrorSource>,
) -> anyhow::Result<Option<SearchResults>> {
    match scope {
        SearchScope::Spotify => source.search(query).map(Some),
        SearchScope::Library => Ok(mirror.and_then(|m| m.search_library(query, LIB_SEARCH_SONGS, LIB_SEARCH_CARDS))),
    }
}

/// Library Search before the mirror has synced (and in fixture runs): the
/// library in memory. Every query word starts a word of the name (or of
/// the artists, album or owner); name matches first. Songs are the liked
/// ones held (the newest `LIKED_PREVIEW`).
pub fn local_library_search(lib: &Library, query: &str) -> SearchResults {
    let words = crate::views::pages::query_words(query);
    let mut out = SearchResults { query: query.to_string(), ..Default::default() };
    if words.is_empty() {
        return out;
    }
    fn ranked<'a, T: Clone + 'a>(items: impl Iterator<Item = &'a T>, limit: usize, key: impl Fn(&T) -> Option<u8>) -> Vec<T> {
        let mut hits: Vec<(u8, &T)> = items.filter_map(|t| key(t).map(|r| (r, t))).collect();
        // Stable: within a rank, the library's own order
        hits.sort_by_key(|(r, _)| *r);
        hits.into_iter().take(limit).map(|(_, t)| t.clone()).collect()
    }
    let hit = |name: &str, also: &str| crate::views::pages::word_match(&words, name, also);
    out.tracks = ranked(lib.liked.iter(), LIB_SEARCH_SONGS, |t| hit(&t.name, &format!("{} {}", t.artist_names(), t.album.name)));
    out.albums = ranked(lib.albums.iter(), LIB_SEARCH_CARDS, |a| hit(&a.name, &a.artist_names()));
    out.artists = ranked(lib.artists.iter(), LIB_SEARCH_CARDS, |a| hit(&a.name, ""));
    let liked = Playlist {
        uri: LIKED_SONGS.into(),
        name: "Liked Songs".into(),
        owner: "You".into(),
        track_count: lib.liked_count as u32,
        ..Default::default()
    };
    out.playlists = ranked(std::iter::once(&liked).chain(lib.playlists.iter()), LIB_SEARCH_CARDS, |p| hit(&p.name, &p.owner));
    out
}

impl Drop for MarkifyApp {
    fn drop(&mut self) {
        self.drop_sign_in();
        self.player.send(Command::Shutdown);
        // Its window closed: this goes before the quit is heard of
        if let Some(edits) = self.send_last_edits(crate::account::EDITS_WAIT) {
            edits.wait();
        }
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
    /// Changes to playlists finished before it began
    writes: u64,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// How long between background syncs
const SYNC_EVERY: Duration = Duration::from_secs(15 * 60);
/// And after one that a change to a playlist overtook
const SYNC_AGAIN: Duration = Duration::from_secs(2);
/// And after one that failed while it isn't known whether a change landed
const SYNC_UNSURE: Duration = Duration::from_secs(30);

impl MarkifyApp {
    /// Sync the mirror in the background (one at a time), show its
    /// progress quietly, and reload what's on screen when it lands.
    /// `MARKIFY_NO_SYNC=1` skips it on a live run. The fixture's fake
    /// library never reaches Spotify, so it syncs either way.
    pub fn start_sync(&mut self, cx: &mut Context<Self>) {
        let Some(mirror) = self.mirror.clone() else { return };
        let no_sync = kiln_core::env::flag("MARKIFY_NO_SYNC");
        // (Nor behind a sign-out)
        if self.sync.is_some() || self.is_leaving() || (no_sync && matches!(self.mode, Mode::Live)) {
            return;
        }
        let crate::mirror::SyncHandle { cancel, events, thread } = (mirror.start)();
        self.sync = Some(SyncRun::new((cancel, thread), self.writes.finished()));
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
        if self.is_leaving() {
            return;
        }
        let mut outdated = false;
        if let Some(mut run) = self.sync.take() {
            if let Some(t) = run.thread.take() {
                let _ = t.join();
            }
            outdated = run.writes != self.writes.finished();
        }
        self.sync_status = None;
        match result {
            // It may have read a playlist before it was changed and stored
            // that: sync again before showing it
            Ok(_) if outdated => log::info!("library sync: playlists changed meanwhile; syncing again"),
            Ok(_) => {
                self.writes.unsure = false;
                if let Some(m) = &self.mirror {
                    m.source.mark_synced();
                }
                // What's on screen now comes from the fresh mirror
                self.load_library(cx);
                if self.search_scope().is_none() {
                    self.reload_page(cx);
                }
                // Library Search answers from the fresh mirror
                if !self.lib_search.query.is_empty() {
                    let q = self.lib_search.query.clone();
                    self.run_library_search(q, cx);
                }
            }
            // The mirror keeps showing what it has; the next sync resumes
            Err(e) => log::warn!("library sync: {e}"),
        }
        cx.notify();
        let wait = match (outdated, self.writes.unsure) {
            (true, _) => SYNC_AGAIN,
            (_, true) => SYNC_UNSURE,
            _ => SYNC_EVERY,
        };
        self.next_sync = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| this.start_sync(cx)).ok();
        }));
    }

    /// Ask a running sync to stop at its next page and wait up to `wait`
    /// for it (quit). The database stays consistent either way.
    pub fn stop_sync(&mut self, wait: Duration) {
        let Some(mut run) = self.sync.take() else { return };
        run.cancel();
        if run.join(wait) == SyncStop::StillRunning {
            log::warn!("the library sync didn't stop within {wait:?} of quitting");
        }
    }
}

/// How waiting for a cancelled sync ended
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStop {
    Stopped,
    StillRunning,
}

impl SyncRun {
    /// `writes`: the changes to playlists finished when it began
    pub fn new(handle: (Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<()>), writes: u64) -> SyncRun {
        SyncRun { writes, cancel: handle.0, thread: Some(handle.1) }
    }

    /// Stop at the next page
    pub fn cancel(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Wait up to `wait` for its thread to end
    pub fn join(&mut self, wait: Duration) -> SyncStop {
        let Some(thread) = self.thread.take() else { return SyncStop::Stopped };
        let start = std::time::Instant::now();
        while !thread.is_finished() && start.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !thread.is_finished() {
            return SyncStop::StillRunning;
        }
        let _ = thread.join();
        SyncStop::Stopped
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui_kit's `test` macro would stand in for `#[test]`
    use super::{local_library_search, search_job, Library, SearchScope, LIB_SEARCH_SONGS};
    use crate::mirror::MirrorSource;
    use markify_core::*;
    use std::sync::Arc;
    use markify_library::fake::{synthetic, FakeClient, FakeSpotify, SyntheticSpec};
    use std::collections::HashSet;
    use std::sync::Mutex;

    /// Spotify's catalog: one song of its own, and a note of every query
    #[derive(Default)]
    struct Catalog {
        asked: Mutex<Vec<String>>,
    }

    impl Catalog {
        fn song() -> Track {
            Track {
                uri: "spotify:track:catalog".into(),
                name: "From the catalog".into(),
                artists: Vec::new(),
                album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None, artists: Vec::new() },
                duration_ms: 0,
                explicit: false,
                track_number: 1,
                disc_number: 1,
                playable: true,
            }
        }
    }

    impl Source for Catalog {
        fn me(&self) -> anyhow::Result<User> {
            Ok(User::default())
        }
        fn playlists(&self) -> anyhow::Result<Vec<Playlist>> {
            anyhow::bail!("live playlists")
        }
        fn saved_albums(&self) -> anyhow::Result<Vec<Album>> {
            anyhow::bail!("live saved albums")
        }
        fn followed_artists(&self) -> anyhow::Result<Vec<Artist>> {
            anyhow::bail!("live artists")
        }
        fn recently_played(&self) -> anyhow::Result<Vec<Track>> {
            anyhow::bail!("live recent")
        }
        fn playlist(&self, uri: &str) -> anyhow::Result<Playlist> {
            anyhow::bail!("live playlist {uri}")
        }
        fn album(&self, uri: &str) -> anyhow::Result<Album> {
            anyhow::bail!("live album {uri}")
        }
        fn artist(&self, uri: &str) -> anyhow::Result<ArtistPage> {
            anyhow::bail!("live artist {uri}")
        }
        fn search(&self, q: &str) -> anyhow::Result<SearchResults> {
            self.asked.lock().unwrap().push(q.to_string());
            Ok(SearchResults { query: q.into(), tracks: vec![Catalog::song()], ..Default::default() })
        }
    }

    /// A synced mirror over `catalog`, as a live run has it
    fn mirror(dir: &std::path::Path, catalog: Arc<Catalog>) -> MirrorSource {
        let path = dir.join("library.sqlite3");
        let api = FakeSpotify::new(synthetic(&SyntheticSpec {
            tracks: 400,
            playlists: 12,
            saved_albums: 10,
            followed_artists: 10,
            plays: 40,
            ..Default::default()
        }));
        let ui = MirrorSource::open(&path, catalog).unwrap();
        let mut writer = markify_library::Library::open(&path).unwrap();
        writer.sync_typed(&FakeClient(&api), &markify_library::SyncOptions::default(), &mut |_| {}).unwrap();
        ui.mark_synced();
        ui
    }

    /// Words that find plenty in the mirror: the first word of liked songs,
    /// saved albums and followed artists
    fn queries(m: &MirrorSource) -> Vec<String> {
        let first = |s: &str| s.split_whitespace().next().unwrap_or_default().to_string();
        let mut q: Vec<String> = Vec::new();
        q.extend(m.playlist(LIKED_SONGS).unwrap().tracks.iter().take(5).map(|t| first(&t.name)));
        q.extend(m.saved_albums().unwrap().iter().take(3).map(|a| first(&a.name)));
        q.extend(m.followed_artists().unwrap().iter().take(3).map(|a| first(&a.name)));
        q.retain(|w| w.chars().count() >= 3);
        q.dedup();
        q
    }

    #[test]
    fn search_asks_spotify_and_never_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Arc::new(Catalog::default());
        let m = mirror(dir.path(), catalog.clone());
        for q in queries(&m) {
            // The mirror has songs that match; the catalog's page lists none of them
            assert!(!m.search_library(&q, 50, 0).unwrap().tracks.is_empty(), "{q}");
            let r = search_job(SearchScope::Spotify, &q, &m, Some(&m)).unwrap().unwrap();
            assert_eq!(r.tracks, vec![Catalog::song()], "{q}");
            assert!(r.albums.is_empty() && r.artists.is_empty() && r.playlists.is_empty());
        }
        assert!(!catalog.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn library_search_asks_the_library_and_never_spotify() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Arc::new(Catalog::default());
        let m = mirror(dir.path(), catalog.clone());
        // What the owner has
        let mut songs: HashSet<String> = HashSet::new();
        songs.extend(m.playlist(LIKED_SONGS).unwrap().tracks.into_iter().map(|t| t.uri));
        let playlists: Vec<Playlist> = m.playlists().unwrap();
        for p in &playlists {
            songs.extend(m.playlist(&p.uri).unwrap().tracks.into_iter().map(|t| t.uri));
        }
        let albums: Vec<Album> = m.saved_albums().unwrap();
        for a in &albums {
            songs.extend(m.album(&a.uri).unwrap().tracks.into_iter().map(|t| t.uri));
        }
        let album_uris: HashSet<String> = albums.into_iter().map(|a| a.uri).collect();
        let artist_uris: HashSet<String> = m.followed_artists().unwrap().into_iter().map(|a| a.uri).collect();
        let mut playlist_uris: HashSet<String> = playlists.into_iter().map(|p| p.uri).collect();
        playlist_uris.insert(LIKED_SONGS.into());

        let mut found = 0;
        for q in queries(&m) {
            let r = search_job(SearchScope::Library, &q, &m, Some(&m)).unwrap().expect("a synced mirror answers");
            found += r.tracks.len() + r.albums.len() + r.artists.len() + r.playlists.len();
            assert!(r.tracks.iter().all(|t| songs.contains(&t.uri)), "{q}: a song not in the library");
            assert!(r.tracks.len() <= LIB_SEARCH_SONGS);
            assert!(r.albums.iter().all(|a| album_uris.contains(&a.uri)), "{q}: an unsaved album");
            assert!(r.artists.iter().all(|a| artist_uris.contains(&a.uri)), "{q}: an unfollowed artist");
            assert!(r.playlists.iter().all(|p| playlist_uris.contains(&p.uri)), "{q}: a playlist outside the library");
        }
        assert!(found > 0);
        assert!(catalog.asked.lock().unwrap().is_empty(), "Library Search went to Spotify");
        // An empty query asks nothing
        assert!(search_job(SearchScope::Library, " ", &m, Some(&m)).unwrap().is_none());
    }

    #[test]
    fn library_search_without_a_mirror_searches_the_library_in_memory() {
        let artist = |name: &str| Artist { uri: format!("spotify:artist:{name}"), name: name.into(), ..Default::default() };
        let song = |name: &str, by: &str, album: &str| Track {
            uri: format!("spotify:track:{name}"),
            name: name.into(),
            artists: vec![ArtistRef { uri: format!("spotify:artist:{by}"), name: by.into() }],
            album: AlbumRef { uri: format!("spotify:album:{album}"), name: album.into(), art: Art::None, artists: Vec::new() },
            duration_ms: 0,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        };
        let lib = Library {
            liked: vec![song("Harbor Lights", "Quiet", "Night"), song("Lullaby", "Harbor Band", "Songs"), song("Wings", "Birds", "Sky")],
            liked_count: 3,
            albums: vec![Album { uri: "spotify:album:a".into(), name: "Harbor".into(), ..Default::default() }],
            artists: vec![artist("Harbor Band"), artist("Birds")],
            playlists: vec![Playlist { uri: "spotify:playlist:p".into(), name: "Evening".into(), owner: "Harbor Fan".into(), ..Default::default() }],
            loaded: true,
            ..Default::default()
        };
        let r = local_library_search(&lib, "harb");
        let names = |v: Vec<&str>| v.into_iter().map(String::from).collect::<Vec<_>>();
        // Title matches first, then songs matched through their artist
        assert_eq!(r.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>(), names(vec!["Harbor Lights", "Lullaby"]));
        assert_eq!(r.albums.len(), 1);
        assert_eq!(r.artists.iter().map(|a| a.name.clone()).collect::<Vec<_>>(), names(vec!["Harbor Band"]));
        assert_eq!(r.playlists.iter().map(|p| p.uri.clone()).collect::<Vec<_>>(), names(vec!["spotify:playlist:p"]), "through its owner");
        let r = local_library_search(&lib, "liked");
        assert_eq!(r.playlists[0].uri, LIKED_SONGS);
        assert_eq!(r.playlists[0].track_count, 3);
        assert!(local_library_search(&lib, "zzz").is_empty());
        assert!(local_library_search(&lib, "  ").is_empty());
    }
}
