//! Doing things with what's on screen: play now / play next / add to queue
//! for rows, selections and whole collections, the quiet confirmation with
//! undo, right-click menus, drag and drop, and the queue panel's edits.

use crate::app::*;
use crate::links::artist_route;
use crate::views::pages::{liked_by, liked_context, liked_context_artist, CardTarget};
use gpui_kit::*;
use markify_core::local_files::{is_local, LOCAL_FILES};
use markify_core::player::{Command, Rename};
use markify_core::*;
use std::rc::Rc;
use std::time::Duration;

/// Which list the keyboard is working in
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Area {
    #[default]
    Page,
    Queue,
}

/// Where `key` is now in a list that may have moved on: moved to Kiln's
/// shared `kiln-core` crate (`kiln_core::selection::nearest`)
pub(crate) use kiln_core::selection::nearest;

/// The picked queue rows an edit can reach (repeat's wrap-around rows,
/// at `editable` and past, can only be played), so the toast counts true
pub(crate) fn editable_rows(picked: Vec<usize>, editable: usize) -> Vec<usize> {
    picked.into_iter().filter(|&i| i < editable).collect()
}

/// Spotify's songs, or when it fails the ones the mirror stored (if any)
pub(crate) fn or_stored<T>(fresh: anyhow::Result<Vec<T>>, stored: impl FnOnce() -> Option<Vec<T>>) -> anyhow::Result<Vec<T>> {
    match fresh {
        Ok(v) => Ok(v),
        Err(e) => stored().filter(|v| !v.is_empty()).ok_or(e),
    }
}

/// Where unmuting `device` goes: back to its level before, if it was muted
/// here; else a level that surprises nobody on somebody else's speaker
fn unmuted(before: Option<(Option<String>, f32)>, device: Option<String>) -> f32 {
    match before {
        Some((muted, v)) if muted == device => v,
        _ if device.is_some() => 0.3,
        _ => 0.7,
    }
}

/// A tenth up or down from `v`, on the tenths, within 0 to 1
pub(crate) fn nudged(v: f32, delta: f32) -> f32 {
    (((v + delta) * 10.).round() / 10.).clamp(0., 1.)
}

/// How long a queue edit just sent counts as undoable before the
/// player's state says so
const EDIT_SETTLES: Duration = Duration::from_secs(1);

/// A divider, unless the menu is empty or already ends in one
pub(crate) fn push_separator(entries: &mut Vec<MenuEntry>) {
    if !entries.is_empty() && !matches!(entries.last(), Some(MenuEntry::Separator)) {
        entries.push(MenuEntry::Separator);
    }
}

/// What ⌘Z does now
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UndoNow {
    /// The player has a step: undo it
    Undo,
    /// An edit was sent a moment ago and its state hasn't come back: let
    /// the player's answer decide (an edit can leave no step to undo)
    Wait,
    Nothing,
}

pub(crate) fn undo_now(can_undo: bool, just_edited: bool) -> UndoNow {
    match (can_undo, just_edited) {
        (true, _) => UndoNow::Undo,
        (false, true) => UndoNow::Wait,
        (false, false) => UndoNow::Nothing,
    }
}

/// Queueing from nothing starts the songs just placed: ⌥↩ puts them at
/// the front, ⇧↩ only when nothing was queued before them
pub(crate) fn starts_with_placed(placement: Placement, manual: usize) -> bool {
    placement == Placement::Next || manual == 0
}

/// How long a start from nothing counts as under way without the player
/// saying so
const STARTING: Duration = Duration::from_secs(3);

/// What queueing a song does with what's loaded
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum QueueStart {
    /// Something plays (or is starting): just queue
    Queue,
    /// Nothing loaded: queue, and start the queue
    Start,
    /// Nothing loaded and playback isn't set up: queue, and ask for setup
    AskSetUp,
    /// What's loaded isn't known yet (no word from Spotify Connect): the
    /// player decides once it knows
    Defer,
}

pub(crate) fn queue_start(loaded: bool, starting: bool, ready: bool, unknown: bool) -> QueueStart {
    if unknown && ready && !starting {
        QueueStart::Defer
    } else if loaded || starting {
        QueueStart::Queue
    } else if ready {
        QueueStart::Start
    } else {
        QueueStart::AskSetUp
    }
}

/// How long a just-queued row stays lit
pub const FLASH_MS: u64 = 900;

pub struct Toast {
    pub text: String,
    pub action: ToastAction,
    pub seq: u64,
    /// It says why a change was put back: the note of the next that lands doesn't replace it
    pub refusal: bool,
}

/// The one button a toast may carry
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToastAction {
    None,
    /// Undo (⌘Z) a queue edit
    Undo,
    /// Open "Set up playback"
    SetUp,
}

pub type MenuAction = Rc<dyn Fn(&mut MarkifyApp, &mut Window, &mut Context<MarkifyApp>)>;

