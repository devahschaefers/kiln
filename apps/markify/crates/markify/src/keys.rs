//! The keyboard, Flint-style: everything has a key. Single keys (space, j,
//! k, l, q, ⌫) stand down while a text field has focus so typing works.
//!
//! | Key | What |
//! |---|---|
//! | space | play / pause |
//! | ⌘→ ⌘← | next / previous |
//! | ⇧→ ⇧← | seek ±10 s |
//! | ⌘↑ ⌘↓ | volume up / down |
//! | j k ↓ ↑ | move through rows (⇧ extends the selection); over lyrics, the next / previous line |
//! | ↩ | play the row (in the queue: jump to it) |
//! | ⌥↩ | play next (front of the queue) |
//! | ⇧↩ | add to queue (back) |
//! | ⌘A | select every row |
//! | ⌘Z | undo the last queue edit |
//! | ⌫ | remove selected songs from the queue (queue panel) |
//! | ⌥↑ ⌥↓ | move a queued song, or the picked songs of your playlist, up / down (⌥⇧: to the top / bottom) |
//! | q | open the queue (and work in it); again to close |
//! | tab | switch between the page and the queue (opens it if shut) |
//! | l | lyrics |
//! | f | Now Playing (full window; f or esc closes) |
//! | ⌃↩ ⇧F10 | the menu for the row or card the keyboard is on (↑↓ ↩ in it) |
//! | ⌘K | the command palette |
//! | ⌘F | search |
//! | ⇧⌘F | search your library |
//! | / | filter the library |
//! | ⌘N | new playlist |
//! | ⌘, | Settings (again: on to its field) |
//! | ⌘J | go to the playing song in its album or playlist |
//! | ⌘S | save the playing song to Liked Songs, or remove it |
//! | ⌘1 ⌘2 ⌘3 | home / search / library (the sidebar's order); ⌘L library |
//! | esc | close what's open, else back |
//! | ⌘[ ⌘] | back / forward |
//! | ⌥⌘↑ ⌥⌘↓ | the playlist above / below in the sidebar (from elsewhere: the first / last) |

use crate::app::*;
use crate::folders::{row_of, ListRow};
use crate::interact::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use markify_core::player::Command;

gpui_kit::actions!(
    markify,
    [
        TogglePlay,
        NextTrack,
        PreviousTrack,
        SeekForward,
        SeekBackward,
        FocusSearch,
        SearchLibrary,
        GoHome,
        GoLibrary,
        Back,
        Forward,
        ToggleQueue,
        SwitchArea,
        ToggleLyrics,
        RowDown,
        RowUp,
        ArrowDown,
        ArrowUp,
        ExtendDown,
        ExtendUp,
        PlayRow,
        PlayNextKey,
        AddToQueueKey,
        SelectAll,
        UndoQueue,
        RemoveSelected,
        MoveItemUp,
        MoveItemDown,
        MoveItemTop,
        MoveItemBottom,
        OpenPalette,
        FilterLibrary,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        RevealPlaying,
        SignOut,
        GoBack,
        VolumeUp,
        VolumeDown,
        OpenMenu,
        SidebarUp,
        SidebarDown,
        LikePlaying,
        NewPlaylist,
        OpenSettings,
    ]
);

pub const KEY_CONTEXT: &str = "Markify";

/// Where a list key (↑ ↓ ↩ ⌥↩ ⇧↩) goes
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum ListKey {
    /// The command palette's list (it floats over everything, lyrics too)
    Palette,
    /// The focused text field (either search: ↓ and ↩ reach the first song)
    Field,
    /// Lyrics cover the page and the queue: ↩ does nothing, or a song would
    /// start from a selection nobody can see, and ↑ ↓ step through the lines
    Hidden,
    /// The page's rows or the queue's, whichever has the keyboard
    List,
}

/// Where j / k / ↓ / ↑ (⇧ to extend) go once no field has the keyboard
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum StepKey {
    /// An open menu's entries
    Menu,
    /// The song's lines: lyrics cover the page and the queue
    Lines,
    /// Nowhere: ⇧J / ⇧K over lyrics, with no rows in sight to extend over
    Hidden,
    /// The queue's rows
    Queue,
    /// The page's rows or cards
    Page,
}

/// `queue` is whether the queue panel is open and has the keyboard. Under
/// lyrics it never matters: the panel is hidden with the page.
pub(crate) fn step_key(menu: bool, lyrics: bool, extend: bool, queue: bool) -> StepKey {
    if menu {
        StepKey::Menu
    } else if lyrics {
        if extend {
            StepKey::Hidden
        } else {
            StepKey::Lines
        }
    } else if queue {
        StepKey::Queue
    } else {
        StepKey::Page
    }
}

/// The sidebar row ⌥⌘↑↓ goes to: the next one up or down (none past the
/// ends), or from a page that isn't in the sidebar the first or last
pub(crate) fn sidebar_next(len: usize, at: Option<usize>, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match at {
        None => Some(if delta > 0 { 0 } else { len - 1 }),
        Some(i) => i.checked_add_signed(delta).filter(|&j| j < len),
    }
}

/// The same from a row that isn't one of `rows` (a closed folder, `at`):
/// the nearest of them that way
pub(crate) fn sidebar_beside(rows: &[usize], at: usize, delta: isize) -> Option<usize> {
    if delta > 0 {
        rows.iter().position(|&r| r > at)
    } else {
        rows.iter().rposition(|&r| r < at)
    }
}