#[derive(Clone)]
pub enum MenuEntry {
    /// Label, key hint, what it does
    Item(String, Option<&'static str>, MenuAction),
    /// One of a set of choices (a sort order): label, a note after it, chosen,
    /// what it does. The chosen one carries a check in a fixed column. Too
    /// long for the menu, the label is cut short, never the note.
    Choice(String, Option<&'static str>, bool, MenuAction),
    /// A list of its own ("Add to playlist ›"): picking it shows its
    /// entries in the menu's place, under a way back
    Submenu(String, Vec<MenuEntry>),
    /// The way back out of a submenu, with the submenu's name
    Back(String),
    Separator,
}

pub struct ContextMenu {
    pub position: Point<Pixels>,
    pub entries: Vec<MenuEntry>,
    /// The entry the keyboard is on (↑↓ or j/k, ↩ runs it)
    pub selected: Option<usize>,
    /// While a submenu shows: the menu it came from, and which entry
    /// opened it
    pub parent: Option<(Vec<MenuEntry>, usize)>,
}

impl ContextMenu {
    pub fn new(position: Point<Pixels>, entries: Vec<MenuEntry>) -> ContextMenu {
        ContextMenu { position, entries, selected: None, parent: None }
    }

    /// Show entry `i`'s submenu in the menu's place (the keyboard on its
    /// first entry when it was on the menu). False when `i` has none.
    pub fn open(&mut self, i: usize) -> bool {
        let Some(MenuEntry::Submenu(label, entries)) = self.entries.get(i) else { return false };
        let mut sub = vec![MenuEntry::Back(label.clone()), MenuEntry::Separator];
        sub.extend(entries.iter().cloned());
        let keyed = self.selected.is_some();
        let parent = std::mem::replace(&mut self.entries, sub);
        self.parent = Some((parent, i));
        self.selected = keyed.then_some(2);
        true
    }

    /// Back from a submenu to the menu it came from, on the entry that
    /// opened it. False when no submenu shows.
    pub fn back(&mut self) -> bool {
        let Some((entries, i)) = self.parent.take() else { return false };
        self.entries = entries;
        self.selected = Some(i);
        true
    }

    /// Move the keyboard's entry, skipping separators, stopping at the ends
    pub fn step(&mut self, delta: i32) {
        let items: Vec<usize> = self.entries.iter().enumerate().filter(|(_, e)| !matches!(e, MenuEntry::Separator)).map(|(i, _)| i).collect();
        if items.is_empty() {
            return;
        }
        let at = self.selected.and_then(|s| items.iter().position(|&i| i == s));
        let next = match at {
            None if delta > 0 => 0,
            None => items.len() - 1,
            Some(k) => (k as i64 + delta as i64).clamp(0, items.len() as i64 - 1) as usize,
        };
        self.selected = Some(items[next]);
    }

    /// The keyboard entry's action (none for a submenu or the way back:
    /// [`ContextMenu::open`] and [`ContextMenu::back`] take those)
    pub fn chosen(&self) -> Option<MenuAction> {
        match self.entries.get(self.selected?)? {
            MenuEntry::Item(_, _, a) | MenuEntry::Choice(_, _, _, a) => Some(a.clone()),
            MenuEntry::Submenu(..) | MenuEntry::Back(_) | MenuEntry::Separator => None,
        }
    }
}

/// Tracks dragged out of a page (onto the queue panel, or a sidebar
/// playlist), and their rows when they can move in it. Shared: every
/// built row of a selection carries the same payload, and a ⌘A of a big
/// playlist would otherwise copy every song into each row, every frame
#[derive(Clone)]
pub struct DraggedTracks(pub std::rc::Rc<[Track]>, pub Option<crate::song_drag::DragRows>);

/// An album, playlist or artist card (or a sidebar playlist) being
/// dragged: dropped on the queue, the whole collection is queued
#[derive(Clone)]
pub struct DraggedCollection {
    pub route: Route,
    pub name: String,
    /// The cover already on screen (a drag never starts loads)
    pub cover: (Option<std::sync::Arc<RenderImage>>, Option<u32>),
}

impl DraggedCollection {
    pub fn new(app: &MarkifyApp, route: Route, name: String, art: &Art) -> Self {
        let cover = (app.art.peek(art, hearth::theme::ROW_ART), app.art.color(art));
        DraggedCollection { route, name, cover }
    }

    pub fn preview(&self) -> crate::views::overlays::DragPreview {
        crate::views::overlays::DragPreview { label: self.name.clone().into(), covers: vec![self.cover.clone()], count: 1, grabbed: None }
    }
}

/// A collection with no song that can play: what the toast says
pub(crate) fn nothing_to_place(name: &str, placement: Placement) -> String {
    match placement {
        Placement::Now => format!("“{name}” has no songs to play"),
        _ => format!("“{name}” has no songs to queue"),
    }
}

/// What the artist page's liked-songs card plays and queues, and what
/// their page lists and plays: the owner's liked songs by the artist `uri`,
/// in Liked Songs' order, in a context of their own (not the artist's)
pub(crate) fn artist_liked_play(liked: &[Track], uri: &str) -> (Option<String>, Vec<Track>) {
    (Some(liked_context(uri)), liked_by(liked, uri))
}

/// The page a song plays from: its context's (the album's, `album`, when
/// there's none)
pub(crate) fn context_route(context: Option<&str>, album: &str) -> Route {
    let Some(u) = context else { return Route::Album(album.to_string()) };
    if u == LOCAL_FILES {
        return Route::Playlist(u.to_string());
    }
    if let Some(artist) = liked_context_artist(u) {
        return Route::ArtistLiked(artist);
    }
    match uri_kind(u) {
        UriKind::Album => Route::Album(u.to_string()),
        UriKind::Artist => Route::Artist(u.to_string()),
        UriKind::Playlist | UriKind::Collection => Route::Playlist(u.to_string()),
        _ => Route::Album(album.to_string()),
    }
}

/// The page a card opens: an artist's liked songs have their own
pub(crate) fn card_route(target: CardTarget) -> Route {
    match target {
        CardTarget::Page(route) => route,
        CardTarget::ArtistLiked(uri) => Route::ArtistLiked(uri),
        // A song has no page of its own: its album's
        CardTarget::Song(t) => Route::Album(t.album.uri),
    }
}

/// A queue row being dragged to a new place
#[derive(Clone)]
pub struct DraggedQueueItem(pub usize, pub Track);

/// How a collection or selection gets queued
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Now,
    Next,
    Last,
}

/// "“Song”" for one track, "3 songs" for more
fn describe(tracks: &[Track]) -> String {
    match tracks {
        [one] => format!("“{}”", one.name),
        many => format!("{} songs", many.len()),
    }
}

impl MarkifyApp {
    pub fn show_toast(&mut self, text: String, undo: bool, cx: &mut Context<Self>) {
        self.show_toast_with(text, if undo { ToastAction::Undo } else { ToastAction::None }, cx);
    }

    /// The note after a queue edit. With Spotify Connect it waits until
    /// Spotify shows the edit (an error told meanwhile replaces it).
    pub fn queue_toast(&mut self, text: String, undo: bool, cx: &mut Context<Self>) {
        if self.now.answers_queue {
            self.queued_note = Some((text, undo, self.queue_sent.get(), std::time::Instant::now()));
        } else {
            self.show_toast(text, undo, cx);
        }
    }

    pub fn show_toast_with(&mut self, text: String, action: ToastAction, cx: &mut Context<Self>) {
        let seq = self.toast.as_ref().map(|t| t.seq + 1).unwrap_or(1);
        self.toast = Some(Toast { text, action, seq, refusal: false });
        cx.notify();
        // One that asks for something stays long enough to act on
        let ms = if action == ToastAction::SetUp { 8000 } else { 4500 };
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|t| t.seq == seq) {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        });
        self.push_task(task);
    }

    /// Say quietly that playback failed. When the engine needs setting up
    /// (again), the toast offers "Set up".
    pub fn tell_playback_problem(&mut self, error: &str, cx: &mut Context<Self>) {
        let action = if matches!(self.playback, crate::session::Playback::NeedsSetup { .. }) {
            ToastAction::SetUp
        } else {
            ToastAction::None
        };
        // Already a whole line that says what happened
        if self.now.error_as_is {
            self.show_toast_with(error.trim_end_matches('.').to_string(), action, cx);
            return;
        }
        let problem = crate::session::Problem::from_message(error);
        let title = self.now.track.as_ref().map(|t| format!("Couldn't play “{}”", t.name));
        let text = match (title, &problem) {
            (Some(t), crate::session::Problem::Other(_)) => t,
            (Some(t), p) => format!("{t}: {}", p.short().to_lowercase().trim_start_matches("you're ")),
            (None, p) => p.short(),
        };
        self.show_toast_with(text, action, cx);
    }

    /// Queue `tracks` at the front or back (or play them now), with a quiet note
    pub fn place_tracks(&mut self, tracks: Vec<Track>, placement: Placement, context: Option<String>, cx: &mut Context<Self>) {
        let mut tracks = tracks;
        if let Some(songs) = &self.local_songs {
            // (A recent search, or a page's copy, may be from another time)
            songs.resolve_all(&mut tracks);
        }
        let grey = tracks.first().filter(|t| !t.playable).cloned();
        tracks.retain(|t| t.playable);
        if tracks.is_empty() {
            if let Some(t) = grey.filter(|t| is_local(&t.uri)) {
                self.show_toast(format!("“{}”: {}", t.name, self.why_unavailable(&t).short.to_lowercase()), false, cx);
            }
            return;
        }
        let what = describe(&tracks);
        // Nothing loaded: queueing starts playing (the first queued song),
        // rather than filling a queue nothing will reach
        let starting = self.starting.is_some_and(|t| t.elapsed() < STARTING);
        let ready = matches!(self.playback, crate::session::Playback::Ready) || tracks.iter().any(|t| self.plays_from_file(t));
        // Something loaded (even one Markify can't show, or not yet): queue
        let start = queue_start(self.now.loaded(), starting, ready, self.now.unknown);
        if placement != Placement::Now && start == QueueStart::Defer {
            self.flash_queue(&tracks, cx);
            let front = placement == Placement::Next;
            self.send(Command::Place { tracks, front });
            self.queue_toast(if front { format!("Playing next: {what}") } else { format!("Added to queue: {what}") }, false, cx);
            return;
        }
        if placement != Placement::Now && start != QueueStart::Queue {
            if start == QueueStart::AskSetUp {
                self.flash_queue(&tracks, cx);
                self.send(match placement {
                    Placement::Next => Command::PlayNext(tracks),
                    _ => Command::AddToQueue(tracks),
                });
                // Queued, but nothing can play yet: the same prompt as ↩
                self.can_play(cx);
                return;
            }
            // What starts: these songs, or (added behind songs already
            // queued) the first of those
            let placed_first = starts_with_placed(placement, self.now.manual);
            let playing = if placed_first { what.clone() } else { self.now.upcoming.first().map(|t| format!("“{}”", t.name)).unwrap_or_default() };
            // Only the songs that stay queued light up (not the one starting)
            let stays = if placed_first { &tracks[1..] } else { &tracks[..] };
            if !stays.is_empty() {
                self.flash_queue(stays, cx);
            }
            self.send(match placement {
                Placement::Next => Command::PlayNext(tracks),
                _ => Command::AddToQueue(tracks),
            });
            self.send(Command::PlayQueued(0));
            self.starting = Some(std::time::Instant::now());
            // No undo: it can't bring "nothing playing" back
            let text = if placed_first { format!("Playing {playing}") } else { format!("Playing {playing} · added {what} to the queue") };
            self.queue_toast(text, false, cx);
            return;
        }
        match placement {
            Placement::Now => self.play_tracks(context, tracks, 0, cx),
            Placement::Next => {
                self.flash_queue(&tracks, cx);
                self.send(Command::PlayNext(tracks));
                self.queue_toast(format!("Playing next: {what}"), true, cx);
            }
            Placement::Last => {
                self.flash_queue(&tracks, cx);
                self.send(Command::AddToQueue(tracks));
                self.queue_toast(format!("Added to queue: {what}"), true, cx);
            }
        }
    }

    /// Light up the rows just queued in the queue panel, fading out (with the
    /// panel shut, a "+N" rises off its button instead)
    fn flash_queue(&mut self, tracks: &[Track], cx: &mut Context<Self>) {
        self.flash = Some((std::time::Instant::now(), tracks.iter().map(|t| t.uri.clone()).collect()));
        let task = cx.spawn(async move |this, cx| {
            for _ in 0..(FLASH_MS / 16 + 2) {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                // Frames for the panel's rows, or the bubble on the button
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.flash = None;
                cx.notify();
            })
            .ok();
        });
        self.push_task(task);
    }

    /// How lit a queue row is (0 to 1) after being queued
    pub fn flash_level(&self, uri: &str) -> f32 {
        match &self.flash {
            Some((at, uris)) if uris.iter().any(|u| u == uri) => {
                let t = at.elapsed().as_millis() as f32 / FLASH_MS as f32;
                (1. - t).clamp(0., 1.)
            }
            _ => 0.,
        }
    }

    /// Space, the bar's play button, ⌘K Play: pause or play what's loaded,
    /// or with nothing loaded start something (see [`Self::resume`]). When
    /// what's loaded isn't known yet, the player decides: it resumes what's
    /// loaded (on the phone, say), else starts what `resume` would.
    pub fn play_pause(&mut self, cx: &mut Context<Self>) {
        let waits_for_rename = self.now.loading && matches!(self.now.rename, Some(Rename::UnderWay(_)));
        if waits_for_rename {
            // It takes the waiting song back; it never starts another
            self.send(Command::Toggle);
        } else if self.now.unknown {
            *self.held_back.borrow_mut() = Some(Vec::new());
            self.resume(cx);
            let held = self.held_back.borrow_mut().take().unwrap_or_default();
            let otherwise = held.into_iter().find(|c| matches!(c, Command::PlayContext { .. } | Command::PlayIn { .. } | Command::PlayQueued(_)));
            self.send(Command::Resume { otherwise: otherwise.map(Box::new) });
        } else if !self.now.loaded() {
            self.resume(cx);
        } else {
            self.send(Command::Toggle);
        }
    }

    /// Play with nothing loaded: the songs queued, else the page's cursor
    /// row if there is one, else pick up what played last
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        // Songs queued come first: that's what "next" promised
        if self.now.manual > 0 {
            if self.can_play_song(self.now.upcoming.first().cloned().as_ref(), cx) {
                self.send(Command::PlayQueued(0));
            }
            return;
        }
        if let (Some(i), Some(_)) = (self.sel.cursor, self.page_tracks()) {
            self.play_row(i, cx);
            return;
        }
        self.resume_recent(cx);
    }

    /// The bar's "Resume …": what played last, whatever row the page's
    /// cursor is on (that's what the button names). See [`resume_plan`].
    pub fn resume_recent(&mut self, cx: &mut Context<Self>) {
        let lib = &self.library;
        let Some(command) = resume_plan(self.now.last.is_some(), &lib.recent, lib.recent_context.as_deref(), &lib.liked) else { return };
        let how = match &command {
            Command::PlayIn { context_uri, track, liked_at } => {
                let at = liked_at.map(|i| format!(" (Liked Songs' song {i})")).unwrap_or_default();
                format!("{} in {}{at}", track.uri, markify_core::connect::cluster::loggable(context_uri))
            }
            Command::PlayContext { tracks, .. } => format!("{} alone (where it was played from isn't known)", tracks[0].uri),
            _ => "the session Spotify kept".to_string(),
        };
        if self.can_play_song(self.resumes().cloned().as_ref(), cx) {
            log::info!("[resume] {how}");
            self.send(command);
        }
    }

    /// The song the bar's "Resume …" names
    pub fn resumes(&self) -> Option<&Track> {
        self.now.last.as_ref().or(self.library.recent.first())
    }

    /// Press or drag on one of the bar's sliders. Volume follows the
    /// pointer; the seek line shows where it'll land and seeks on release.
    pub fn slide_to(&mut self, slider: Slider, x: Pixels, cx: &mut Context<Self>) {
        let b = match slider {
            Slider::Progress => self.progress_bounds.get(),
            Slider::Volume => self.volume_bounds.get(),
        };
        if b.size.width <= px(0.) || (slider == Slider::Progress && self.now.track.is_none()) {
            return;
        }
        let f = ((x - b.origin.x) / b.size.width).clamp(0., 1.);
        if slider == Slider::Volume {
            // Refused mid-drag: the slider lets go
            if self.now.volume_fixed {
                self.sliding = None;
                cx.notify();
                return;
            }
            self.set_volume(f);
        }
        self.sliding = Some((slider, f));
        cx.notify();
    }

    /// Let go of a slider: the seek line seeks to where it was let go
    pub fn end_slide(&mut self, cx: &mut Context<Self>) {
        if let Some((Slider::Progress, f)) = self.sliding.take() {
            if let Some(t) = &self.now.track {
                self.send(Command::Seek((f * t.duration_ms as f32) as u32));
            }
        }
        cx.notify();
    }

    /// Open what the song plays from (the album when there's no context) and
    /// put the keyboard cursor on its row, scrolled into view
    pub fn reveal_playing(&mut self, cx: &mut Context<Self>) {
        // The song playing, here or on another device
        let now = self.now.clone();
        let Some(t) = now.track.clone() else { return };
        let route = match context_route(now.context_uri.as_deref(), &t.album.uri) {
            Route::Album(uri) if uri.is_empty() && self.plays_from_file(&t) => Route::Playlist(LOCAL_FILES.into()),
            Route::Album(uri) if uri.is_empty() => return,
            route => route,
        };
        self.reveal = Some(t.uri);
        self.uncover(cx);
        if route == self.route && !matches!(self.page, Page::Loading) {
            self.apply_reveal();
            cx.notify();
        } else {
            self.navigate(route, cx);
        }
    }

    /// The page is up: point at the song `reveal` names, if it's here
    pub fn apply_reveal(&mut self) {
        let Some(uri) = self.reveal.take() else { return };
        let Some((_, tracks)) = self.page_tracks() else { return };
        if let Some(i) = tracks.iter().position(|t| t.uri == uri) {
            self.area = Area::Page;
            self.sel.single(i);
            self.reveal_row = Some(i);
        }
    }

    /// The whole page (album, playlist, artist's songs) to the front or back
    pub fn place_page(&mut self, placement: Placement, cx: &mut Context<Self>) {
        if let Some((context, tracks)) = self.page_tracks().filter(|(_, t)| !t.is_empty()) {
            self.place_tracks(tracks, placement, context, cx);
        }
    }

    /// The page's selected tracks (the cursor row when nothing is selected)
    pub fn selected_tracks(&self) -> Vec<Track> {
        let Some((_, tracks)) = self.page_tracks() else { return Vec::new() };
        self.sel.indices().into_iter().filter_map(|i| tracks.get(i).cloned()).collect()
    }

    /// ⌥↩ / ⇧↩ / ↩ on the page's selection
    pub fn place_selection(&mut self, placement: Placement, cx: &mut Context<Self>) {
        if placement == Placement::Now {
            if let Some(i) = self.sel.cursor {
                self.play_row(i, cx);
            }
            return;
        }
        let tracks = self.selected_tracks();
        self.note_search_songs(&tracks, cx);
        self.place_tracks(tracks, placement, None, cx);
    }

    /// Queue (or play) a whole album, playlist or artist's top songs; their
    /// tracks load first when the page isn't open
    pub fn place_collection(&mut self, route: Route, placement: Placement, cx: &mut Context<Self>) {
        self.with_collection(route, placement, move |this, tracks, context, cx| this.place_tracks(tracks, placement, context, cx), cx)
    }

    /// Load a collection's songs, then hand the ones that can play to
    /// `then`; none (an empty playlist) says so instead of doing nothing
    fn with_collection(
        &mut self,
        route: Route,
        placement: Placement,
        then: impl FnOnce(&mut Self, Vec<Track>, Option<String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let source = self.source.clone();
        let stored = self.stored_playlists();
        let context = match &route {
            Route::Album(u) | Route::Artist(u) | Route::Playlist(u) => Some(u.clone()),
            _ => None,
        };
        let task = cx.background_executor().spawn(async move {
            match route {
                Route::Album(uri) => source.album(&uri).map(|a| a.tracks),
                // As opening it does: the mirror's songs when Spotify won't refresh it
                Route::Playlist(uri) => {
                    or_stored(source.playlist(&uri).map(|p| p.tracks), || stored(&uri).map(|p| p.tracks))
                }
                Route::Artist(uri) => source.artist(&uri).map(|a| a.top_tracks),
                _ => Ok(Vec::new()),
            }
        });
        let t = cx.spawn(async move |this, cx| {
            let tracks = task.await;
            this.update(cx, |this, cx| match tracks {
                Ok(tracks) if !tracks.iter().any(|t| t.playable) => {
                    let name = this.context_name(context.as_deref());
                    this.show_toast(nothing_to_place(&name, placement), false, cx)
                }
                Ok(tracks) => then(this, tracks, context, cx),
                Err(e) => this.show_toast(format!("Couldn't load: {e:#}"), false, cx),
            })
            .ok();
        });
        self.push_task(t);
    }

    /// A row's hover button: the row's selection if it is part of one, else the row
    pub fn row_place(&mut self, i: usize, placement: Placement, cx: &mut Context<Self>) {
        if !self.sel.contains(i) {
            self.sel.single(i);
        }
        self.area = Area::Page;
        self.place_selection(placement, cx);
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        // An edit sent a moment ago may not have reached the player's state yet
        let since = self.edited_at.get().map(|t| t.elapsed()).filter(|e| *e < EDIT_SETTLES);
        match undo_now(self.now.can_undo, since.is_some()) {
            UndoNow::Undo => self.undo_step(cx),
            UndoNow::Nothing => self.show_toast("Nothing to undo".into(), false, cx),
            UndoNow::Wait => {
                // Look again as the player's state comes in, until the edit
                // has settled: a step shows up as can_undo, or never does
                let left = EDIT_SETTLES - since.unwrap_or_default();
                let t = cx.spawn(async move |this, cx| {
                    let start = std::time::Instant::now();
                    loop {
                        cx.background_executor().timer(Duration::from_millis(40)).await;
                        let settled = start.elapsed() >= left;
                        let done = this
                            .update(cx, |this, cx| {
                                if this.now.can_undo {
                                    this.undo_step(cx);
                                    true
                                } else if settled {
                                    this.show_toast("Nothing to undo".into(), false, cx);
                                    true
                                } else {
                                    false
                                }
                            })
                            .unwrap_or(true);
                        if done {
                            break;
                        }
                    }
                });
                self.push_task(t);
            }
        }
    }

    fn undo_step(&mut self, cx: &mut Context<Self>) {
        self.edited_at.set(None);
        self.send(Command::Undo);
        self.show_toast("Undone".into(), false, cx);
    }

    pub fn show_context_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.context_menu = Some(ContextMenu::new(position, entries));
        cx.notify();
    }

    /// Right-click on page row `i`: the menu acts on the selection, which
    /// becomes this row unless it was already part of it
    pub fn row_menu(&mut self, i: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.area = Area::Page;
        self.card_cursor = None;
        if !self.sel.contains(i) {
            self.sel.single(i);
        }
        let tracks = self.selected_tracks();
        let Some(first) = tracks.first().cloned() else { return };
        let many = tracks.len() > 1;
        let mut entries = vec![
            MenuEntry::Item(
                if many { format!("Play {} songs", tracks.len()) } else { "Play".into() },
                Some("↩"),
                Rc::new(move |this, _, cx| {
                    if many {
                        let t = this.selected_tracks();
                        this.note_search_songs(&t, cx);
                        this.place_tracks(t, Placement::Now, None, cx);
                    } else {
                        this.play_row(i, cx);
                    }
                }),
            ),
            MenuEntry::Item("Play next".into(), Some("⌥↩"), Rc::new(|this, _, cx| this.place_selection(Placement::Next, cx))),
            MenuEntry::Item("Add to queue".into(), Some("⇧↩"), Rc::new(|this, _, cx| this.place_selection(Placement::Last, cx))),
        ];
        // Liked Songs and the owner's playlists, for every picked song
        let library = self.save_entries(&tracks, Some(self.sel.indices()), false);
        if !library.is_empty() {
            entries.push(MenuEntry::Separator);
            entries.extend(library);
        }
        if !many {
            entries.push(MenuEntry::Separator);
            let album = first.album.uri.clone();
            if !album.is_empty() && self.route != Route::Album(album.clone()) {
                entries.push(MenuEntry::Item("Go to album".into(), None, Rc::new(move |this, _, cx| this.navigate(Route::Album(album.clone()), cx))));
            }
            for a in first.artists.iter().take(3).filter(|a| artist_route(a).is_some()) {
                let uri = a.uri.clone();
                if self.route == Route::Artist(uri.clone()) {
                    continue;
                }
                let label = if first.artists.len() > 1 { format!("Go to {}", a.name) } else { "Go to artist".into() };
                entries.push(MenuEntry::Item(label, None, Rc::new(move |this, _, cx| this.navigate(Route::Artist(uri.clone()), cx))));
            }
            if matches!(entries.last(), Some(MenuEntry::Separator)) {
                entries.pop();
            }
            push_separator(&mut entries);
            entries.extend(self.song_link_entry(&first));
            if matches!(entries.last(), Some(MenuEntry::Separator)) {
                entries.pop();
            }
        }
        self.show_context_menu(position, entries, cx);
    }

    /// Mute, or back to the volume before muting
    pub fn toggle_mute(&mut self) {
        if self.now.volume > 0.001 {
            let before = self.now.volume;
            self.set_volume(0.);
            self.unmute_to = Some((self.volume_device(), before));
        } else {
            let v = unmuted(self.unmute_to.take(), self.volume_device());
            self.set_volume(v);
        }
    }

    /// Whose volume the slider moves: another device's id, or None for
    /// Markify's own speaker
    fn volume_device(&self) -> Option<String> {
        self.playing_elsewhere().map(|d| d.id.clone())
    }

    /// ⌘↑ / ⌘↓: a tenth up or down
    pub fn nudge_volume(&mut self, delta: f32) {
        self.set_volume(nudged(self.now.volume, delta));
    }

    /// Every volume change by hand. The UI's copy moves at once, so quick
    /// ⌘↑ ⌘↑ steps twice before the player reports; and a level set by hand
    /// replaces the one unmute would go back to.
    pub fn set_volume(&mut self, v: f32) {
        // A device that doesn't take it: the slider stands still
        if self.now.volume_fixed {
            return;
        }
        let v = v.clamp(0., 1.);
        self.unmute_to = None;
        self.now.volume = v;
        // Another device's level isn't the one to start this Mac's with
        if self.playing_elsewhere().is_none() {
            self.speaker_volume = Some(v);
        }
        self.send(Command::Volume(v));
    }

    /// The bar's devices button: the account's Spotify Connect devices,
    /// the one playing checked. Choosing another moves playback there (the
    /// only way Markify ever transfers it).
    pub fn devices_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let entries: Vec<MenuEntry> = self
            .now
            .devices
            .iter()
            .map(|d| {
                let (id, active) = (d.id.clone(), d.active);
                MenuEntry::Choice(
                    d.name.clone(),
                    d.ours.then_some("(this Mac)"),
                    active,
                    Rc::new(move |this, _, _| {
                        if !active {
                            this.send(Command::Transfer(id.clone()));
                        }
                    }),
                )
            })
            .collect();
        if !entries.is_empty() {
            self.show_context_menu(position, entries, cx);
        }
    }

    /// Right-click on the bar's song: where it plays from, its album and
    /// artists, its link
    pub fn now_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        // The song playing: here, or on another device
        let now = self.now.clone();
        let Some(t) = now.track.clone() else { return };
        // ⌘J opens the context, or the album when there's none
        let context = now.context_uri.clone();
        let show = match context.as_deref() {
            Some(u) if u != t.album.uri => Some(format!("Show in {}", self.context_name(Some(u)))),
            // No album to show it in (a local file, a bare track): no entry
            _ if t.album.uri.is_empty() => None,
            _ => Some("Show in album".into()),
        };
        let mut entries: Vec<MenuEntry> = show.map(|s| MenuEntry::Item(s, Some("⌘J"), Rc::new(|this, _, cx| this.reveal_playing(cx)))).into_iter().collect();
        // As every song's menu has them: hear it again next, or later
        let (again_next, again_last) = (t.clone(), t.clone());
        entries.push(MenuEntry::Item("Play next".into(), None, Rc::new(move |this, _, cx| this.place_tracks(vec![again_next.clone()], Placement::Next, None, cx))));
        entries.push(MenuEntry::Item("Add to queue".into(), None, Rc::new(move |this, _, cx| this.place_tracks(vec![again_last.clone()], Placement::Last, None, cx))));
        push_separator(&mut entries);
        let library = self.save_entries(std::slice::from_ref(&t), None, true);
        if !library.is_empty() {
            entries.extend(library);
            push_separator(&mut entries);
        }
        let album = t.album.uri.clone();
        if !album.is_empty() && context.is_some_and(|c| c != album) {
            entries.push(MenuEntry::Item("Go to album".into(), None, Rc::new(move |this, _, cx| this.navigate(Route::Album(album.clone()), cx))));
        }
        for a in t.artists.iter().take(3).filter(|a| artist_route(a).is_some()) {
            let uri = a.uri.clone();
            let label = if t.artists.len() > 1 { format!("Go to {}", a.name) } else { "Go to artist".into() };
            entries.push(MenuEntry::Item(label, None, Rc::new(move |this, _, cx| this.navigate(Route::Artist(uri.clone()), cx))));
        }
        // No album or artists to go to (a bare track): one divider, not two
        push_separator(&mut entries);
        entries.extend(self.song_link_entry(&t));
        if matches!(entries.last(), Some(MenuEntry::Separator)) {
            entries.pop();
        }
        self.show_context_menu(position, entries, cx);
    }

    /// l, ⌘K or the bar's button: lyrics open over the page (Now Playing
    /// steps aside), or close. With no song there's nothing to show.
    pub fn toggle_lyrics(&mut self, cx: &mut Context<Self>) {
        if self.now.track.is_none() && !self.lyrics_open {
            return;
        }
        self.lyrics_open = !self.lyrics_open;
        if self.lyrics_open {
            self.dismiss_now_playing(cx);
        }
        cx.notify();
    }

    /// Right-click on an album, playlist or artist card (or an artist's
    /// liked songs)
    pub fn card_menu(&mut self, target: impl Into<CardTarget>, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.collection_menu(target.into(), position, true, cx)
    }

    /// Right-click on a sidebar playlist: the card's menu without the key
    /// hints, since ⌥↩ and ⇧↩ don't reach the sidebar
    pub fn sidebar_menu(&mut self, route: Route, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.collection_menu(route.into(), position, false, cx)
    }

    /// A card clicked, or ↩ on it: its page
    pub fn open_card(&mut self, target: CardTarget, cx: &mut Context<Self>) {
        if let Some(uri) = target.uri() {
            self.note_search_pick(uri, cx);
        }
        match target {
            // A song among Search's recents: it plays
            CardTarget::Song(t) => self.place_tracks(vec![*t], Placement::Now, None, cx),
            target => self.navigate(card_route(target), cx),
        }
    }

    /// Play, or queue at the front or back, what a card stands for
    pub fn place_card(&mut self, target: CardTarget, placement: Placement, cx: &mut Context<Self>) {
        match target {
            CardTarget::Page(route) => {
                // A card's play or queue, not ⌘K's or the Library's: those
                // aren't picks from the results
                if let Some(uri) = CardTarget::Page(route.clone()).uri() {
                    self.note_search_pick(uri, cx);
                }
                self.place_collection(route, placement, cx)
            }
            CardTarget::ArtistLiked(uri) => {
                let (context, tracks) = artist_liked_play(&self.library.liked, &uri);
                if tracks.iter().any(|t| t.playable) {
                    self.place_tracks(tracks, placement, context, cx);
                } else {
                    let artist = tracks.iter().flat_map(|t| &t.artists).find(|a| a.uri == uri).map(|a| a.name.clone()).unwrap_or_default();
                    self.show_toast(nothing_to_place(&format!("Liked songs by {artist}"), placement), false, cx);
                }
            }
            CardTarget::Song(t) => {
                self.note_search_pick(&t.uri, cx);
                self.place_tracks(vec![*t], placement, None, cx);
            }
        }
    }

    fn collection_menu(&mut self, target: CardTarget, position: Point<Pixels>, keyed: bool, cx: &mut Context<Self>) {
        let (t1, t2, t3, t4) = (target.clone(), target.clone(), target.clone(), target.clone());
        let open = match &target {
            CardTarget::ArtistLiked(_) => "Show liked songs",
            CardTarget::Page(Route::Artist(_)) => "Go to artist",
            CardTarget::Page(Route::Album(_)) => "Go to album",
            CardTarget::Page(Route::Playlist(uri)) if uri == LIKED_SONGS => "Open Liked Songs",
            CardTarget::Page(Route::Playlist(uri)) if uri == LOCAL_FILES => "Open Local Files",
            _ => "Open playlist",
        };
        let hint = |h: &'static str| keyed.then_some(h);
        let entries = vec![
            MenuEntry::Item("Play".into(), None, Rc::new(move |this, _, cx| this.place_card(t1.clone(), Placement::Now, cx))),
            MenuEntry::Item("Play next".into(), hint("⌥↩"), Rc::new(move |this, _, cx| this.place_card(t2.clone(), Placement::Next, cx))),
            MenuEntry::Item("Add to queue".into(), hint("⇧↩"), Rc::new(move |this, _, cx| this.place_card(t3.clone(), Placement::Last, cx))),
            MenuEntry::Separator,
            MenuEntry::Item(open.into(), None, Rc::new(move |this, _, cx| this.open_card(t4.clone(), cx))),
        ];
        let mut entries = entries;
        if let CardTarget::Page(Route::Album(uri) | Route::Playlist(uri) | Route::Artist(uri)) = target {
            let manage = self.manage_entries(&uri);
            if uri != LIKED_SONGS && uri != LOCAL_FILES && !crate::playlist_edits::being_made(&uri) {
                entries.push(MenuEntry::Item("Copy link".into(), None, Rc::new(move |this, _, cx| this.copy_link(&uri, cx))));
            }
            if !manage.is_empty() {
                entries.push(MenuEntry::Separator);
                entries.extend(manage);
            }
        }
        self.show_context_menu(position, entries, cx);
    }

    /// Right-click on queue row `i` (index into `now.upcoming`)
    pub fn queue_menu(&mut self, i: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.area = Area::Queue;
        // Repeat's wrap-around rows: play them or go to them, no edits
        let editable = i < self.now.editable;
        if !editable {
            self.queue_sel.clear();
        } else if !self.queue_sel.contains(i) {
            self.queue_sel.single(i);
        }
        let n = if editable { self.queue_sel.len().max(1) } else { 1 };
        // The song, not its row: the queue can move on while the menu is open
        let uri = self.now.upcoming.get(i).map(|t| t.uri.clone());
        let play: MenuAction = Rc::new(move |this, _, cx| {
            if let Some(at) = nearest(this.now.upcoming.iter().map(|t| t.uri.as_str()), uri.as_deref(), i) {
                this.play_upcoming(at, cx)
            }
        });
        let mut entries = vec![MenuEntry::Item("Play".into(), Some("↩"), play)];
        if editable {
            // The picked rows, as ⌥↩ / ⇧↩ move them
            entries.extend([
                MenuEntry::Item(if n > 1 { format!("Move {n} songs to top") } else { "Move to top".into() }, Some("⌥↩"), Rc::new(|this, _, cx| this.move_queue_rows(true, cx))),
                MenuEntry::Item(if n > 1 { format!("Move {n} songs to bottom") } else { "Move to bottom".into() }, Some("⇧↩"), Rc::new(|this, _, cx| this.move_queue_rows(false, cx))),
                MenuEntry::Separator,
                MenuEntry::Item(
                    if n > 1 { format!("Remove {n} songs") } else { "Remove from queue".into() },
                    Some("⌫"),
                    Rc::new(|this, _, cx| this.remove_queue_selection(cx)),
                ),
            ]);
        }
        // Only when there's something queued by hand to clear
        if self.now.manual > 0 {
            entries.push(MenuEntry::Item("Clear queue".into(), None, Rc::new(|this, _, cx| this.clear_queue(cx))));
        }
        // Liked Songs and the owner's playlists, for the picked songs
        let picked: Vec<Track> = if editable {
            let rows = if self.queue_sel.is_empty() { vec![i] } else { self.queue_sel.indices() };
            rows.into_iter().filter_map(|r| self.now.upcoming.get(r).cloned()).collect()
        } else {
            self.now.upcoming.get(i).cloned().into_iter().collect()
        };
        let library = self.save_entries(&picked, None, false);
        if !library.is_empty() {
            push_separator(&mut entries);
            entries.extend(library);
        }
        // Where the song lives, for one song
        if n == 1 {
            if let Some(t) = self.now.upcoming.get(i).cloned() {
                entries.push(MenuEntry::Separator);
                if !t.album.uri.is_empty() {
                    let album = t.album.uri.clone();
                    entries.push(MenuEntry::Item("Go to album".into(), None, Rc::new(move |this, _, cx| this.navigate(Route::Album(album.clone()), cx))));
                }
                if let Some(a) = t.artists.first().filter(|a| artist_route(a).is_some()) {
                    let uri = a.uri.clone();
                    entries.push(MenuEntry::Item("Go to artist".into(), None, Rc::new(move |this, _, cx| this.navigate(Route::Artist(uri.clone()), cx))));
                }
                // As a page's row menu has it
                entries.extend(self.song_link_entry(&t));
                if matches!(entries.last(), Some(MenuEntry::Separator)) {
                    entries.pop();
                }
            }
        }
        self.show_context_menu(position, entries, cx);
    }

    /// A song's last menu entry: its link, or where its file is. A file has
    /// no page on Spotify, and a link would carry its name.
    fn song_link_entry(&self, track: &Track) -> Option<MenuEntry> {
        if is_local(&track.uri) {
            let file = self.local_songs.as_ref()?.file(&track.uri)?;
            return Some(MenuEntry::Item("Show in Finder".into(), None, Rc::new(move |_, _, cx| cx.reveal_path(&file))));
        }
        let uri = track.uri.clone();
        Some(MenuEntry::Item("Copy song link".into(), None, Rc::new(move |this, _, cx| this.copy_link(&uri, cx))))
    }

    /// Put a song's (album's, playlist's, artist's) open.spotify.com link on the clipboard
    pub fn copy_link(&mut self, uri: &str, cx: &mut Context<Self>) {
        let kind = uri.split(':').nth(1).unwrap_or("track");
        let link = format!("https://open.spotify.com/{kind}/{}", uri_id(uri));
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        self.show_toast("Link copied".into(), false, cx);
    }

    pub fn play_upcoming(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.can_play_song(self.now.upcoming.get(i).cloned().as_ref(), cx) {
            return;
        }
        self.send(Command::PlayQueued(i));
        self.queue_sel.clear();
        cx.notify();
    }

    /// The picked queue rows (nothing picked: the cursor's) re-queued in
    /// their order, as one edit (one ⌘Z): to the very front, or the end of
    /// "Next in queue" (so Clear still takes them)
    pub fn move_queue_rows(&mut self, front: bool, cx: &mut Context<Self>) {
        let picked = self.queue_sel.indices();
        let Some(indices) = crate::keys::queue_rows(picked, self.queue_sel.cursor, self.now.editable) else { return };
        let to = crate::keys::moved_rows(&indices, self.now.manual, front);
        self.send(Command::MoveQueuedMany { from: indices, to: if front { 0 } else { usize::MAX } });
        self.queue_sel.select_range(to);
        let text = if front { "Moved to the top of the queue" } else { "Moved to the end of Next in queue" };
        self.queue_toast(text.into(), true, cx);
    }

    pub fn move_queue_item(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        // Repeat's wrap-around rows don't move (the player would skip them)
        let to = to.min(self.now.editable.saturating_sub(1));
        if from == to || from >= self.now.editable {
            return;
        }
        self.send(Command::MoveQueued { from, to });
        self.queue_sel.single(to);
        cx.notify();
    }

    pub fn remove_queue_selection(&mut self, cx: &mut Context<Self>) {
        let indices = editable_rows(self.queue_sel.indices(), self.now.editable);
        if indices.is_empty() {
            return;
        }
        let n = indices.len();
        self.send(Command::RemoveQueuedMany(indices));
        let cursor = self.queue_sel.cursor;
        self.queue_sel.clear();
        if let Some(c) = cursor {
            // Keep the keyboard where it was
            self.queue_sel.single(c.min(self.now.editable.saturating_sub(n + 1)));
        }
        self.queue_toast(if n == 1 { "Removed from queue".into() } else { format!("Removed {n} songs from queue") }, true, cx);
    }

    /// Empty "Next in queue" (the album or playlist plays on)
    pub fn clear_queue(&mut self, cx: &mut Context<Self>) {
        if self.now.manual == 0 {
            return;
        }
        self.send(Command::ClearQueue);
        self.queue_sel.clear();
        self.queue_toast("Queue cleared".into(), true, cx);
    }

    /// Dropped onto the queue panel: `at` is the queue row it landed on (the
    /// tracks go before it), or the end
    /// A collection dropped on the queue (panel, row or the bar's button):
    /// its songs land as dropped songs do (at that row, or at the end),
    /// with the same toast and ⌘Z
    pub fn drop_collection_on_queue(&mut self, route: Route, at: Option<usize>, cx: &mut Context<Self>) {
        self.queue_spring = None;
        let placement = if at == Some(0) { Placement::Next } else { Placement::Last };
        self.with_collection(route, placement, move |this, tracks, _, cx| this.drop_tracks_on_queue(tracks, at, cx), cx);
    }

    pub fn drop_tracks_on_queue(&mut self, tracks: Vec<Track>, at: Option<usize>, cx: &mut Context<Self>) {
        match at {
            Some(0) => self.place_tracks(tracks, Placement::Next, None, cx),
            Some(at) if at <= self.now.manual && self.now.loaded() => {
                // Into the hand-made queue at that spot, as one edit (one ⌘Z).
                // Only songs that can play, as place_tracks would queue them.
                let tracks: Vec<Track> = tracks.into_iter().filter(|t| t.playable).collect();
                if tracks.is_empty() {
                    return;
                }
                let what = describe(&tracks);
                self.flash_queue(&tracks, cx);
                self.send(Command::InsertQueued { tracks, at });
                self.queue_toast(format!("Added to queue: {what}"), true, cx);
            }
            _ => self.place_tracks(tracks, Placement::Last, None, cx),
        }
    }
}