/// What a menu opened from the keyboard is for
#[derive(Debug, PartialEq)]
pub(crate) enum MenuTarget {
    Queued(usize),
    Row(usize),
    Card(usize),
}

/// The queue's cursor row when the queue has the keys, else the page's
/// cursor row, else its cursor card
pub(crate) fn menu_target(
    on_queue: bool,
    queue_cursor: Option<usize>,
    cursor: Option<usize>,
    tracks: usize,
    card: Option<usize>,
) -> Option<MenuTarget> {
    if on_queue {
        return queue_cursor.map(MenuTarget::Queued);
    }
    match cursor.filter(|&i| i < tracks) {
        Some(i) => Some(MenuTarget::Row(i)),
        None => card.map(MenuTarget::Card),
    }
}

/// Where queue rows land after ⌥↩ (`front`) or ⇧↩ moves them into "Next
/// in queue" (`manual` long before the move), so they stay selected
/// The queued rows ⌥↩ / ⇧↩ act on: the picked ones, else the cursor's
/// (when it's still in the queue), else none
pub(crate) fn queue_rows(picked: Vec<usize>, cursor: Option<usize>, len: usize) -> Option<Vec<usize>> {
    let rows: Vec<usize> = if picked.is_empty() { cursor.into_iter().collect() } else { picked };
    let rows: Vec<usize> = rows.into_iter().filter(|&i| i < len).collect();
    (!rows.is_empty()).then_some(rows)
}

pub(crate) fn moved_rows(indices: &[usize], manual: usize, front: bool) -> std::ops::Range<usize> {
    let n = indices.len();
    if front {
        return 0..n;
    }
    // Rows from the album or playlist join the hand-made queue
    let joining = indices.iter().filter(|&&i| i >= manual).count();
    let end = manual + joining;
    end - n..end
}

/// The page's text fields
#[derive(Clone, Copy)]
pub(crate) enum Field {
    Search,
    LibrarySearch,
    LibraryFilter,
    Settings,
}

/// Whether a field is on screen (and so may keep the keyboard)
pub(crate) fn field_shown(field: Field, route: &Route, covered: bool) -> bool {
    !covered
        && match field {
            Field::Search => *route == Route::Search,
            Field::LibrarySearch => *route == Route::LibrarySearch,
            Field::LibraryFilter => matches!(route, Route::Library(_)),
            Field::Settings => *route == Route::Settings,
        }
}

pub(crate) fn list_key(palette: bool, typing: bool, lyrics: bool) -> ListKey {
    if palette {
        ListKey::Palette
    } else if typing {
        ListKey::Field
    } else if lyrics {
        ListKey::Hidden
    } else {
        ListKey::List
    }
}

pub fn bind_keys(cx: &mut App) {
    let k = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("space", TogglePlay, k),
        KeyBinding::new("cmd-right", NextTrack, k),
        KeyBinding::new("cmd-left", PreviousTrack, k),
        KeyBinding::new("shift-right", SeekForward, k),
        KeyBinding::new("shift-left", SeekBackward, k),
        KeyBinding::new("cmd-f", FocusSearch, k),
        KeyBinding::new("cmd-shift-f", SearchLibrary, k),
        KeyBinding::new("cmd-l", GoLibrary, k),
        KeyBinding::new("cmd-j", RevealPlaying, k),
        KeyBinding::new("cmd-s", LikePlaying, k),
        KeyBinding::new("cmd-n", NewPlaylist, k),
        KeyBinding::new("cmd-,", OpenSettings, k),
        KeyBinding::new("cmd-1", GoHome, k),
        // The sidebar's order: Home, Search, Library
        KeyBinding::new("cmd-2", FocusSearch, k),
        KeyBinding::new("cmd-3", GoLibrary, k),
        KeyBinding::new("cmd-[", GoBack, k),
        KeyBinding::new("cmd-up", VolumeUp, k),
        KeyBinding::new("ctrl-enter", OpenMenu, k),
        KeyBinding::new("cmd-alt-up", SidebarUp, k),
        KeyBinding::new("cmd-alt-down", SidebarDown, k),
        KeyBinding::new("shift-f10", OpenMenu, k),
        KeyBinding::new("cmd-down", VolumeDown, k),
        KeyBinding::new("cmd-]", Forward, k),
        KeyBinding::new("escape", Back, k),
        KeyBinding::new("q", ToggleQueue, k),
        KeyBinding::new("cmd-alt-q", ToggleQueue, k),
        KeyBinding::new("tab", SwitchArea, k),
        KeyBinding::new("l", ToggleLyrics, k),
        KeyBinding::new("j", RowDown, k),
        KeyBinding::new("k", RowUp, k),
        KeyBinding::new("down", ArrowDown, k),
        KeyBinding::new("up", ArrowUp, k),
        KeyBinding::new("shift-j", ExtendDown, k),
        KeyBinding::new("shift-k", ExtendUp, k),
        KeyBinding::new("shift-down", ExtendDown, k),
        KeyBinding::new("shift-up", ExtendUp, k),
        KeyBinding::new("enter", PlayRow, k),
        KeyBinding::new("alt-enter", PlayNextKey, k),
        KeyBinding::new("shift-enter", AddToQueueKey, k),
        KeyBinding::new("cmd-a", SelectAll, k),
        KeyBinding::new("cmd-z", UndoQueue, k),
        KeyBinding::new("backspace", RemoveSelected, k),
        KeyBinding::new("delete", RemoveSelected, k),
        KeyBinding::new("alt-up", MoveItemUp, k),
        KeyBinding::new("alt-down", MoveItemDown, k),
        KeyBinding::new("alt-shift-up", MoveItemTop, k),
        KeyBinding::new("alt-shift-down", MoveItemBottom, k),
        KeyBinding::new("/", FilterLibrary, k),
        KeyBinding::new("cmd-k", OpenPalette, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomReset, None),
    ]);
    crate::views::now_playing::bind_keys(cx);
}