/// What the bar's "Resume …" sends: the session Spotify kept, where it
/// stopped (`last`); else the song played last (`recent[0]`, the one the
/// bar names) in the album or playlist it was played from; else that song
/// alone. Never the recent songs as one list without a URI: that's the
/// last song of each of up to 50 contexts, a song can be in it twice, and
/// Soloist took it and played nothing (2026-12-10). With the song's place
/// in the owner's Liked Songs (`liked`, newest first, as its page lists
/// them) when it's there: if the context is Liked Songs under any of its
/// names, the song goes by that place, as a Liked Songs row does.
pub fn resume_plan(last: bool, recent: &[Track], context: Option<&str>, liked: &[Track]) -> Option<Command> {
    if last {
        return Some(Command::Play);
    }
    let track = recent.first()?.clone();
    Some(match context {
        Some(c) => {
            let liked_at = liked.iter().position(|t| t.uri == track.uri);
            Command::PlayIn { context_uri: c.to_string(), track: Box::new(track), liked_at }
        }
        None => Command::PlayContext { context_uri: None, tracks: vec![track], index: 0 },
    })
}

#[cfg(test)]
mod queue_start_tests {
    use super::{resume_plan, unmuted};
    use markify_core::model::{AlbumRef, Art, Track};
    use markify_core::player::{Command, Player, PlayerState, SimBackend};
    use std::time::{Duration, Instant};