/// What keys do while they're held down. macOS and Wayland say so with each
/// repeat (`is_held`). On X11 GPUI hands on plain presses: the same key
/// again, and either no release in between or one a moment before.
pub struct HeldKeys {
    /// The key that went down last, until it's let go
    down: Option<String>,
    /// It was let go just now, or X11 says so
    letting_go: Option<Task<()>>,
    /// The key going down now was down already
    repeats: bool,
    /// Esc ended a drag, and does no more until it's let go
    esc_spent: bool,
    _watch: [Subscription; 2],
}

/// A key pressed this soon after it was let go was held all along
const REPEATS_WITHIN: std::time::Duration = std::time::Duration::from_millis(20);
/// A key held while the window was away repeats again this soon after it's
/// back; one that doesn't was let go in the meantime
const BACK_WITHIN: std::time::Duration = std::time::Duration::from_secs(1);
/// What GPUI calls a modifier tapped by itself
const MODIFIERS: [&str; 5] = ["shift", "control", "alt", "platform", "function"];

impl HeldKeys {
    pub fn watch(window: &mut Window, cx: &mut Context<MarkifyApp>) -> HeldKeys {
        // Before any field or view that has the keyboard
        let app = cx.weak_entity();
        let pressed = cx.intercept_keystrokes(move |ev, window, cx| {
            app.update(cx, |app, cx| app.key_pressed(&ev.keystroke.key, window, cx)).ok();
        });
        // A key let go in another app isn't heard of
        let away = cx.observe_window_activation(window, |app, window, cx| {
            if window.is_window_active() {
                app.let_go_in(BACK_WITHIN, cx);
            }
        });
        HeldKeys { down: None, letting_go: None, repeats: false, esc_spent: false, _watch: [pressed, away] }
    }

    /// Whether this key was down already
    pub fn repeats(&self, ev: &KeyDownEvent) -> bool {
        ev.is_held || self.repeats
    }
}

impl MarkifyApp {
    fn key_pressed(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Tapped while another key is held, it doesn't end that
        if MODIFIERS.contains(&key) {
            return;
        }
        let keys = &mut self.held_keys;
        keys.letting_go = None;
        keys.repeats = keys.down.as_deref() == Some(key);
        // macOS says it with the press, and tells of no release while ⌘ is held
        keys.down = cfg!(target_os = "linux").then(|| key.to_string());
        if key != "escape" {
            keys.esc_spent = false;
            return;
        }
        // Esc gives a drag up, and that's all it does
        if cx.stop_active_drag(window) {
            self.held_keys.esc_spent = true;
            self.song_drag = None;
            self.folders.unspring();
            cx.notify();
        }
        if self.held_keys.esc_spent {
            cx.stop_propagation();
        }
    }

    pub fn key_let_go(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        if self.held_keys.down.as_ref() == Some(&ev.keystroke.key) || ev.keystroke.key == "escape" {
            self.let_go_in(REPEATS_WITHIN, cx);
        }
    }