    fn track(i: usize) -> Track {
        Track {
            uri: format!("spotify:track:{i}"),
            name: format!("T{i}"),
            artists: vec![],
            album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None, artists: Vec::new() },
            duration_ms: 60_000,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        }
    }

    /// The owner's press (2026-12-10, build 985): Markify reopened with
    /// nothing active and no session kept in the cluster; the bar named the
    /// song played last, in Liked Songs (which Spotify names by a playlist
    /// URI of its own). Resume sent the 50 recent plays (38 different
    /// songs, that one twice) as a list without a URI, and Soloist played
    /// nothing. Now: that song in the context it was played from, with its
    /// place in Liked Songs when it's there.
    #[test]
    fn resume_plays_the_named_song_where_it_was_played() {
        // A stand-in for Spotify's name for Liked Songs
        let liked_alias = "spotify:playlist:LikedSongsAliasForTest";
        let recent: Vec<Track> = [70, 5, 14, 6].into_iter().map(track).collect();
        let liked: Vec<Track> = [3, 70, 9].into_iter().map(track).collect();
        match resume_plan(false, &recent, Some(liked_alias), &liked) {
            Some(Command::PlayIn { context_uri, track, liked_at }) => {
                assert_eq!(context_uri, liked_alias);
                assert_eq!(track.uri, "spotify:track:70", "the song the bar names");
                assert_eq!(liked_at, Some(1), "its place in Liked Songs");
            }
            _ => panic!("not the song in its context"),
        }
        // Not a liked song: found by its URI alone
        match resume_plan(false, &recent, Some("spotify:album:x"), &liked[..1]) {
            Some(Command::PlayIn { liked_at: None, .. }) => {}
            _ => panic!("not by its URI"),
        }
        // Where it was played from isn't known: that song alone, not a list
        match resume_plan(false, &recent, None, &liked) {
            Some(Command::PlayContext { context_uri: None, tracks, index: 0 }) => {
                assert_eq!(tracks.iter().map(|t| t.uri.as_str()).collect::<Vec<_>>(), ["spotify:track:70"])
            }
            _ => panic!("not the song alone"),
        }
        // A session Spotify kept is picked up where it stopped
        assert!(matches!(resume_plan(true, &recent, Some(liked_alias), &liked), Some(Command::Play)));
        assert!(resume_plan(false, &[], Some(liked_alias), &liked).is_none(), "nothing to resume");
    }

    fn wait_for(player: &Player, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let start = Instant::now();
        loop {
            let s = player.state();
            if what(&s) {
                return s;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "timed out; state: {s:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_artist_liked_card_and_page_play_their_liked_songs_in_their_own_context() {
        use super::artist_liked_play;
        use markify_core::model::ArtistRef;
        let by = |i: usize, uris: &[&str]| Track {
            artists: uris.iter().map(|u| ArtistRef { uri: u.to_string(), name: u.to_string() }).collect(),
            ..track(i)
        };
        let (a, b) = ("spotify:artist:a", "spotify:artist:b");
        // Liked Songs' order, with a feature (b with a) and others between
        let liked = vec![by(1, &[a]), by(2, &[b]), by(3, &[b, a]), by(4, &[]), by(5, &[a])];
        let (context, tracks) = artist_liked_play(&liked, a);
        let context = context.expect("a context of their own");
        // Not the artist's: the artist page's Play doesn't show pause for these
        assert_ne!(context, a);
        assert_ne!(Some(context.clone()), artist_liked_play(&liked, b).0, "one per artist");
        assert_eq!(crate::views::pages::liked_context_artist(&context).as_deref(), Some(a), "and back to whose they are");
        let uris: Vec<&str> = tracks.iter().map(|t| t.uri.as_str()).collect();
        assert_eq!(uris, ["spotify:track:1", "spotify:track:3", "spotify:track:5"], "every song with them on it, in order");
        // The same songs, in the same order, as their page lists
        assert_eq!(tracks, crate::views::pages::liked_by(&liked, a));
        assert!(artist_liked_play(&liked, "spotify:artist:z").1.is_empty(), "none: no card");
    }

    #[test]
    fn the_artist_liked_card_opens_their_own_page() {
        use super::card_route;
        use crate::app::Route;
        use crate::views::pages::CardTarget;
        let a = "spotify:artist:a";
        assert_eq!(card_route(CardTarget::ArtistLiked(a.into())), Route::ArtistLiked(a.into()), "a page, not the artist's page opened in place");
        assert_eq!(card_route(CardTarget::Page(Route::Album("spotify:album:x".into()))), Route::Album("spotify:album:x".into()));
    }

    #[test]
    fn the_playing_songs_page_is_their_liked_page_when_they_play_from_it() {
        use super::context_route;
        use crate::app::Route;
        use crate::views::pages::liked_context;
        use markify_core::model::LIKED_SONGS;
        let (a, album) = ("spotify:artist:a", "spotify:album:x");
        // ⌘J, the bar's title: back to the liked songs, not the artist's page
        assert_eq!(context_route(Some(&liked_context(a)), album), Route::ArtistLiked(a.into()));
        assert_eq!(context_route(Some(a), album), Route::Artist(a.into()));
        assert_eq!(context_route(Some(LIKED_SONGS), album), Route::Playlist(LIKED_SONGS.into()), "Liked Songs itself stays a playlist");
        assert_eq!(context_route(None, album), Route::Album(album.into()));
    }

    #[test]
    fn the_fixture_has_an_artist_with_liked_songs_to_show_the_card() {
        // `MARKIFY_OPEN=artist:0` shows the liked-songs card
        let f = markify_core::fixture::Fixture::generate(1);
        let artists = markify_core::source::Source::followed_artists(&f).unwrap();
        assert!(!crate::views::pages::liked_by(&f.liked, &artists[0].uri).is_empty());
    }

    #[test]
    fn edits_skip_repeats_wrap_around_rows_and_count_true() {
        use super::editable_rows;
        // Four rows reach the end of the album; rows 4 and 5 are repeat's wrap
        assert_eq!(editable_rows(vec![1, 4, 5], 4), vec![1], "\"Removed 1 song\", not 3");
        assert!(editable_rows(vec![4, 5], 4).is_empty());
    }

    #[test]
    fn repeat_all_lists_wrapped_rows_past_the_editable_ones() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: (0..4).map(track).collect(), index: 1 });
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        player.send(Command::Repeat(markify_core::queue::Repeat::All));
        let s = wait_for(&player, |s| s.upcoming.len() == 3);
        assert_eq!(s.editable, 2, "2 and 3 are ahead; 0 is the wrap back to the start");
        player.send(Command::Shutdown);
    }

    #[test]
    fn undo_right_after_an_edit_undoes_it() {
        use super::{undo_now, UndoNow};
        // ⇧↩ then ⌘Z before the player reports: its answer decides, so an
        // edit that left no step (queueing from nothing) isn't "Undone"
        assert_eq!(undo_now(false, true), UndoNow::Wait);
        assert_eq!(undo_now(true, false), UndoNow::Undo);
        assert_eq!(undo_now(true, true), UndoNow::Undo);
        assert_eq!(undo_now(false, false), UndoNow::Nothing);
        assert!(crate::app::is_queue_edit(&Command::ClearQueue));
        assert!(!crate::app::is_queue_edit(&Command::Undo));
    }

    #[test]
    fn unmuting_goes_back_on_the_same_device_only() {
        let phone = || Some("phone".to_string());
        assert_eq!(unmuted(Some((None, 0.9)), None), 0.9);
        assert_eq!(unmuted(Some((phone(), 0.9)), phone()), 0.9);
        assert_eq!(unmuted(Some((None, 0.9)), phone()), 0.3, "this Mac's level isn't the phone's");
        assert_eq!(unmuted(None, phone()), 0.3);
        assert_eq!(unmuted(None, None), 0.7);
    }

    #[test]
    fn volume_steps_land_on_tenths_and_stop_at_the_ends() {
        use super::nudged;
        assert_eq!(nudged(0.34, 0.1), 0.4);
        assert_eq!(nudged(nudged(0.3, 0.1), 0.1), 0.5, "two quick steps are two steps");
        assert_eq!(nudged(0.95, 0.1), 1.0);
        assert_eq!(nudged(0.0, -0.1), 0.0);
    }

    #[test]
    fn a_playlist_spotify_wont_refresh_plays_from_the_mirror() {
        use super::or_stored;
        let fail = || Err(anyhow::anyhow!("offline"));
        assert_eq!(or_stored(fail(), || Some(vec![1, 2])).unwrap(), vec![1, 2]);
        assert!(or_stored::<i32>(fail(), || Some(vec![])).is_err(), "nothing stored: Spotify's error");
        assert!(or_stored::<i32>(fail(), || None).is_err());
        assert_eq!(or_stored(Ok(vec![3]), || Some(vec![1])).unwrap(), vec![3]);
    }

    #[test]
    fn what_starts_when_queueing_from_nothing() {
        use super::{starts_with_placed, Placement};
        assert!(starts_with_placed(Placement::Next, 3), "⌥↩ goes ahead of songs already queued");
        assert!(starts_with_placed(Placement::Last, 0));
        assert!(!starts_with_placed(Placement::Last, 2), "⇧↩ behind queued songs: the first of those plays");
    }

    #[test]
    fn queueing_from_nothing_starts_once_and_only_when_playback_is_set_up() {
        use super::{queue_start, QueueStart};
        assert_eq!(queue_start(false, false, true, false), QueueStart::Start);
        assert_eq!(queue_start(false, true, true, false), QueueStart::Queue, "a second quick press doesn't restart");
        assert_eq!(queue_start(false, false, false, false), QueueStart::AskSetUp, "the setup prompt, as ↩ shows");
        assert_eq!(queue_start(true, false, false, false), QueueStart::Queue);
    }

    /// Before Spotify Connect's first word (or offline) the app can't know
    /// whether the phone has something loaded: "Add to queue" mustn't start
    /// the song here and skip the phone's. The player decides (`Place`).
    #[test]
    fn queueing_before_spotify_connect_answers_leaves_the_choice_to_the_player() {
        use super::{queue_start, QueueStart};
        assert_eq!(queue_start(false, false, true, true), QueueStart::Defer);
        assert_eq!(queue_start(true, false, true, true), QueueStart::Defer, "what shows may be stale");
        assert_eq!(queue_start(false, true, true, true), QueueStart::Queue, "a start already on its way");
        assert_eq!(queue_start(false, false, false, true), QueueStart::AskSetUp);
    }

    /// What `place_tracks` and `resume` send with nothing loaded: the
    /// queued songs play, first one first, and the rest stay queued
    #[test]
    fn queueing_with_nothing_loaded_plays_the_queue() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayNext(vec![track(1), track(2)]));
        player.send(Command::PlayQueued(0));
        let s = wait_for(&player, |s| s.playing && s.is_current("spotify:track:1"));
        assert_eq!(s.manual, 1);
        assert_eq!(s.upcoming[0].uri, "spotify:track:2");
        player.send(Command::Shutdown);
    }
}

#[cfg(test)]
mod menu_tests {
    use super::{push_separator, ContextMenu, MenuEntry};
    use gpui_kit::{point, px};
    use std::rc::Rc;

    #[test]
    fn an_empty_collection_says_so() {
        use super::{nothing_to_place, Placement};
        assert_eq!(nothing_to_place("Road Trip", Placement::Last), "“Road Trip” has no songs to queue");
        assert_eq!(nothing_to_place("Road Trip", Placement::Next), "“Road Trip” has no songs to queue");
        assert_eq!(nothing_to_place("Road Trip", Placement::Now), "“Road Trip” has no songs to play");
    }

    #[test]
    fn a_menu_never_shows_two_dividers_in_a_row() {
        let item = |s: &str| MenuEntry::Item(s.into(), None, Rc::new(|_, _, _| {}));
        let mut entries = Vec::new();
        push_separator(&mut entries);
        assert!(entries.is_empty(), "nothing to divide yet");
        entries.push(item("Play next"));
        push_separator(&mut entries);
        // The bar's menu for a bare track: no album, no artists in between
        push_separator(&mut entries);
        entries.push(item("Copy song link"));
        assert_eq!(entries.iter().filter(|e| matches!(e, MenuEntry::Separator)).count(), 1);
    }

    #[test]
    fn the_keyboard_walks_a_menu_past_separators() {
        let item = |s: &str| MenuEntry::Item(s.into(), None, Rc::new(|_, _, _| {}));
        let mut m = ContextMenu::new(point(px(0.), px(0.)), vec![item("Play"), item("Play next"), MenuEntry::Separator, item("Copy link")]);
        assert!(m.chosen().is_none(), "nothing until a key moves");
        m.step(1);
        assert_eq!(m.selected, Some(0));
        m.step(1);
        m.step(1);
        assert_eq!(m.selected, Some(3), "the separator is skipped");
        m.step(1);
        assert_eq!(m.selected, Some(3), "and it stops at the end");
        assert!(m.chosen().is_some());
        let mut m = ContextMenu::new(point(px(0.), px(0.)), vec![item("A"), item("B")]);
        m.step(-1);
        assert_eq!(m.selected, Some(1), "up from nothing starts at the bottom");
    }