    /// The key that's down counts as let go after `wait`, unless one is
    /// pressed (or repeats) before
    fn let_go_in(&mut self, wait: std::time::Duration, cx: &mut Context<Self>) {
        self.held_keys.letting_go = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, _| {
                this.held_keys.down = None;
                this.held_keys.esc_spent = false;
            })
            .ok();
        }));
    }

    /// True when keys go to a text field (search or the palette)
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.search.input.read(cx).focus_handle(cx).is_focused(window)
            || self.lib_search.input.read(cx).focus_handle(cx).is_focused(window)
            || self.palette.as_ref().is_some_and(|p| p.input.read(cx).focus_handle(cx).is_focused(window))
            || self.lib_view.filter.read(cx).focus_handle(cx).is_focused(window)
            || self.playlist_dialog.as_ref().is_some_and(|d| d.typing(window, cx))
            || self.settings.as_ref().is_some_and(|s| s.typing(window, cx))
    }

    /// A field that isn't on screen keeps the keyboard in gpui: lyrics or
    /// Now Playing over Search, or a page change away from it, would leave
    /// keys typing into it (and the app's keys dead). Hand it back.
    pub fn drop_hidden_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let covered = self.page_covered(cx);
        let search = self.search.input.read(cx).focus_handle(cx).is_focused(window);
        let lib_search = self.lib_search.input.read(cx).focus_handle(cx).is_focused(window);
        let filter = self.lib_view.filter.read(cx).focus_handle(cx).is_focused(window);
        let settings = self.settings.as_ref().is_some_and(|s| s.typing(window, cx));
        let shown = |field| field_shown(field, &self.route, covered);
        if (settings && !shown(Field::Settings))
            || (search && !shown(Field::Search)) || (lib_search && !shown(Field::LibrarySearch)) || (filter && !shown(Field::LibraryFilter)) {
            window.focus(&self.focus, cx);
        }
    }

    /// Hand the key back to the text field when typing
    fn stand_down(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.typing(window, cx) {
            cx.propagate();
            true
        } else {
            false
        }
    }

    /// An open menu (or the playlist dialog) holds the keys (but a text
    /// field's typing): only its own (↑↓ j k ↩, esc) reach it, none the
    /// page or the queue under it
    fn menu_holds(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        (self.context_menu.is_some() || self.playlist_dialog.is_some()) && !self.typing(window, cx)
    }

    pub fn register_actions(&self, el: Div, cx: &mut Context<Self>) -> Div {
        let el = el.on_action(cx.listener(|this, _: &RevealPlaying, w, cx| {
            if !this.menu_holds(w, cx) {
                // Like the other ways of going somewhere: the palette closes
                this.close_overlays(w, cx);
                this.reveal_playing(cx)
            }
        }));
        // (Not handled when nobody is signed in: the menu dims it)
        let el = el.when(self.can_sign_out(), |el| el.on_action(cx.listener(|this, _: &SignOut, w, cx| this.ask_sign_out(w, cx))));
        let el = el.on_action(cx.listener(|this, _: &LikePlaying, w, cx| {
            if !this.menu_holds(w, cx) {
                this.toggle_like_playing(cx)
            }
        }));
        let el = el.on_action(cx.listener(|this, _: &NewPlaylist, w, cx| {
            if this.context_menu.is_none() && this.playlist_dialog.is_none() {
                this.new_playlist_dialog(Vec::new(), w, cx)
            }
        }));
        let el = el.on_action(cx.listener(|this, _: &FilterLibrary, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if this.stand_down(w, cx) {
                return;
            }
            this.focus_library_filter(w, cx);
        }));
        el.on_action(cx.listener(|this, _: &TogglePlay, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if this.stand_down(w, cx) {
                return;
            }
            this.play_pause(cx)
        }))
        .on_action(cx.listener(|this, _: &NextTrack, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.send(Command::Next)
            }
        }))
        .on_action(cx.listener(|this, _: &PreviousTrack, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.send(Command::Previous)
            }
        }))
        .on_action(cx.listener(|this, _: &SeekForward, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.send(Command::Seek(this.now.position_ms().saturating_add(10_000)))
            }
        }))
        .on_action(cx.listener(|this, _: &SeekBackward, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.send(Command::Seek(this.now.position_ms().saturating_sub(10_000)))
            }
        }))
        .on_action(cx.listener(|this, _: &SidebarUp, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.sidebar_step(-1, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &SidebarDown, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.sidebar_step(1, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &OpenMenu, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) && !this.lyrics_open && this.palette.is_none() {
                this.open_menu_by_key(cx)
            }
        }))
        .on_action(cx.listener(|this, _: &VolumeUp, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.nudge_volume(0.1)
            }
        }))
        .on_action(cx.listener(|this, _: &VolumeDown, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.nudge_volume(-0.1)
            }
        }))
        // ⌘[ is history only (esc closes what's open first): like ⌘]
        .on_action(cx.listener(|this, _: &GoBack, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            this.close_overlays(w, cx);
            this.go_back(cx)
        }))
        .on_action(cx.listener(|this, _: &Forward, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            this.close_overlays(w, cx);
            this.go_forward(cx)
        }))
        .on_action(cx.listener(|this, _: &FocusSearch, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            this.close_overlays(w, cx);
            this.focus_search(w, cx)
        }))
        .on_action(cx.listener(|this, _: &SearchLibrary, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            this.close_overlays(w, cx);
            this.focus_library_search(w, cx)
        }))
        .on_action(cx.listener(|this, _: &OpenSettings, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            this.close_overlays(w, cx);
            this.open_settings(w, cx)
        }))
        .on_action(cx.listener(|this, _: &GoHome, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            this.close_overlays(w, cx);
            this.navigate(Route::Home, cx)
        }))
        .on_action(cx.listener(|this, _: &GoLibrary, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            this.close_overlays(w, cx);
            let tab = match this.route {
                Route::Library(tab) => tab,
                _ => LibraryTab::Playlists,
            };
            this.navigate(Route::Library(tab), cx)
        }))
        .on_action(cx.listener(Self::on_back))
        .on_action(cx.listener(|this, _: &ToggleQueue, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            // The queue panel is hidden under lyrics, as the page is
            if this.stand_down(w, cx) || this.lyrics_open {
                return;
            }
            if this.queue_open && this.area == Area::Queue {
                this.queue_open = false;
                this.area = Area::Page;
            } else {
                this.queue_open = true;
                this.area = Area::Queue;
                if this.queue_sel.cursor.is_none() && !this.now.upcoming.is_empty() {
                    this.queue_sel.single(0);
                }
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &SwitchArea, w, cx| {
            if this.playlist_dialog.is_some() {
                return this.next_dialog_field(w, cx);
            }
            if this.menu_holds(w, cx) {
                return;
            }
            if this.stand_down(w, cx) || this.lyrics_open {
                return;
            }
            // From a drawer over the page, back to the page: the drawer shuts
            if this.area == Area::Queue && this.queue_drawer() {
                this.queue_open = false;
                this.area = Area::Page;
                cx.notify();
                return;
            }
            // Shut: tab opens it and goes there (as q does)
            if !this.queue_open {
                this.queue_open = true;
                this.area = Area::Page;
            }
            this.area = if this.area == Area::Page { Area::Queue } else { Area::Page };
            if this.area == Area::Queue && this.queue_sel.cursor.is_none() && !this.now.upcoming.is_empty() {
                this.queue_sel.single(0);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleLyrics, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.toggle_lyrics(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &RowDown, w, cx| {
            if !this.stand_down(w, cx) {
                this.step(1, false, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &RowUp, w, cx| {
            if !this.stand_down(w, cx) {
                this.step(-1, false, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &ExtendDown, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.step(1, true, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &ExtendUp, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.step(-1, true, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &ArrowDown, w, cx| this.arrow(1, w, cx)))
        .on_action(cx.listener(|this, _: &ArrowUp, w, cx| this.arrow(-1, w, cx)))
        .on_action(cx.listener(|this, _: &PlayRow, w, cx| this.enter(Placement::Now, w, cx)))
        .on_action(cx.listener(|this, _: &PlayNextKey, w, cx| {
            if !this.menu_holds(w, cx) {
                this.enter(Placement::Next, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &AddToQueueKey, w, cx| {
            if !this.menu_holds(w, cx) {
                this.enter(Placement::Last, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &SelectAll, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if this.stand_down(w, cx) || this.lyrics_open {
                return;
            }
            match this.area {
                Area::Queue => this.queue_sel.all(this.now.editable),
                Area::Page => {
                    let n = this.page_track_count();
                    this.sel.all(n);
                }
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &UndoQueue, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if !this.stand_down(w, cx) {
                this.undo(cx)
            }
        }))
        .on_action(cx.listener(|this, _: &RemoveSelected, w, cx| {
            if this.menu_holds(w, cx) {
                return;
            }
            if this.stand_down(w, cx) || this.lyrics_open {
                return;
            }
            if this.area == Area::Queue {
                this.remove_queue_selection(cx);
            } else if let Some((scope, uri)) = this.keyed_recent() {
                this.remove_recent(scope, &uri, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &MoveItemUp, w, cx| {
            if !this.menu_holds(w, cx) {
                this.move_queue_key(-1, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &MoveItemDown, w, cx| {
            if !this.menu_holds(w, cx) {
                this.move_queue_key(1, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &MoveItemTop, w, cx| {
            if !this.menu_holds(w, cx) {
                this.move_queue_key(i32::MIN / 2, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &MoveItemBottom, w, cx| {
            if !this.menu_holds(w, cx) {
                this.move_queue_key(i32::MAX / 2, w, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &OpenPalette, w, cx| {
            if this.playlist_dialog.is_none() {
                this.toggle_palette(w, cx)
            }
        }))
        .on_action(cx.listener(|_, _: &ZoomIn, _, cx| {
            hearth::zoom::step(1);
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &ZoomOut, _, cx| {
            hearth::zoom::step(-1);
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &ZoomReset, _, cx| {
            hearth::zoom::set_zoom(1.0);
            cx.notify();
        }))
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Search, cx);
        let input = self.search.input.clone();
        input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// ⇧⌘F, the Library's search button: Library Search, typing
    pub fn focus_library_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::LibrarySearch, cx);
        let input = self.lib_search.input.clone();
        input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// Search Spotify for `query` (from the library's "nothing matches")
    pub fn search_spotify_for(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_search(window, cx);
        let input = self.search.input.clone();
        input.update(cx, |s, cx| s.set_value(query.clone(), window, cx));
        self.run_search(query, cx);
    }

    /// Close the palette, menus and the playlist dialog (not the queue or lyrics)
    pub fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.close_playlist_dialog(window, cx);
        if self.palette.take().is_some() {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn on_back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        // A submenu steps back to its menu first
        if self.context_menu.as_mut().is_some_and(|m| m.back()) {
            cx.notify();
            return;
        }
        if self.context_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.palette.is_some() || self.playlist_dialog.is_some() {
            self.close_overlays(window, cx);
            return;
        }
        if self.typing(window, cx) {
            // Escape leaves the field first
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        // Lyrics first: the filter under them isn't what esc is about
        if self.lyrics_open {
            self.close_lyrics(cx);
            return;
        }
        // A drawer over the page comes before the page's own filter
        let drawer = self.queue_drawer();
        if !drawer && matches!(self.route, Route::Library(_)) && self.clear_library_filter(window, cx) {
            return;
        }
        // (A drawer closes however it was opened)
        if self.queue_open && (self.area == Area::Queue || drawer) {
            self.queue_open = false;
            self.area = Area::Page;
            cx.notify();
            return;
        }
        if !self.sel.is_empty() && self.sel.len() > 1 {
            self.sel.clear();
            cx.notify();
            return;
        }
        self.go_back(cx);
    }

    /// j / k (and ⇧ to extend) in whichever list the keyboard is in; over
    /// lyrics, j / k through the song's lines
    fn step(&mut self, delta: i32, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.playlist_dialog.is_some() {
            return;
        }
        let queue = self.queue_open && self.area == Area::Queue;
        match step_key(self.context_menu.is_some(), self.lyrics_open, extend, queue) {
            // An open menu takes j / k (and ↑↓) first
            StepKey::Menu => {
                if let Some(menu) = self.context_menu.as_mut() {
                    menu.step(delta);
                }
                cx.notify();
                return;
            }
            // Lyrics cover the page and the queue: the lines move, and no
            // selection under them does
            StepKey::Lines => {
                crate::views::lyrics::step_line(delta > 0, cx);
                return;
            }
            StepKey::Hidden => return,
            StepKey::Queue | StepKey::Page => {}
        }
        if self.typing(window, cx) {
            window.focus(&self.focus, cx);
        }
        match self.area {
            Area::Queue if self.queue_open => {
                self.queue_sel.step(delta, self.now.editable, extend);
            }
            _ => {
                self.area = Area::Page;
                let n = self.page_track_count();
                if n == 0 {
                    // Home, Library: the cards
                    self.step_card(delta, cx);
                    return;
                }
                // ⇧J / ⇧K with a Search card under the cursor: there are no
                // songs to extend over, so nothing moves
                if self.cards_follow_rows() && extend && self.sel.cursor.is_none() && self.card_cursor.is_some_and(|k| k < self.cards.len()) {
                    return;
                }
                // Search: on from the last song into the cards below, and back
                if self.cards_follow_rows() && !extend {
                    let card = self.card_cursor.filter(|_| self.sel.cursor.is_none());
                    // An artist page starts on its liked-songs card, the top of the page
                    let top = matches!(self.page, Page::Artist(_));
                    let walked = crate::views::pages::walk_from(top, n, self.cards_above, self.cards.len(), self.sel.cursor, card, delta);
                    match walked {
                        crate::views::pages::Walk::Card(k) => {
                            self.sel.clear();
                            self.card_cursor = Some(k);
                            self.card_scroll.set(true);
                            self.card_focused(cx);
                            cx.notify();
                            return;
                        }
                        crate::views::pages::Walk::Row(i) => {
                            self.card_cursor = None;
                            self.sel.single(i);
                            self.scroll_row = Some(i);
                            cx.notify();
                            return;
                        }
                        crate::views::pages::Walk::Rows => {}
                    }
                }
                self.sel.step(delta, n, extend);
                if let Some(c) = self.sel.cursor {
                    self.scroll_row = Some(c);
                }
            }
        }
        cx.notify();
    }

    /// ↓ / ↑: the palette's list while it's open; from the search field,
    /// down into the results; otherwise like j / k (over lyrics too: the
    /// next / previous line)
    fn arrow(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        if self.playlist_dialog.is_some() {
            return cx.propagate();
        }
        // An open menu takes ↑↓ even while a field has the keyboard
        if self.palette.is_none() && self.menu_key(delta, window, cx) {
            return;
        }
        match list_key(self.palette.is_some(), self.typing(window, cx), self.lyrics_open) {
            ListKey::Palette => {
                if let Some(p) = self.palette.as_mut() {
                    p.move_selection(delta);
                }
                cx.notify();
                return;
            }
            // `step` sends these to the lyrics' lines, never to a row
            ListKey::Hidden => {
                self.step(delta, false, window, cx);
                return;
            }
            ListKey::Field | ListKey::List => {}
        }
        if self.typing(window, cx) {
            let has_rows = self.search_scope().is_some() && self.page_track_count() > 0;
            if delta > 0 && has_rows {
                window.focus(&self.focus, cx);
                self.area = Area::Page;
                self.sel.single(0);
                cx.notify();
            } else if delta > 0 && self.recents_on_screen(cx) {
                // An empty field: down into its Recent
                window.focus(&self.focus, cx);
                self.area = Area::Page;
                self.card_cursor = Some(0);
                self.card_scroll.set(true);
                cx.notify();
            } else {
                cx.propagate();
            }
            return;
        }
        self.step(delta, false, window, cx);
    }

    /// ↩ / ⌥↩ / ⇧↩
    fn enter(&mut self, placement: Placement, window: &mut Window, cx: &mut Context<Self>) {
        if self.playlist_dialog.is_some() {
            if placement == Placement::Now {
                // On to `playlist_dialog_key`, which can tell a held key
                cx.propagate();
            }
            return;
        }
        // An open menu: ↩ runs the entry the keyboard is on, and no ↩ of
        // any kind reaches the page under it (even with none picked yet)
        if self.palette.is_none() && self.context_menu.is_some() {
            if placement == Placement::Now {
                self.menu_key(0, window, cx);
            }
            return;
        }
        match list_key(self.palette.is_some(), self.typing(window, cx), self.lyrics_open) {
            ListKey::Palette => {
                self.run_palette(placement, window, cx);
                return;
            }
            ListKey::Hidden => return,
            ListKey::Field | ListKey::List => {}
        }
        if self.typing(window, cx) {
            // In a search field: the first song
            let has_rows = self.search_scope().is_some() && self.page_track_count() > 0;
            if has_rows {
                self.sel.single(0);
                self.place_selection(placement, cx);
            } else {
                cx.propagate();
            }
            return;
        }
        match self.area {
            Area::Queue if self.queue_open => match placement {
                Placement::Now => {
                    if let Some(i) = self.queue_sel.cursor {
                        self.play_upcoming(i, cx);
                    }
                }
                Placement::Next => self.move_queue_rows(true, cx),
                Placement::Last => self.move_queue_rows(false, cx),
            },
            _ => {
                // A card has the cursor (Home, Library, Search's cards): ↩
                // opens it, ⌥↩ / ⇧↩ queue it
                if let Some(target) = self.keyed_card() {
                    match placement {
                        Placement::Now => self.open_card(target, cx),
                        p => self.place_card(target, p, cx),
                    }
                    return;
                }
                if self.sel.cursor.is_none() {
                    // No row picked on an album or playlist page (or an
                    // artist's liked songs): ⌥↩ / ⇧↩ queue the whole page,
                    // like its header's buttons. An artist's page has none
                    if placement != Placement::Now && matches!(self.page, Page::Album(_) | Page::Playlist(_) | Page::ArtistLiked(_)) {
                        self.place_page(placement, cx);
                    } else {
                        cx.propagate();
                    }
                    return;
                }
                self.place_selection(placement, cx);
            }
        }
    }

    /// A key for an open menu: ↑↓ (delta ±1) walk it, 0 runs the entry the
    /// keyboard is on. False when no menu is open.
    pub fn menu_key(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.context_menu.as_mut() else { return false };
        if delta != 0 {
            menu.step(delta);
        } else if let Some(action) = menu.chosen() {
            self.context_menu = None;
            action(self, window, cx);
        } else if let Some(i) = menu.selected {
            // A submenu opens; its way back goes back
            if !menu.open(i) {
                menu.back();
            }
        }
        cx.notify();
        true
    }

    /// ⌥⌘↑↓: open the sidebar's next playlist up or down, kept in view
    fn sidebar_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        // The playlists as the sidebar lists them, in rows: Liked Songs,
        // then those not inside a closed folder
        let rows = self.sidebar_list();
        let mut list = vec![(0, Route::Playlist(markify_core::model::LIKED_SONGS.into()))];
        list.extend(rows.iter().enumerate().filter_map(|(row, r)| match r {
            ListRow::Playlist { index, .. } => Some((row + 1, Route::Playlist(self.library.playlists[*index].uri.clone()))),
            ListRow::Folder { .. } => None,
        }));
        let at = list.iter().position(|(_, r)| *r == self.route);
        // The one on screen is inside a closed folder: on from the folder
        let folder = self.library.playlists.iter().position(|p| self.route == Route::Playlist(p.uri.clone())).and_then(|i| row_of(&rows, i));
        let next = match (at, folder) {
            (None, Some(folder)) => sidebar_beside(&list.iter().map(|(row, _)| *row).collect::<Vec<_>>(), folder + 1, delta),
            _ => sidebar_next(list.len(), at, delta),
        };
        let Some((row, route)) = next.map(|i| list[i].clone()) else { return };
        self.sidebar_scroll_row = Some(row);
        self.navigate(route, cx);
    }

    /// ⌃↩: the right-click menu of the keyboard's row (page or queue) or
    /// card, opened beside it, with its first entry picked
    fn open_menu_by_key(&mut self, cx: &mut Context<Self>) {
        let b = self.key_anchor.get();
        let at = point(b.origin.x + hearth::px(48.), b.origin.y + b.size.height - hearth::px(4.));
        let on_queue = self.area == Area::Queue && self.queue_open;
        let target = menu_target(on_queue, self.queue_sel.cursor, self.sel.cursor, self.page_track_count(), self.card_cursor.filter(|_| !self.rows_hold_keys()));
        match target {
            Some(MenuTarget::Queued(i)) => self.queue_menu(i, at, cx),
            Some(MenuTarget::Row(i)) => self.row_menu(i, at, cx),
            Some(MenuTarget::Card(k)) => match self.cards.get(k).cloned() {
                Some(target) => match self.keyed_recent() {
                    // A search page's Recent: its own menu (with Remove)
                    Some((scope, _)) => self.recent_menu(scope, target, at, cx),
                    None => self.card_menu(target, at, cx),
                },
                None => return,
            },
            None => return,
        }
        if let Some(menu) = self.context_menu.as_mut() {
            menu.step(1);
        }
        cx.notify();
    }

    fn move_queue_key(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        if self.stand_down(window, cx) || self.lyrics_open || self.playlist_dialog.is_some() {
            return;
        }
        // The page's: a playlist's own songs, moved in it
        if self.area != Area::Queue {
            return self.step_rows(delta, cx);
        }
        let Some(i) = self.queue_sel.cursor else { return };
        let n = self.now.editable;
        let to = (i as i64 + delta as i64).clamp(0, n.saturating_sub(1) as i64) as usize;
        self.move_queue_item(i, to, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{list_key, moved_rows, step_key, ListKey, StepKey};

    #[test]
    fn queue_keys_with_nothing_picked_use_the_cursor_or_do_nothing() {
        use super::{moved_rows, queue_rows};
        use crate::selection::Selection;
        // ↩ on a queue row clears the pick; ⌥↩ then takes the cursor's row
        assert_eq!(queue_rows(vec![], Some(2), 5), Some(vec![2]));
        assert_eq!(queue_rows(vec![], None, 5), None);
        assert_eq!(queue_rows(vec![], Some(5), 5), None, "a cursor past the queue's end");
        assert_eq!(queue_rows(vec![1, 3], Some(0), 5), Some(vec![1, 3]));
        // An empty move reselects nothing instead of underflowing
        let mut sel = Selection::default();
        sel.single(1);
        sel.select_range(moved_rows(&[], 3, false));
        assert_eq!(sel.indices(), vec![1]);
        sel.select_range(moved_rows(&[4], 3, false));
        assert_eq!(sel.indices(), vec![3]);
    }

    #[test]
    fn the_sidebar_steps_and_stops_at_its_ends() {
        use super::sidebar_next;
        assert_eq!(sidebar_next(5, None, 1), Some(0), "from Home: Liked Songs");
        assert_eq!(sidebar_next(5, None, -1), Some(4), "from Home, upward: the last playlist");
        assert_eq!(sidebar_next(5, Some(2), 1), Some(3));
        assert_eq!(sidebar_next(5, Some(0), -1), None);
        assert_eq!(sidebar_next(5, Some(4), 1), None);
        assert_eq!(sidebar_next(0, None, 1), None);
        // From a playlist in the closed folder at row 3
        let rows = [0, 1, 2, 4, 5];
        assert_eq!(super::sidebar_beside(&rows, 3, 1), Some(3));
        assert_eq!(super::sidebar_beside(&rows, 3, -1), Some(2));
        assert_eq!(super::sidebar_beside(&rows, 6, 1), None);
    }

    #[test]
    fn the_menu_key_opens_the_menu_of_what_the_keys_are_on() {
        use super::{menu_target, MenuTarget};
        assert_eq!(menu_target(true, Some(2), Some(5), 10, None), Some(MenuTarget::Queued(2)));
        assert_eq!(menu_target(true, None, Some(5), 10, None), None, "no queue cursor opens nothing");
        assert_eq!(menu_target(false, Some(2), Some(5), 10, Some(1)), Some(MenuTarget::Row(5)));
        assert_eq!(menu_target(false, None, Some(5), 0, Some(1)), Some(MenuTarget::Card(1)), "a card page");
        assert_eq!(menu_target(false, None, None, 10, None), None);
    }

    #[test]
    fn moved_rows_stay_selected_where_they_land() {
        // Two hand-queued songs and one from the album, 3 queued by hand before
        assert_eq!(moved_rows(&[0, 2, 5], 3, true), 0..3);
        // To the end of "Next in queue": 3 + 1 joining = 4 long, they're the last 3
        assert_eq!(moved_rows(&[0, 2, 5], 3, false), 1..4);
        assert_eq!(moved_rows(&[4, 6], 0, false), 0..2);
    }

    #[test]
    fn a_field_off_screen_gives_up_the_keyboard() {
        use super::{field_shown, Field};
        use crate::app::{LibraryTab, Route};
        assert!(field_shown(Field::Search, &Route::Search, false));
        assert!(!field_shown(Field::Search, &Route::Search, true), "lyrics over Search");
        assert!(!field_shown(Field::Search, &Route::Home, false), "⌘1 from Search");
        assert!(field_shown(Field::LibraryFilter, &Route::Library(LibraryTab::Albums), false));
        assert!(!field_shown(Field::LibraryFilter, &Route::Home, false), "⌘[ from Library");
        assert!(field_shown(Field::LibrarySearch, &Route::LibrarySearch, false));
        assert!(!field_shown(Field::LibrarySearch, &Route::Library(LibraryTab::Playlists), false), "⌘[ from Library Search");
        assert!(!field_shown(Field::Search, &Route::LibrarySearch, false), "the two searches are separate fields");
        assert!(!field_shown(Field::LibraryFilter, &Route::LibrarySearch, false));
        assert!(field_shown(Field::Settings, &Route::Settings, false));
        assert!(!field_shown(Field::Settings, &Route::Settings, true), "lyrics over Settings");
        assert!(!field_shown(Field::Settings, &Route::Home, false), "⌘[ from Settings");
    }

    #[test]
    fn list_keys_stand_down_under_lyrics() {
        // Lyrics open: ↩ with a row selected (or the queue's cursor) does nothing
        assert_eq!(list_key(false, false, true), ListKey::Hidden);
        // The palette still works over lyrics
        assert_eq!(list_key(true, false, true), ListKey::Palette);
        assert_eq!(list_key(true, true, true), ListKey::Palette);
        // A field with the keyboard keeps its keys
        assert_eq!(list_key(false, true, true), ListKey::Field);
        assert_eq!(list_key(false, false, false), ListKey::List);
    }

    #[test]
    fn j_k_and_the_arrows_over_lyrics_step_lines_and_nothing_under_them() {
        // ↓ ↑ over lyrics get as far as `step` (see `arrow`), where j / k start
        assert_eq!(list_key(false, false, true), ListKey::Hidden);
        // There they go to the lines, wherever the keyboard was when lyrics
        // opened: the page, or the queue panel now hidden with it
        for queue in [false, true] {
            assert_eq!(step_key(false, true, false, queue), StepKey::Lines);
            // ⇧J / ⇧K (⇧↓ / ⇧↑) have nothing to extend over
            assert_eq!(step_key(false, true, true, queue), StepKey::Hidden);
        }
        // Only `Page` and `Queue` move a selection, and lyrics rule both out,
        // so the page's rows and the queue's stay as they were
        for menu in [false, true] {
            for extend in [false, true] {
                for queue in [false, true] {
                    let to = step_key(menu, true, extend, queue);
                    assert!(!matches!(to, StepKey::Page | StepKey::Queue), "{to:?} under lyrics");
                }
            }
        }
        // A menu open over lyrics (the bar's song) still takes the keys first
        assert_eq!(step_key(true, true, false, false), StepKey::Menu);
        // With lyrics shut, the rows as before
        assert_eq!(step_key(false, false, false, false), StepKey::Page);
        assert_eq!(step_key(false, false, true, true), StepKey::Queue);
        assert_eq!(step_key(true, false, false, true), StepKey::Menu);
    }
}