    #[test]
    fn a_submenu_takes_the_menus_place_and_goes_back_where_it_was() {
        let item = |s: &str| MenuEntry::Item(s.into(), None, Rc::new(|_, _, _| {}));
        let sub = MenuEntry::Submenu("Add to playlist".into(), vec![item("Deep Focus"), item("Rainy Day")]);
        let mut m = ContextMenu::new(point(px(0.), px(0.)), vec![item("Play"), MenuEntry::Separator, sub]);
        assert!(!m.open(0), "an item has no submenu");
        assert!(!m.back(), "nothing to go back to");
        // Opened by the pointer: nothing picked
        assert!(m.open(2));
        assert_eq!(m.entries.len(), 4);
        assert!(matches!(&m.entries[0], MenuEntry::Back(l) if l == "Add to playlist"));
        assert_eq!(m.selected, None);
        assert!(m.chosen().is_none());
        assert!(m.back());
        assert_eq!(m.entries.len(), 3);
        assert_eq!(m.selected, Some(2), "back on the entry that opened it");
        // Opened by the keyboard: on the first playlist
        assert!(m.open(2));
        assert_eq!(m.selected, Some(2));
        assert!(m.chosen().is_some());
        m.step(-1);
        m.step(-1);
        assert_eq!(m.selected, Some(0), "the way back, past the divider");
        assert!(m.chosen().is_none(), "↩ there goes back, it runs nothing");
    }
}
