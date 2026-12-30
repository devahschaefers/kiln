//! The window's root view: the start screen or a document, the toolbar, keys, the open dialog,
//! drag and drop, hand-offs from a second launch, and the render workers' events.

use crate::engine::Engine;
use crate::hud::FramePerf;
use crate::panels::Panel;
use crate::theme::{self, alpha};
use crate::tabs::Doc;
use crate::view::tip;
use crate::viewer::{PageDraw, Viewer, ZoomMode};
use folio_core::store::{Bookmark, DocKey, Recent, Thumb};
use folio_core::store_thread::{Cmd, Reply, StoreThread, QUIT_FLUSH};
use folio_engine::{Event, Link, LinkTarget, OpenError};
use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::{px as zpx, Button, ButtonVariant};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const TOOLBAR_H: f32 = 44.;
const KEY_CONTEXT: &str = "Folio";
/// The pages' column (and the start screen): the reading keys live here, not in any text field
const DOC_CONTEXT: &str = "FolioDoc";
/// The reading keys' scope: the pages' column, unless a text field inside it (the find bar) has
/// the keyboard. GPUI's `!` looks at the whole focus path, so any field anywhere wins.
const DOC_KEYS: &str = "FolioDoc && !Input";
/// The pages' column while Markup is on: the tools' one-letter keys
const MARKUP_CONTEXT: &str = "FolioDoc FolioMarkup";
const MARKUP_KEYS: &str = "FolioMarkup && !Input";
/// Logical px per wheel line
const LINE: f64 = 48.;
/// Arrow keys scroll this far
const ARROW: f64 = 64.;

/// Markup's tool `index` of `markup::Tool::KEYED` (its one-letter key)
#[derive(Clone, PartialEq, gpui_kit::Action)]
#[action(namespace = folio, no_json)]
pub struct MarkupTool {
    pub index: usize,
}

/// File ▸ Open Recent's `index`th document
#[derive(Clone, PartialEq, gpui_kit::Action)]
#[action(namespace = folio, no_json)]
pub struct OpenRecent {
    pub index: usize,
}

/// The Window menu's `index`th tab
#[derive(Clone, PartialEq, gpui_kit::Action)]
#[action(namespace = folio, no_json)]
pub struct SelectTab {
    pub index: usize,
}

actions!(
    folio,
    [
        NextTab,
        PreviousTab,
        CloseWindow,
        Open,
        Save,
        SaveAs,
        SaveCopy,
        ToggleMarkup,
        Undo,
        Redo,
        DeleteEdit,
        CopyPageImage,
        FocusNextControl,
        FocusPrevControl,
        CloseDocument,
        ZoomIn,
        ZoomOut,
        ActualSize,
        FitWidth,
        FitPage,
        PageDown,
        PageUp,
        LineDown,
        LineUp,
        ScrollLeft,
        ScrollRight,
        NextPage,
        PrevPage,
        FirstPage,
        LastPage,
        GoToPage,
        Back,
        Forward,
        ToggleSidebar,
        ShowThumbnails,
        ShowOutline,
        ShowBookmarks,
        ToggleBookmark,
        ToggleNight,
        ToggleHud,
        Dismiss,
        QuitFolio,
        Copy,
        SelectAll,
        Find,
        FindNext,
        FindPrevious,
        ExtendLeft,
        ExtendRight,
        ExtendUp,
        ExtendDown,
        OpenSettings,
        AskAI,
        ContinuousScroll,
        PageByPage,
        OnePage,
        TwoPages,
        TwoPagesCover,
        RotateLeft,
        RotateRight,
        Presentation,
        MinimizeWindow,
        ZoomWindow,
    ]
);

/// ⌘ on macOS, Ctrl elsewhere
const MOD: &str = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" };

fn binding<A: Action>(keys: &str, action: A, context: Option<&str>) -> KeyBinding {
    // Bound once at startup; the keymap wants 'static strings
    let keys: &'static str = Box::leak(keys.replace("secondary-", MOD).into_boxed_str());
    KeyBinding::new(keys, action, context)
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(bindings());
}

fn bindings() -> Vec<KeyBinding> {
    // Two scopes. The window's (`k`) holds what works wherever the keyboard is: open, quit,
    // zoom, find, settings. The document's (`d`) holds the reading keys (Space, arrows, Page Up,
    // Home, ⌘A, ⌘C…): the pages' column, which has the keyboard focus, and never while a text
    // field has it (the Ask field, the find bar, Go to Page, the key in Settings), so a field
    // gets every key typed into it (VERIFY-M4 H-1: Space in the Ask field paged the document).
    let k = Some(KEY_CONTEXT);
    let d = Some(DOC_KEYS);
    let mk = Some(MARKUP_KEYS);
    vec![
        // Markup's tools, one letter each, as in other editors (only while Markup is on and no
        // field has the keyboard): Select, Text, Highlight, Underline, Strike, Pen, Rectangle,
        // Oval, Line, Arrow, Note
        binding("v", MarkupTool { index: 0 }, mk),
        binding("t", MarkupTool { index: 1 }, mk),
        binding("h", MarkupTool { index: 2 }, mk),
        binding("u", MarkupTool { index: 3 }, mk),
        binding("s", MarkupTool { index: 4 }, mk),
        binding("p", MarkupTool { index: 5 }, mk),
        binding("r", MarkupTool { index: 6 }, mk),
        binding("o", MarkupTool { index: 7 }, mk),
        binding("l", MarkupTool { index: 8 }, mk),
        binding("a", MarkupTool { index: 9 }, mk),
        binding("n", MarkupTool { index: 10 }, mk),
        binding("secondary-o", Open, None),
        binding("secondary-s", Save, k),
        binding("secondary-shift-s", SaveAs, k),
        binding("secondary-shift-a", ToggleMarkup, k),
        // Marking up: never while a text field (a text box being typed in) has the keyboard
        binding("secondary-z", Undo, d),
        binding("secondary-shift-z", Redo, d),
        binding("backspace", DeleteEdit, d),
        binding("delete", DeleteEdit, d),
        binding("secondary-shift-c", CopyPageImage, d),
        binding("tab", FocusNextControl, None),
        binding("shift-tab", FocusPrevControl, None),
        binding("secondary-w", CloseDocument, k),
        binding("secondary-shift-w", CloseWindow, k),
        // The tabs, by both of the keys Mac apps have for them. ("Shift-[" reaches us as "{" on
        // some systems and as itself on others.)
        binding("ctrl-tab", NextTab, k),
        binding("ctrl-shift-tab", PreviousTab, k),
        binding("secondary-}", NextTab, k),
        binding("secondary-{", PreviousTab, k),
        binding("secondary-shift-]", NextTab, k),
        binding("secondary-shift-[", PreviousTab, k),
        binding("secondary-q", QuitFolio, None),
        binding("secondary-=", ZoomIn, k),
        binding("secondary-+", ZoomIn, k),
        binding("secondary-shift-=", ZoomIn, k),
        binding("secondary--", ZoomOut, k),
        binding("secondary-0", ActualSize, d),
        binding("secondary-8", FitWidth, d),
        binding("secondary-9", FitPage, d),
        binding("space", PageDown, d),
        binding("shift-space", PageUp, d),
        binding("pagedown", PageDown, d),
        binding("pageup", PageUp, d),
        binding("down", LineDown, d),
        binding("up", LineUp, d),
        binding("left", ScrollLeft, d),
        binding("right", ScrollRight, d),
        binding("alt-down", NextPage, d),
        binding("alt-up", PrevPage, d),
        binding("home", FirstPage, d),
        binding("end", LastPage, d),
        binding("secondary-up", FirstPage, d),
        binding("secondary-down", LastPage, d),
        // ⌘G is find's next match (or Go to Page when nothing is being found)
        binding("secondary-g", FindNext, k),
        binding("secondary-shift-g", FindPrevious, k),
        binding("secondary-alt-g", GoToPage, k),
        binding("secondary-c", Copy, d),
        binding("secondary-a", SelectAll, d),
        binding("secondary-f", Find, k),
        binding("shift-left", ExtendLeft, d),
        binding("shift-right", ExtendRight, d),
        binding("shift-up", ExtendUp, d),
        binding("shift-down", ExtendDown, d),
        binding("secondary-[", Back, d),
        binding("secondary-]", Forward, d),
        binding("alt-left", Back, d),
        binding("alt-right", Forward, d),
        binding("secondary-alt-s", ToggleSidebar, k),
        binding("secondary-alt-1", ShowThumbnails, k),
        binding("secondary-alt-2", ShowOutline, k),
        binding("secondary-alt-3", ShowBookmarks, k),
        binding("secondary-d", ToggleBookmark, d),
        binding("secondary-shift-n", ToggleNight, None),
        binding("f12", ToggleHud, None),
        binding("secondary-alt-shift-p", ToggleHud, None),
        binding("escape", Dismiss, None),
        binding("secondary-,", OpenSettings, None),
        binding("secondary-enter", AskAI, d),
        binding("secondary-1", ContinuousScroll, k),
        binding("secondary-2", PageByPage, k),
        // The page layouts in their menu's order (VERIFY-CLEAN4 L-6), Two Pages on ⌘3 as in
        // Preview (VERIFY-CLEAN5 N-1)
        binding("secondary-3", TwoPages, k),
        binding("secondary-4", TwoPagesCover, k),
        binding("secondary-5", OnePage, k),
        binding("secondary-l", RotateLeft, k),
        binding("secondary-r", RotateRight, k),
        binding("secondary-shift-f", Presentation, k),
        // The Window menu's key, as every Mac app has it (Ctrl+M is nothing special elsewhere)
        #[cfg(target_os = "macos")]
        binding("cmd-m", MinimizeWindow, None),
    ]
}

#[cfg(test)]
mod key_tests {
    // Not `super::*`: GPUI's `test` attribute would come in with it
    use super::{bindings, MOD};
    use gpui_kit::{KeyContext, Keystroke};

    fn stack(names: &[&str]) -> Vec<KeyContext> {
        names.iter().map(|n| KeyContext::parse(n).unwrap()).collect()
    }

    /// Which bindings fire for `key` with the keyboard in `contexts`
    fn fired(key: &str, contexts: &[KeyContext]) -> Vec<String> {
        // (parse wants a 'static string, as the keymap does)
        let key_str: &'static str = Box::leak(key.replace("secondary-", MOD).into_boxed_str());
        let typed = [Keystroke::parse(key_str).unwrap()];
        bindings()
            .iter()
            .filter(|b| b.match_keystrokes(&typed) == Some(false))
            .filter(|b| b.predicate().is_none_or(|p| p.depth_of(contexts).is_some()))
            .map(|b| format!("{key} → {}", b.action().name()))
            .collect()
    }

    /// VERIFY-M4 H-1: no app binding takes a key a text field uses while one has the keyboard,
    /// wherever the field is (the Ask panel, the find bar on the pages, Go to Page, Settings)
    #[test]
    fn text_fields_get_every_key_they_use() {
        let keys = [
            "space", "shift-space", "a", "z", "1", "0", "shift-a", "-", "=", ",", ".", "/", "backspace", "delete", "enter",
            "left", "right", "up", "down", "home", "end", "pageup", "pagedown", "shift-left", "shift-right", "shift-up",
            "shift-down", "shift-home", "shift-end", "alt-left", "alt-right", "secondary-a", "secondary-c", "secondary-v",
            "secondary-x", "secondary-z", "secondary-left", "secondary-right", "secondary-up", "secondary-down",
            "secondary-[", "secondary-]", "secondary-enter", "secondary-0", "v", "t", "h", "u", "s", "p", "r", "o", "l",
            "n",
        ];
        for fields in [
            &["Folio", "Input"][..],                      // the Ask field, Settings, Go to Page
            &["Folio", "FolioDoc", "Input"][..],          // the find bar, drawn on the pages
            &["Folio", "FolioDoc FolioMarkup", "Input"][..], // …with Markup on; a text box, a note
        ] {
            let fired: Vec<String> = keys.iter().flat_map(|k| fired(k, &stack(fields))).collect();
            assert!(fired.is_empty(), "with {fields:?} focused: {fired:?}");
        }
    }

    /// …and on the pages the reading keys still work
    #[test]
    fn the_pages_keep_their_keys() {
        let pages = stack(&["Folio", "FolioDoc"]);
        for (key, action) in [
            ("space", "PageDown"),
            ("pagedown", "PageDown"),
            ("home", "FirstPage"),
            ("down", "LineDown"),
            ("secondary-a", "SelectAll"),
            ("secondary-c", "Copy"),
            ("shift-right", "ExtendRight"),
            // Marking up's (a text box being typed in is a field: it keeps its own)
            ("secondary-z", "Undo"),
            ("secondary-shift-z", "Redo"),
            ("backspace", "DeleteEdit"),
            ("delete", "DeleteEdit"),
        ] {
            let f = fired(key, &pages);
            assert!(f.iter().any(|f| f.ends_with(action)), "{key}: {f:?}");
        }
        // Markup's tool letters: only with Markup on (reading keeps every letter free), and
        // the reading keys still work then
        let marking = stack(&["Folio", "FolioDoc FolioMarkup"]);
        for key in ["v", "t", "h", "u", "s", "p", "r", "o", "l", "a", "n"] {
            assert!(fired(key, &pages).is_empty(), "{key} while reading");
            let f = fired(key, &marking);
            assert_eq!(f.len(), 1, "{key}: {f:?}");
            assert!(f[0].ends_with("MarkupTool"), "{key}: {f:?}");
        }
        for (key, action) in [("space", "PageDown"), ("secondary-z", "Undo"), ("backspace", "DeleteEdit"), ("secondary-c", "Copy")] {
            assert!(fired(key, &marking).iter().any(|f| f.ends_with(action)), "{key} with Markup on");
        }
        // Window keys work anywhere, a field included
        for key in ["secondary-q", "secondary-o", "escape", "secondary-,", "secondary-f", "secondary-s", "secondary-shift-s", "secondary-shift-a"] {
            assert!(!fired(key, &stack(&["Folio", "Input"])).is_empty(), "{key}");
        }
        // …the tabs' too, and only they take them (⌘1–⌘5 stay the reading modes)
        for place in [&["Folio", "FolioDoc"][..], &["Folio", "Input"][..]] {
            for (key, action) in [
                ("ctrl-tab", "NextTab"),
                ("ctrl-shift-tab", "PreviousTab"),
                ("secondary-}", "NextTab"),
                ("secondary-{", "PreviousTab"),
                ("secondary-shift-]", "NextTab"),
                ("secondary-shift-[", "PreviousTab"),
                ("secondary-w", "CloseDocument"),
                ("secondary-shift-w", "CloseWindow"),
                ("secondary-1", "ContinuousScroll"),
                ("secondary-5", "OnePage"),
            ] {
                let f = fired(key, &stack(place));
                assert_eq!(f.len(), 1, "{key}: {f:?}");
                assert!(f[0].ends_with(action), "{key}: {f:?}");
            }
        }
    }
}

/// The menu bar (macOS shows it; elsewhere the keys are the same)
/// The menus; File ▸ Open Recent lists `recent` (file names; the newest first), and Window the
/// open `tabs` when there are several, the `front` one checked
pub fn menus(recent: &[String], tabs: &[String], front: usize) -> Vec<Menu> {
    let mut open_recent: Vec<MenuItem> =
        recent.iter().enumerate().map(|(index, name)| MenuItem::action(name.clone(), OpenRecent { index })).collect();
    if open_recent.is_empty() {
        open_recent.push(MenuItem::action("No Recent Documents", OpenRecent { index: usize::MAX }).disabled(true));
    }
    let mut close = vec![MenuItem::action("Close Window", CloseDocument)];
    let mut window = vec![MenuItem::action("Minimize", MinimizeWindow), MenuItem::action("Zoom", ZoomWindow)];
    if !tabs.is_empty() {
        close = vec![MenuItem::action("Close Tab", CloseDocument), MenuItem::action("Close Window", CloseWindow)];
        window.extend([
            MenuItem::separator(),
            MenuItem::action("Next Tab", NextTab),
            MenuItem::action("Previous Tab", PreviousTab),
            MenuItem::separator(),
        ]);
        window.extend(tabs.iter().enumerate().map(|(index, name)| MenuItem::action(name.clone(), SelectTab { index }).checked(index == front)));
    }
    let mut file = vec![
        MenuItem::action("Open…", Open),
        MenuItem::submenu(Menu::new("Open Recent").items(open_recent)),
        MenuItem::separator(),
        MenuItem::action("Save", Save),
        MenuItem::action("Save As…", SaveAs),
        MenuItem::separator(),
    ];
    file.append(&mut close);
    vec![
        kiln_ui::shell::app_menu("Folio", vec![MenuItem::action("Settings…", OpenSettings), MenuItem::separator()]),
        Menu::new("File").items(file),
        Menu::new("Edit").items(vec![
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
            MenuItem::separator(),
            MenuItem::action("Copy", Copy),
            MenuItem::action("Copy Page as Image", CopyPageImage),
            MenuItem::action("Select All", SelectAll),
            MenuItem::separator(),
            MenuItem::action("Find…", Find),
            MenuItem::action("Find Next", FindNext),
            MenuItem::action("Find Previous", FindPrevious),
            MenuItem::separator(),
            MenuItem::action("Ask", AskAI),
            MenuItem::separator(),
            MenuItem::action("Markup", ToggleMarkup),
        ]),
        Menu::new("View").items(vec![
            MenuItem::action("Actual Size", ActualSize),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::separator(),
            MenuItem::action("Fit Width", FitWidth),
            MenuItem::action("Fit Page", FitPage),
            MenuItem::separator(),
            MenuItem::action("Continuous Scroll", ContinuousScroll),
            MenuItem::action("Page by Page", PageByPage),
            MenuItem::separator(),
            MenuItem::action("Two Pages", TwoPages),
            MenuItem::action("Two Pages with Cover", TwoPagesCover),
            MenuItem::action("One Page", OnePage),
            MenuItem::separator(),
            MenuItem::action("Rotate Left", RotateLeft),
            MenuItem::action("Rotate Right", RotateRight),
            MenuItem::separator(),
            MenuItem::action("Presentation", Presentation),
            MenuItem::separator(),
            MenuItem::action("Thumbnails", ShowThumbnails),
            MenuItem::action("Outline", ShowOutline),
            MenuItem::action("Bookmarks", ShowBookmarks),
            MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
            MenuItem::separator(),
            MenuItem::action("Night Mode", ToggleNight),
            MenuItem::separator(),
            MenuItem::action("Performance HUD", ToggleHud),
        ]),
        Menu::new("Go").items(vec![
            MenuItem::action("Next Page", NextPage),
            MenuItem::action("Previous Page", PrevPage),
            MenuItem::action("First Page", FirstPage),
            MenuItem::action("Last Page", LastPage),
            MenuItem::separator(),
            MenuItem::action("Back", Back),
            MenuItem::action("Forward", Forward),
            MenuItem::separator(),
            MenuItem::action("Go to Page…", GoToPage),
            MenuItem::action("Bookmark This Page", ToggleBookmark),
        ]),
        Menu::new("Window").items(window),
    ]
}

/// Files to open (none: just come forward) and when the request began (the process start, or a
/// hand-off's sender's)
pub struct OpenRequest {
    pub paths: Vec<PathBuf>,
    pub t0: Instant,
}

/// What Folio was launched to open
pub struct FirstFiles {
    /// In the order of their tabs
    pub paths: Vec<PathBuf>,
    /// The one in front, which the workers were told to open before there was a window
    pub front: usize,
    pub t0: Instant,
    pub doc: folio_engine::DocId,
    pub guess: Option<crate::viewer::FirstGuess>,
}

pub struct FolioApp {
    pub(crate) focus: FocusHandle,
    /// The document in front (on the start screen, one with no viewer)
    pub doc: Doc,
    /// The other tabs' documents, and how many of them are to the left of the front one's
    pub others: Vec<Doc>,
    pub at: usize,
    /// The last tab's number
    pub(crate) tab_ids: u64,
    pub strip: crate::tabs::Strip,
    pub(crate) later: crate::tabs::Later,
    /// What waited for a save that's done: carried out once no tab stands in for another
    pub(crate) after: Option<crate::saving::Then>,
    /// Tabs whose edits the reader let go of while quitting, as they were then
    pub(crate) let_go: Vec<(u64, Option<u64>)>,
    pub engine: Engine,
    pub perf: Rc<RefCell<FramePerf>>,
    pub hud: bool,
    pub(crate) goto: Option<(Entity<InputState>, Subscription)>,
    /// Dragging the scrollbar's thumb: where in the thumb it was grabbed
    pub(crate) thumb_drag: Option<f64>,
    pub(crate) hover_bar: bool,
    /// The pointer's height over the scrollbar (the scrubber shows the page it would go to)
    pub(crate) scrub_y: Option<f64>,
    pub drop_hover: bool,
    /// The scrollbar and zoom pill show until these
    pub(crate) bar_until: Option<Instant>,
    pub(crate) zoom_pill_until: Option<Instant>,
    /// Shown in the zoom pill instead of the zoom (bookmarked, night mode)
    notice: Option<&'static str>,
    /// How the last Copy Page as Image went (what the reader was told), for scripts
    pub(crate) copied_image: Option<String>,
    pub(crate) message: Option<crate::message::Message>,
    hide_timer: Option<Task<()>>,
    /// Pumps the viewer when its plan can change with no input or worker event (a fling or zoom
    /// gesture settling, a stuck worker, a retry): see `Viewer::next_wake`
    wake: Option<(Instant, Task<()>)>,
    pub dev: crate::dev::Dev,
    /// What Folio remembers between runs, written on its own thread: nothing here waits on it
    pub(crate) store: StoreThread,
    /// Settings changed before the store answered (it can wait out another process's lock):
    /// they win over what it remembered (VERIFY-CLEAN3 M-1: a key connected meanwhile was
    /// forgotten when the remembered settings arrived)
    early_settings: Option<HashMap<String, String>>,
    /// The last lookup asked of the store (`Doc::open_id`)
    pub(crate) opens: u64,
    /// Ask AI: its settings and the key once read (each document has its own panel)
    pub ai: crate::ask::Ai,
    /// Night mode: the pages dimmed
    pub night: bool,
    /// The link under the pointer, and the one a press began on
    pub hover_link: Option<(usize, Link)>,
    pub(crate) press_link: Option<Link>,
    /// Where the pages' canvas is in the window (last paint)
    pages_origin: Rc<Cell<(f32, f32)>>,
    /// The start screen's recent documents
    pub(crate) recents: Vec<RecentCard>,
    /// File ▸ Open Recent's documents (those still there), newest first
    recent_paths: Vec<PathBuf>,
    /// And their names
    recent_names: Vec<String>,
    /// The toolbar's Open menu (Open…, and the recent documents), open at this point
    pub file_menu: Option<Point<Pixels>>,
    /// Presentation, while it's on: what it changed
    pub present: Option<crate::view::Present>,
    /// The View menu, open at this point of the window
    pub view_menu: Option<Point<Pixels>>,
    /// What the window's title was last set to
    pub win_title: SharedString,
    /// Where the window is (when it last moved or changed size)
    win_bounds: Option<WindowBounds>,
    pub updates: Entity<kiln_app_updates::AppUpdates>,
    /// Where "Update ready" was last painted (for scripts)
    pub update_pill_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

/// A document on the start screen
pub(crate) struct RecentCard {
    key: DocKey,
    path: PathBuf,
    title: SharedString,
    meta: SharedString,
    pub(crate) img: Option<(Arc<RenderImage>, u32, u32)>,
    missing: bool,
}

/// Where the store lives: `FOLIO_STORE`, else Folio's data folder
pub fn store_path() -> PathBuf {
    kiln_core::env::path("FOLIO_STORE").unwrap_or_else(|| crate::DIRS.data_dir().join("folio.sqlite"))
}

/// The engine, and what its workers say
pub type EngineParts = (Engine, UnboundedReceiver<Event>);
/// The store's thread and its answers
pub type StoreParts = (StoreThread, UnboundedReceiver<Reply>);

fn now_ms() -> i64 {
    kiln_core::time::now_ms()
}

/// "just now", "5 min ago", "3 h ago", "yesterday", "4 days ago", …
pub(crate) fn ago(ms: i64) -> String {
    let s = ((now_ms() - ms) / 1000).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ if s < 14 * 86_400 => format!("{} days ago", s / 86_400),
        _ if s < 60 * 86_400 => format!("{} weeks ago", s / (7 * 86_400)),
        _ => format!("{} months ago", s / (30 * 86_400)),
    }
}

/// Dark chrome when the system is dark (FOLIO_APPEARANCE=light|dark overrides it) or night
/// mode is on; re-installs the theme when that changes. True if it changed.
fn follow_appearance(night: bool, cx: &mut App) -> bool {
    let system = match kiln_core::env::value("FOLIO_APPEARANCE").as_deref() {
        Some("dark") => true,
        Some("light") => false,
        _ => matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    let dark = system || night;
    if dark == theme::is_dark() {
        return false;
    }
    theme::set_dark(dark);
    theme::install(cx);
    true
}

impl FolioApp {
    pub fn new(
        engine: EngineParts,
        handoffs: UnboundedReceiver<OpenRequest>,
        first: Option<FirstFiles>,
        store: StoreParts,
        updater: Option<kiln_app_updates::Updater>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::trace(format_args!("root view"));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        follow_appearance(false, cx);
        let subs = vec![
            cx.observe_window_appearance(window, |this, _, cx| {
                if follow_appearance(this.night, cx) {
                    cx.notify();
                }
            }),
            // Kept at quit, for the next launch (`place`)
            cx.observe_window_bounds(window, |this, window, _| this.win_bounds = Some(window.window_bounds())),
        ];
        let mut tasks = Vec::new();
        // What the workers have already said (the first file was opened while the window was
        // being made) goes into the first frame
        let (engine, mut events) = engine;
        let mut early = Vec::new();
        while let Ok(ev) = events.try_recv() {
            early.push(ev);
        }
        // The workers' events, a batch at a time
        tasks.push(cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                let mut batch = vec![ev];
                while let Ok(ev) = events.try_recv() {
                    batch.push(ev);
                }
                if this.update(cx, |this, cx| this.on_events(batch, cx)).is_err() {
                    break;
                }
            }
        }));
        // Files from a second launch
        tasks.push(cx.spawn_in(window, async move |this, cx| {
            let mut handoffs = handoffs;
            while let Some(req) = handoffs.next().await {
                let mut paths = req.paths;
                // Several files chosen in the Finder come one by one, at once
                while let Ok(more) = handoffs.try_recv() {
                    paths.extend(more.paths);
                }
                let ok = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    this.open_paths(paths, req.t0, cx);
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
        // The first file was sent to the workers before the window existed
        let (mut more, mut before) = (Vec::new(), 0);
        let viewer = first.map(|mut first| {
            let mut v = Viewer::new(first.doc, first.paths.remove(first.front), first.t0);
            v.guess = first.guess;
            (more, before) = (first.paths, first.front);
            v
        });
        let mut doc = Doc::new(1);
        doc.viewer = viewer;
        // What the store has answered already (it had the window's making to open) goes into
        // the first frame; later answers come as they come
        let (store, mut replies) = store;
        let mut early_replies = Vec::new();
        while let Ok(r) = replies.try_recv() {
            early_replies.push(r);
        }
        tasks.push(cx.spawn(async move |this, cx| {
            while let Some(r) = replies.next().await {
                if this.update(cx, |this, cx| this.on_store(r, cx)).is_err() {
                    break;
                }
            }
        }));
        crate::trace(format_args!("store: {} answers ready", early_replies.len()));
        // Where the reader is gets saved now and then, and when Folio quits
        tasks.push(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let r = this.update(cx, |this, _| {
                // Not while the view moves: a write is a few ms the frames shouldn't pay for
                if this.doc.viewer.as_ref().is_some_and(|v| v.moved_at.elapsed() > Duration::from_millis(800) && !v.animating()) {
                    this.save_place();
                }
            });
            if r.is_err() {
                break;
            }
        }));
        // The system asking Folio to quit (macOS: the Dock, logging out) asks about edits too
        if let Some(mut rx) = kiln_ui::quit::requests() {
            tasks.push(cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while rx.next().await.is_some() {
                    if this.update(cx, |this, cx| this.guard(crate::saving::Then::Quit, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        // Closing the window (Folio quits with it) asks first if there are edits
        {
            let me = cx.entity().downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                me.update(cx, |this, cx| {
                    if this.unsettled(cx) {
                        this.guard(crate::saving::Then::Quit, cx);
                        false
                    } else {
                        true
                    }
                })
                .unwrap_or(true)
            });
        }
        let subs = {
            let mut subs = subs;
            subs.push(cx.on_app_quit(|this, cx| {
                if let Some(b) = this.win_bounds {
                    crate::place::remember(b);
                }
                // (The tabs behind saved theirs as they were left)
                this.save_place();
                this.save_thumb(true);
                // An answer still coming, in any tab, is kept as far as it got
                let ids: Vec<u64> = this.docs().map(|d| d.id).collect();
                for id in ids {
                    this.in_doc(id, |this| this.ask_stop(cx));
                }
                this.remove_private();
                // A locked store mustn't hold up quitting: what isn't written by then is lost
                let t = Instant::now();
                if !this.store.flush(QUIT_FLUSH) {
                    log::warn!("store: the last writes weren't done in {} ms; given up", QUIT_FLUSH.as_millis());
                }
                crate::trace(format_args!("store flushed in {:.1} ms", t.elapsed().as_secs_f64() * 1000.));
                async {}
            }));
            subs
        };
        let updates = crate::updates::start(updater, window, cx);
        Self::follow_updates(&updates, cx);
        let mut app = FolioApp {
            focus,
            doc,
            others: Vec::new(),
            at: 0,
            tab_ids: 1,
            strip: Default::default(),
            later: Default::default(),
            after: None,
            let_go: Vec::new(),
            engine,
            perf: Rc::new(RefCell::new(FramePerf::new())),
            hud: kiln_core::env::flag("FOLIO_HUD"),
            goto: None,
            thumb_drag: None,
            hover_bar: false,
            scrub_y: None,
            drop_hover: false,
            bar_until: None,
            zoom_pill_until: None,
            notice: None,
            copied_image: None,
            message: None,
            hide_timer: None,
            wake: None,
            dev: crate::dev::Dev::from_env(),
            store,
            early_settings: Some(HashMap::new()),
            opens: 0,
            ai: crate::ask::Ai::new(),
            night: false,
            hover_link: None,
            press_link: None,
            pages_origin: Rc::new(Cell::new((0., 0.))),
            recents: Vec::new(),
            recent_paths: Vec::new(),
            recent_names: Vec::new(),
            file_menu: None,
            _tasks: tasks,
            present: None,
            view_menu: None,
            win_title: SharedString::default(),
            win_bounds: None,
            updates,
            update_pill_bounds: Default::default(),
            _subs: subs,
        };
        if let Some(p) = app.doc.viewer.as_ref().map(|v| v.path.clone()) {
            app.doc.markup.reset(Some(&p));
        }
        if app.doc.viewer.is_none() {
            // Started without a file: every open measured is a hand-off or a later open
            app.dev.launches = 1;
        }
        // main asked for the first file's entry (id 0) or the recents
        for r in early_replies {
            app.on_store(r, cx);
        }
        if !early.is_empty() {
            app.on_events(early, cx);
        }
        app.open_behind(more, before, cx);
        app.dev_start(window, cx);
        // What saves is started once the first page is there (or there is none to wait for)
        cx.spawn(async move |this, cx| {
            for _ in 0..100 {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                match this.update(cx, |this, _| this.doc.viewer.as_ref().is_none_or(|v| v.times.first_sharp_ms.is_some() || v.error.is_some())) {
                    Ok(false) => {}
                    Ok(true) => break,
                    Err(_) => return,
                }
            }
            this.update(cx, |this, _| this.engine.have_saver()).ok();
        })
        .detach();
        app
    }

    fn on_events(&mut self, batch: Vec<Event>, cx: &mut Context<Self>) {
        // The tabs the events are about, besides the front one
        let mut touched: Vec<u64> = Vec::new();
        for ev in batch {
            let doc = self.engine.on_event(&ev);
            match ev {
                // (Savers': see saves_answered)
                Event::Saved { .. } => {}
                Event::Died { worker, .. } if worker >= crate::saver::SAVERS => {}
                Event::Died { worker, life } => {
                    let tabs: Vec<u64> = self.docs().map(|d| d.id).collect();
                    for tab in tabs {
                        self.in_doc(tab, |this| {
                            this.doc.markup.forget_asked();
                            if let Some(v) = this.doc.viewer.as_mut() {
                                v.on_event(Event::Died { worker, life }, &mut this.engine);
                            }
                        });
                    }
                }
                ev => {
                    let Some(tab) = doc.and_then(|d| self.tab_of(d)) else { continue };
                    if tab != self.doc.id && !touched.contains(&tab) {
                        touched.push(tab);
                    }
                    self.in_doc(tab, |this| match ev {
                        Event::Lifted { page, items, .. } => this.on_lifted(page, items),
                        ev => {
                            if let Some(v) = this.doc.viewer.as_mut() {
                                v.on_event(ev, &mut this.engine);
                            }
                        }
                    });
                }
            }
        }
        self.saves_answered(cx);
        for tab in touched {
            self.in_doc(tab, |this| {
                this.unlock_answered();
                this.events_done(cx);
            });
        }
        self.events_done(cx);
        // (Only the front one's answer moves the keyboard)
        if self.unlock_answered() {
            self.later.focus = true;
        }
        self.save_thumb(false);
        self.take_gave_up(cx);
        self.run_after(cx);
        self.arm(cx);
        cx.notify();
    }

    /// After events about the document: plan again, and do what waited for its text
    fn events_done(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.doc.viewer.as_mut() {
            v.pump(&mut self.engine);
        }
        self.find_fresh(cx);
        if self.copy_pending() {
            self.retry_copy(cx);
        }
        if let Some((page, n)) = self.doc.viewer.as_mut().and_then(|v| v.clipped.take()) {
            self.tell(
                format!(
                    "Page {} has more text than Folio reads (its first {} characters): the last {} can't be selected or found.",
                    page + 1,
                    fmt_n(folio_engine::text::MAX_CHARS),
                    fmt_n(n as usize)
                ),
                cx,
            );
        }
    }

    // --- what is remembered -------------------------------------------------------------------

    /// An answer from the store
    fn on_store(&mut self, r: Reply, cx: &mut Context<Self>) {
        match r {
            Reply::Ready { mut settings, set_aside, failed } => {
                settings.extend(self.early_settings.take().unwrap_or_default());
                self.set_night(settings.get("night").map(String::as_str) == Some("1"), cx);
                // The environment (scripted runs) wins over what was remembered
                if std::env::var_os("FOLIO_REDUCE_MOTION").is_none() {
                    crate::theme::set_reduce_motion(settings.get("reduce_motion").map(String::as_str) == Some("1"));
                }
                self.ai.load(&settings);
                if let Some(w) = settings.get("ask_w").and_then(|w| w.parse::<f32>().ok()) {
                    self.doc.ask.w = w.clamp(crate::ask::PANEL_MIN, crate::ask::PANEL_MAX);
                }
                if let Some(w) = settings.get("sidebar_w").and_then(|w| w.parse::<f32>().ok()) {
                    self.doc.sidebar.panel_w = w.clamp(crate::panels::PANEL_MIN, crate::panels::PANEL_MAX);
                    self.doc.sidebar.fit_w = self.doc.sidebar.panel_w;
                }
                let readable = set_aside.is_none() && failed.is_none();
                if let Some(p) = set_aside {
                    log::warn!("store: couldn't read it; set aside as {} and started afresh", p.display());
                    self.tell(
                        "Folio couldn't read what it remembered about your documents, so it set that aside and \
                         started afresh. Your PDFs are untouched.",
                        cx,
                    );
                } else if failed.is_some() {
                    self.tell("Folio can't keep your place or bookmarks this time.", cx);
                }
                self.updates.update(cx, |updates, cx| if readable { updates.report_data_open(cx) } else { updates.report_data_unreadable(cx) });
            }
            Reply::Opened { id, key, state, bookmarks, has_thumb } => {
                let Some(tab) = self.tab_where(|d| d.viewer.is_some() && d.open_id == id) else { return };
                self.in_doc(tab, |this| this.on_opened_entry(key, state, bookmarks, has_thumb));
                // It's the newest now: File ▸ Open Recent shows it first
                self.store.send(Cmd::Recents { limit: 8 });
                crate::trace(format_args!("store answered for the document"));
            }
            Reply::Chats { id, hits } => {
                let tab = self.tab_where(|d| d.ask.history.as_ref().is_some_and(|h| h.asked == id));
                tab.and_then(|tab| self.in_doc(tab, |this| this.on_chats(id, hits, cx)));
                return;
            }
            Reply::Chat { id, chat } => {
                let tab = self.tab_where(|d| d.ask.loading == Some(id));
                tab.and_then(|tab| self.in_doc(tab, |this| this.on_chat(id, chat, cx)));
                return;
            }
            Reply::Signatures(list) => return self.on_signatures(list, cx),
            Reply::Recents(list) => {
                // File ▸ Open Recent follows the list
                let here: Vec<&Recent> = list.iter().filter(|(_, here)| *here).map(|(r, _)| r).collect();
                self.recent_paths = here.iter().map(|r| r.path.clone()).collect();
                let names: Vec<String> = here.iter().map(|r| r.title.clone()).collect();
                self.recent_names = names;
                self.refresh_menus(cx);
                if self.doc.viewer.is_some() {
                    return;
                }
                let old = std::mem::take(&mut self.recents);
                self.perf.borrow_mut().drops.extend(old.into_iter().filter_map(|r| r.img.map(|i| i.0)));
                self.recents = list
                    .into_iter()
                    .map(|(r, here)| {
                        let img = r.thumb.and_then(|t| {
                            let buf = image::RgbaImage::from_raw(t.w, t.h, t.bgra)?;
                            Some((Arc::new(RenderImage::new([image::Frame::new(buf)])), t.w, t.h))
                        });
                        let pages = if r.pages == 1 {
                            "1 page".to_string()
                        } else if r.pages > 0 {
                            format!("{} pages", fmt_n(r.pages as usize))
                        } else {
                            String::new()
                        };
                        let when = ago(r.opened_at);
                        let meta = if pages.is_empty() { when } else { format!("{pages} · {when}") };
                        RecentCard { key: r.key, missing: !here, path: r.path, title: r.title.into(), meta: meta.into(), img }
                    })
                    .collect();
            }
        }
        cx.notify();
    }

    /// The store's entry for the document: the reader is put back where they were
    fn on_opened_entry(&mut self, key: DocKey, state: Option<folio_core::store::DocState>, bookmarks: Vec<Bookmark>, has_thumb: bool) {
        self.doc.doc_key = Some(key);
        self.doc.bookmarks = bookmarks;
        self.doc.thumb_saved = has_thumb;
        let (Some(st), Some(v)) = (state, self.doc.viewer.as_mut()) else { return };
        // Late (the reader may have moved meanwhile): only a view still where it opened is put
        // back
        if v.restore_place(st.clone()) {
            match st.panel.as_deref().and_then(Panel::parse) {
                Some(p) => {
                    self.doc.sidebar.panel = p;
                    self.doc.sidebar.set_open(true, false);
                }
                None => self.doc.sidebar.set_open(false, false),
            }
        }
        self.doc.saved = Some(st);
    }

    /// A document is opening: ask the store for its entry (the answer puts the reader back where
    /// they were and shows its bookmarks)
    pub(crate) fn remember_open(&mut self) {
        self.doc.doc_key = None;
        self.doc.saved = None;
        self.doc.thumb_saved = false;
        self.doc.bookmarks.clear();
        let Some(v) = self.doc.viewer.as_ref() else { return };
        self.opens += 1;
        self.doc.open_id = self.opens;
        self.store.send(Cmd::Open { id: self.doc.open_id, path: v.path.clone(), title: v.title.to_string() });
    }

    /// Save where the reader is, if it changed
    pub fn save_place(&mut self) {
        let Some(v) = self.doc.viewer.as_ref() else { return };
        if !v.opened {
            return;
        }
        let st = v.state(self.doc.sidebar.remembered());
        if self.doc.saved.as_ref() == Some(&st) {
            return;
        }
        // Before the store has found the document: by the id it was asked for with
        self.store.send(match self.doc.doc_key {
            Some(key) => Cmd::Save { key, state: st.clone() },
            None => Cmd::SaveOpened { id: self.doc.open_id, state: st.clone() },
        });
        self.doc.saved = Some(st);
    }

    /// The first page's preview, for the start screen. `leaving`: the document is closing, so
    /// a sharp first page will do if it never had a preview (made small on the store's thread).
    /// Not in night mode: the start screen shows pages as they are. Never one of a document that
    /// asked for a password: its pages are only for who knows it.
    pub(crate) fn save_thumb(&mut self, leaving: bool) {
        if self.doc.thumb_saved || self.night || self.doc.password.is_some() || self.doc.unlock.is_some() {
            return;
        }
        let Some(v) = self.doc.viewer.as_ref() else { return };
        if !v.opened {
            return;
        }
        let pages = v.pages as u32;
        let make: Box<dyn FnOnce() -> Option<Thumb> + Send> = match v.preview(0) {
            Some(pic) => {
                let (img, w, h) = (pic.img.clone(), pic.w, pic.h);
                Box::new(move || Some(Thumb { w, h, bgra: img.as_bytes(0)?.to_vec() }))
            }
            None if leaving => {
                let Some(pic) = v.sharp_pic(0) else { return };
                let (img, pw, ph) = (pic.img.clone(), pic.w, pic.h);
                let (w, h) = folio_core::scheduler::preview_size(&v.layout, 0, &v.cfg);
                Box::new(move || {
                    let buf = image::RgbaImage::from_raw(pw, ph, img.as_bytes(0)?.to_vec())?;
                    // Channel order doesn't matter to a resize: BGRA stays BGRA
                    let small = image::imageops::thumbnail(&buf, w, h);
                    Some(Thumb { w, h, bgra: small.into_raw() })
                })
            }
            None => return,
        };
        self.doc.thumb_saved = true;
        self.store.send(match self.doc.doc_key {
            Some(key) => Cmd::Thumb { key, pages, make },
            None => Cmd::ThumbOpened { id: self.doc.open_id, pages, make },
        });
    }

    pub(crate) fn load_recents(&mut self) {
        self.store.send(Cmd::Recents { limit: 8 });
    }

    fn forget_recent(&mut self, key: DocKey, cx: &mut Context<Self>) {
        if let Some(i) = self.recents.iter().position(|r| r.key == key) {
            let r = self.recents.remove(i);
            self.perf.borrow_mut().drops.extend(r.img.map(|i| i.0));
        }
        self.store.send(Cmd::Forget { key });
        self.load_recents();
        cx.notify();
    }

    /// Bookmark the page (the current one if `None`), or remove its bookmark
    pub fn toggle_bookmark(&mut self, page: Option<usize>, cx: &mut Context<Self>) {
        let (Some(key), Some(v)) = (self.doc.doc_key, self.doc.viewer.as_ref()) else { return };
        if !v.opened {
            return;
        }
        let page = page.unwrap_or_else(|| v.current_page()) as u32;
        // Named for the outline entry the page is in, if there is one (the panel names it again
        // from the outline as it draws, in case this was before the outline came in)
        let label = outline_title(v, page).unwrap_or_else(|| format!("Page {}", fmt_n(page as usize + 1)));
        let on = match self.doc.bookmarks.iter().position(|b| b.page == page) {
            Some(i) => {
                self.doc.bookmarks.remove(i);
                false
            }
            None => {
                let at = self.doc.bookmarks.partition_point(|b| b.page < page);
                self.doc.bookmarks.insert(at, Bookmark { page, label: label.clone() });
                true
            }
        };
        self.store.send(Cmd::Bookmark { key, page, label, on });
        self.notice(if on { "Bookmarked" } else { "Bookmark removed" }, cx);
        cx.notify();
    }

    pub fn toggle_night(&mut self, cx: &mut Context<Self>) {
        self.set_night(!self.night, cx);
        self.remember_setting("night", if self.night { "1" } else { "0" }.into());
        self.notice(if self.night { "Night mode" } else { "Night mode off" }, cx);
        cx.notify();
    }

    pub fn toggle_reduce_motion(&mut self, cx: &mut Context<Self>) {
        let on = !crate::theme::reduce_motion();
        crate::theme::set_reduce_motion(on);
        self.remember_setting("reduce_motion", if on { "1" } else { "0" }.into());
        self.notice(if on { "Reduce motion" } else { "Motion on" }, cx);
        cx.notify();
    }

    pub(crate) fn remember_setting(&mut self, name: &str, value: String) {
        if let Some(early) = self.early_settings.as_mut() {
            early.insert(name.to_string(), value.clone());
        }
        self.store.send(Cmd::Setting { name: name.into(), value });
    }

    /// Night mode: pages in its look (asked for again; what's shown stays until they come) and
    /// dark chrome
    fn set_night(&mut self, on: bool, cx: &mut Context<Self>) {
        self.night = on;
        if let Some(v) = self.doc.viewer.as_mut() {
            v.set_night(on, &mut self.engine);
        }
        follow_appearance(on, cx);
        self.arm(cx);
    }

    pub fn show_panel(&mut self, panel: Option<Panel>, animate: bool, cx: &mut Context<Self>) {
        if self.doc.viewer.is_none() {
            return;
        }
        // Hidden for the Ask panel in a narrow window: asking for it shows it, and Ask steps
        // aside (as Preview's sidebar wins), rather than switching off a panel no one can see
        let hidden = self.doc.sidebar.open && self.doc.sidebar.squeezed && panel.is_none_or(|p| p == self.doc.sidebar.panel);
        if !hidden {
            self.doc.sidebar.show(panel, animate);
        }
        if self.doc.sidebar.open {
            self.doc.sidebar.first = true;
        }
        cx.notify();
    }

    /// A short notice in the pill at the bottom of the pages
    pub(crate) fn notice(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.notice = Some(text);
        self.zoom_pill_until = Some(Instant::now() + Duration::from_millis(1100));
        self.schedule_hide(cx);
    }

    pub(crate) fn go_back(&mut self, back: bool, cx: &mut Context<Self>) {
        self.with_viewer(cx, |v| {
            v.go_back(back);
        });
    }

    /// Set the wake timer for the viewer's next deadline (an earlier one already set stays: it
    /// re-arms when it fires)
    fn arm(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(at) = self.docs().filter_map(|d| d.viewer.as_ref()).filter_map(|v| v.next_wake(now)).min() else {
            self.wake = None;
            return;
        };
        if self.wake.as_ref().is_some_and(|(t, _)| *t > now && *t <= at) {
            return;
        }
        let wait = at - now;
        self.wake = Some((
            at,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| this.on_wake(cx)).ok();
            }),
        ));
    }

    /// A deadline passed: plan again (no redraw needed: whatever this asks for redraws when it
    /// arrives)
    fn on_wake(&mut self, cx: &mut Context<Self>) {
        self.wake = None;
        // (A tab behind has only what it had asked for to look after)
        for v in std::iter::once(&mut self.doc).chain(self.others.iter_mut()).filter_map(|d| d.viewer.as_mut()) {
            v.pump(&mut self.engine);
        }
        self.arm(cx);
    }

    pub(crate) fn prompt_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| match rx.await {
            Ok(Ok(Some(paths))) => {
                this.update(cx, |this, cx| this.open_paths(paths, Instant::now(), cx)).ok();
            }
            Ok(Ok(None)) => {}
            r => {
                no_chooser(match r {
                    Ok(Err(e)) => Some(e.to_string()),
                    _ => None,
                });
                this.update(cx, |this, cx| this.tell("No file chooser could open. Drop a PDF on the window instead.", cx)).ok();
            }
        })
        .detach();
    }

    /// The toolbar's Open button: the chooser, or a menu of it and the recent documents
    pub(crate) fn toggle_file_menu(&mut self, x: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_menu.take().is_some() {
        } else if self.recent_paths.is_empty() {
            self.prompt_open(window, cx);
        } else {
            self.file_menu = Some(point(px(x.max(8.)), zpx(TOOLBAR_H + 4.)));
        }
        cx.notify();
    }

    pub(crate) fn recent_names(&self) -> &[String] {
        &self.recent_names
    }

    /// Open Recent's `index`th document (the menu bar's and the toolbar's)
    pub(crate) fn open_recent(&mut self, index: usize, cx: &mut Context<Self>) {
        self.file_menu = None;
        if let Some(p) = self.recent_paths.get(index).cloned() {
            self.open_path(p, Instant::now(), cx);
        }
    }

    pub fn file_menu_el(&self, max_h: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.file_menu?;
        let mut menu = kiln_ui::ContextMenu::new(at, max_h).w(px(280.)).child(
            kiln_ui::PopoverItem::new("file-open", false)
                .gap(px(9.))
                .child(svg().path("icons/folio/open.svg").size(px(15.)).flex_none().text_color(theme::ink_muted()))
                .child("Open\u{2026}")
                .child(div().ml_auto().pl(px(20.)).text_color(theme::ink_subtle()).child(crate::view::keys("\u{2318}O", "Ctrl+O")))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.file_menu = None;
                    this.prompt_open(window, cx);
                })),
        );
        menu = menu.child(kiln_ui::PopoverDivider::new());
        for (i, name) in self.recent_names.iter().enumerate().take(10) {
            menu = menu.child(
                kiln_ui::PopoverItem::new(SharedString::from(format!("file-recent-{i}")), false)
                    .gap(px(9.))
                    .child(svg().path("icons/folio/page.svg").size(px(15.)).flex_none().text_color(theme::ink_muted()))
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_recent(i, cx))),
            );
        }
        Some(menu.into_any_element())
    }

    /// File ▸ Save a Copy…: the PDF as it is, somewhere else (Folio never changes the file)
    pub(crate) fn save_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return };
        let from = v.path.clone();
        let dir = from.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = from.file_stem().map_or("Document".into(), |s| s.to_string_lossy().into_owned());
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{stem} copy.pdf")));
        cx.spawn_in(window, async move |this, cx| {
            let to = match rx.await {
                Ok(Ok(Some(to))) => to,
                Ok(Ok(None)) => return,
                r => {
                    no_chooser(match r {
                        Ok(Err(e)) => Some(e.to_string()),
                        _ => None,
                    });
                    this.update(cx, |this, cx| this.tell("No file chooser could open, so nothing was saved.", cx)).ok();
                    return;
                }
            };
            let job = {
                let (from, to) = (from.clone(), to.clone());
                cx.background_executor().spawn(async move { copy_file(&from, &to) })
            };
            let r = job.await;
            this.update(cx, |this, cx| match r {
                Ok(()) => this.notice("Copy saved", cx),
                Err(e) => this.tell(format!("Folio couldn't save the copy: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Edit ▸ Copy Page as Image: the page the reader is on, as sharp as it's shown, as a PNG
    pub fn copy_page_image(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return };
        let page = v.current_page();
        let Some(pic) = v.sharp_pic(page).or_else(|| v.preview(page)) else {
            self.notice("The page isn't drawn yet", cx);
            return;
        };
        let (img, w, h) = (pic.img.clone(), pic.w, pic.h);
        let Some(bgra) = img.as_bytes(0).map(<[u8]>::to_vec) else { return };
        self.copied_image = None;
        let job = cx.background_executor().spawn(async move {
            let png = page_png(bgra, w, h)?;
            // Linux: GPUI's clipboard holds only text, so the desktop's tool takes the PNG
            #[cfg(target_os = "linux")]
            return Some((crate::clip::png(&png), png));
            #[cfg(not(target_os = "linux"))]
            Some((crate::clip::Copied::Done, png))
        });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            this.update(cx, |this, cx| {
                let copied = match r {
                    Some((copied, _png)) => {
                        #[cfg(not(target_os = "linux"))]
                        cx.write_to_clipboard(ClipboardItem::new_image(&gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, _png)));
                        copied
                    }
                    None => crate::clip::Copied::Failed("the page couldn't be made into a PNG".into()),
                };
                if copied == crate::clip::Copied::Done {
                    this.notice("Page copied as an image", cx);
                } else {
                    this.tell(crate::clip::said(&copied), cx);
                }
                this.copied_image = Some(crate::clip::said(&copied));
            })
            .ok();
        })
        .detach();
    }

    pub fn with_viewer(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Viewer)) {
        if let Some(v) = self.doc.viewer.as_mut() {
            f(v);
            v.pump(&mut self.engine);
            cx.notify();
        }
    }

    pub(crate) fn show_bar(&mut self, cx: &mut Context<Self>) {
        self.bar_until = Some(Instant::now() + Duration::from_millis(1200));
        self.schedule_hide(cx);
    }

    pub(crate) fn show_zoom(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        self.zoom_pill_until = Some(Instant::now() + Duration::from_millis(900));
        self.schedule_hide(cx);
        self.arm(cx);
    }

    /// Redraw once the transient chrome (scrollbar, zoom pill) is due to go
    pub(crate) fn schedule_hide(&mut self, cx: &mut Context<Self>) {
        let until = [self.bar_until, self.zoom_pill_until, self.doc.sidebar.bar_until].into_iter().flatten().max();
        let Some(until) = until else { return };
        // Wake as the fade-out begins (`fade_out` asks for its frames from there), and when it's due
        let total = until.saturating_duration_since(Instant::now()) + Duration::from_millis(20);
        let first = total.saturating_sub(theme::motion(Duration::from_millis(260)) + Duration::from_millis(20));
        self.hide_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(first).await;
            this.update(cx, |_, cx| cx.notify()).ok();
            cx.background_executor().timer(total - first).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
    }

    // --- input ----------------------------------------------------------------------------------

    fn on_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (fx, fy) = self.in_pages(ev.position);
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let mut zoomed = false;
        if ev.modifiers.platform || ev.modifiers.control {
            // Zoom around the pointer: a wheel notch is 10 %, a trackpad's pixels finer
            let dy = match ev.delta {
                ScrollDelta::Lines(d) => d.y as f64 * 0.10,
                ScrollDelta::Pixels(d) => f64::from(f32::from(d.y)) * 0.004,
            };
            v.zoom_by((1. + dy.clamp(-0.5, 0.5)).max(0.2), fx, fy);
            zoomed = true;
        } else {
            match ev.delta {
                ScrollDelta::Lines(d) => {
                    let (mut dx, mut dy) = (-(d.x as f64) * LINE, -(d.y as f64) * LINE);
                    if ev.modifiers.shift && dx == 0. {
                        (dx, dy) = (dy, 0.);
                    }
                    if dx != 0. {
                        v.scroll_by(dx, 0.);
                    }
                    if dy != 0. {
                        v.glide_by(dy);
                    }
                }
                ScrollDelta::Pixels(d) => {
                    let (dx, dy) = (-f64::from(f32::from(d.x)), -f64::from(f32::from(d.y)));
                    if ev.touch_phase == TouchPhase::Started {
                        v.stop_motion();
                    }
                    v.scroll_by(dx, dy);
                    if ev.touch_phase == TouchPhase::Ended && cfg!(not(target_os = "macos")) {
                        v.release();
                    }
                }
            }
        }
        v.pump(&mut self.engine);
        let _ = window;
        if zoomed {
            self.show_zoom(cx);
        } else {
            self.show_bar(cx);
        }
        cx.notify();
    }

    fn on_pinch(&mut self, ev: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (fx, fy) = self.in_pages(ev.position);
        let Some(v) = self.doc.viewer.as_mut() else { return };
        v.zoom_by((1. + ev.delta as f64).clamp(0.5, 2.), fx, fy);
        if ev.phase == TouchPhase::Ended {
            v.zoom_ended();
        }
        v.pump(&mut self.engine);
        self.show_zoom(cx);
        cx.notify();
    }

    /// A window point in the pages' canvas
    /// Where the pages' canvas is in the window
    pub(crate) fn pages_origin(&self) -> (f32, f32) {
        self.pages_origin.get()
    }

    pub(crate) fn in_pages(&self, p: Point<Pixels>) -> (f64, f64) {
        let (ox, oy) = self.pages_origin.get();
        (f64::from(f32::from(p.x) - ox), f64::from(f32::from(p.y) - oy))
    }

    fn on_pages_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.thumb_drag.is_some() || ev.pressed_button.is_some() {
            return;
        }
        let (x, y) = self.in_pages(ev.position);
        let link = self.doc.viewer.as_ref().and_then(|v| v.link_at(x, y));
        if link != self.hover_link {
            self.hover_link = link;
            cx.notify();
        }
        let over = self.text_hover(x, y);
        if over != self.doc.text.over_text {
            self.doc.text.over_text = over;
            cx.notify();
        }
    }

    pub fn follow_link(&mut self, link: Link, cx: &mut Context<Self>) {
        match link.target {
            LinkTarget::Page(d) => self.with_viewer(cx, |v| v.go_to_dest(d)),
            LinkTarget::Uri(uri) => match folio_core::links::check(&uri) {
                Ok(url) => cx.open_url(&url),
                Err(why) => {
                    log::info!("not following a link to {uri:?}: {why}");
                    self.notice("Folio doesn't open this kind of link", cx);
                    cx.notify();
                }
            },
        }
    }

    fn page_down(&mut self, down: bool, cx: &mut Context<Self>) {
        self.with_viewer(cx, |v| {
            let step = (v.view_h - 48.).max(v.view_h * 0.8);
            v.glide_by(if down { step } else { -step });
        });
        self.show_bar(cx);
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return };
        let current = v.current_page() + 1;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(current.to_string()));
        let sub = cx.subscribe_in(&input, window, |this: &mut FolioApp, state, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => {
                let text = state.read(cx).value().to_string();
                if let Ok(n) = text.trim().replace(',', "").parse::<usize>() {
                    if let Some(v) = this.doc.viewer.as_mut() {
                        let page = n.clamp(1, v.pages.max(1)) - 1;
                        v.go_to_page_remembering(page);
                        v.pump(&mut this.engine);
                    }
                }
                this.goto = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
            InputEvent::Blur => {
                this.goto = None;
                cx.notify();
            }
            _ => {}
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        self.goto = Some((input, sub));
        cx.notify();
    }

    // --- render ---------------------------------------------------------------------------------

    /// The toolbar: sidebar and open on the left, the title, then page, zoom and view controls.
    /// On a narrow window the zoom controls go (the keys still zoom) and the title gives way;
    /// otherwise the title sits in the window's middle.
    fn toolbar(&mut self, win_w: f32, cx: &mut Context<Self>) -> impl IntoElement {
        const TITLE_W: f32 = 420.;
        // The groups' widths (as laid out below), to centre the title on the window
        let left_w = if cfg!(target_os = "macos") { 78. } else { 12. } + 66.;
        // The Ask button, whenever it shows (VERIFY-CLEAN5 L-1: counted only with a provider, it
        // left the title 43 pt short with Ask open and none)
        let ask_shown = self.ai_provider().is_some() || self.doc.ask.open;
        let ask_w = if ask_shown { 43. } else { 0. };
        // (with Markup's button: 34)
        let full_right = 434. + ask_w;
        let compact = win_w < left_w + full_right + 150.;
        // (Until the document opens, or while its password is asked for, there's nothing there)
        let opened = self.doc.viewer.as_ref().is_some_and(|v| v.opened);
        let right_w = if !opened { 0. } else if compact { 297. + ask_w } else { full_right };
        let room = win_w - left_w - right_w;
        // An update that's ready takes some of the title's room, so nothing else moves for it: in
        // a narrow window, just a button's worth
        let short_update = self.doc.viewer.is_some() && room - crate::updates::PILL_W < 150.;
        let update = self.update_pill(short_update, cx);
        let update_w = if update.is_none() { 0. } else { 6. + if short_update { crate::updates::PILL_SHORT_W } else { crate::updates::PILL_W } };
        let (left_w, room) = (left_w + update_w, room - update_w);
        // Padding that moves the title's middle to the window's, as far as room allows: a
        // long title gives up the centring before it's cut short (its width estimated from its
        // length; 13 px text runs about 7 px a character)
        let state = self.save_state(cx);
        let shown = self.doc.viewer.as_ref().map_or(0, |v| v.doc_title.as_ref().unwrap_or(&v.title).chars().count()) + state.map_or(0, |s| s.chars().count() + 3);
        let title_w = (shown as f32 * 7.).min(TITLE_W) + 16.;
        let pad = (right_w - left_w).max(0.).min((room - title_w).max(0.));
        let pad_after = (left_w - right_w).max(0.).min((room - title_w).max(0.));
        let traffic = if cfg!(target_os = "macos") { 78. } else { 12. };
        let icon_button = |id: &'static str, icon: &'static str| {
            Button::bare(id)
                .variant(ButtonVariant::Ghost)
                .icon(icon)
                .icon_size(16.)
                .w(zpx(30.))
                .h(zpx(28.))
                .p_0()
                .justify_center()
                .rounded(zpx(7.))
                .tab_index(0)
                .active(|s| s.bg(theme::pressed_bg()))
                .focus_visible(|s| s.shadow(theme::focus_ring().to_vec()))
        };
        let bar = div().flex_none().h(zpx(TOOLBAR_H)).w_full().relative().flex().items_center();
        // The start screen's bar is part of the desk: just somewhere to drag the window by
        if self.doc.viewer.is_none() {
            return bar.bg(theme::desk()).child(kiln_ui::shell::drag_band().absolute().inset_0()).children(update.map(|pill| div().pl(zpx(traffic)).child(pill)));
        }
        let mut bar = bar
            .bg(theme::toolbar_bg())
            // (The tab strip under it has the edge)
            .when(!self.strip_shown(), |d| d.border_b_1().border_color(theme::hairline()))
            .child(kiln_ui::shell::drag_band().absolute().inset_0())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .pl(zpx(traffic))
                    .child(
                        icon_button("sidebar", "icons/folio/sidebar.svg")
                            .when(self.doc.sidebar.open && !self.doc.sidebar.squeezed, |b| b.bg(theme::alpha(theme::accent(), 0.12)).icon_color(theme::accent()))
                            .tooltip(kiln_ui::tooltip(tip("Sidebar", "⌥⌘S", "Ctrl+Alt+S")))
                            .on_click(cx.listener(|this, _, _, cx| this.show_panel(None, true, cx))),
                    )
                    .child(
                        icon_button("open", "icons/folio/open.svg")
                            .tooltip(kiln_ui::tooltip(tip("Open", "⌘O", "Ctrl+O")))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                                this.toggle_file_menu(f32::from(ev.position().x) - 20., window, cx)
                            })),
                    )
                    .children(update),
            );
        let Some(v) = self.doc.viewer.as_ref() else { return bar };
        // The title, centred on the window where there's room. The centring is a spacer that
        // gives way long before the title does, so an estimate a little off costs the centring,
        // never the name
        let spacer = |w: f32| {
            let mut s = div().flex_none().w(zpx(w)).min_w_0();
            s.style().flex_shrink = Some(1000.);
            s
        };
        bar = bar.child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .px(zpx(8.))
                .flex()
                .items_center()
                .justify_center()
                .when(room < 70., |d| d.invisible())
                .child(spacer(pad))
                .child(
                    div()
                        .id("doc-title")
                        .max_w(zpx(TITLE_W))
                        .truncate()
                        .text_size(zpx(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::ink())
                        .child(v.doc_title.clone().unwrap_or_else(|| v.title.clone()))
                        // The name on disk, under the document's own title
                        .when(v.doc_title.is_some(), |d| d.tooltip(kiln_ui::tooltip(v.title.clone()))),
                )
                // Unsaved edits, or a save under way, said quietly
                .when_some(state, |d, state| {
                    d.child(div().id("doc-edited").flex_none().ml(zpx(6.)).text_size(zpx(13.)).text_color(theme::ink_subtle()).child(format!("\u{2014} {state}")))
                })
                .child(spacer(pad_after)),
        );
        if !v.opened {
            return bar;
        }
        let page_text = fmt_n(v.current_page() + 1);
        let of = format!("of {}", fmt_n(v.pages));
        let page_field = if let Some((input, _)) = &self.goto {
            div()
                .w(zpx(64.))
                .h(zpx(24.))
                .px(zpx(6.))
                .flex()
                .items_center()
                .rounded(zpx(6.))
                .bg(theme::field_bg())
                .border_1()
                .border_color(theme::accent())
                .text_size(zpx(13.))
                .child(gpui_kit::base::Input::new(input))
                .into_any_element()
        } else {
            // Looks like the field it becomes on a click
            div()
                .id("page-field")
                .tab_index(0)
                .focus_visible(|s| s.shadow(theme::focus_ring().to_vec()))
                .min_w(zpx(44.))
                .h(zpx(24.))
                .px(zpx(8.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(zpx(6.))
                .bg(alpha(theme::field_bg(), if theme::is_dark() { 1. } else { 0.7 }))
                .border_1()
                .border_color(theme::hairline())
                .cursor_text()
                .hover(|s| s.border_color(alpha(theme::accent(), 0.5)))
                .text_size(zpx(13.))
                .text_color(theme::ink())
                .child(page_text)
                .tooltip(kiln_ui::tooltip(tip("Go to Page", "⌥⌘G", "Ctrl+Alt+G")))
                .on_click(cx.listener(|this, _, window, cx| this.open_goto(window, cx)))
                .into_any_element()
        };
        let zoom = format!("{:.0}%", v.zoom_percent());
        let mode = v.mode;
        let toggle = |id: &'static str, icon: &'static str, on: bool| {
            icon_button(id, icon).when(on, |b| b.bg(theme::alpha(theme::accent(), 0.12)).icon_color(theme::accent()))
        };
        // Zoom out, the zoom (a click: actual size), zoom in; not on a narrow window
        let zoom_group = (!compact).then(|| {
            div()
                .flex()
                .items_center()
                .gap(zpx(4.))
                    .child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mr(zpx(6.)))
                    .child(icon_button("zoom-out", "icons/minus.svg").tooltip(kiln_ui::tooltip(tip("Zoom Out", "⌘−", "Ctrl+−"))).on_click(cx.listener(|this, _, _, cx| {
                    this.with_viewer(cx, |v| v.zoom_step(false));
                    this.show_zoom(cx);
                })))
                    .child(
                    div()
                        .id("zoom-label")
                        .tab_index(0)
                        .focus_visible(|s| s.shadow(theme::focus_ring().to_vec()))
                        .active(|s| s.bg(theme::pressed_bg()))
                        .w(zpx(48.))
                        .flex()
                        .justify_center()
                        .text_size(zpx(12.))
                        .text_color(theme::ink_muted())
                        .cursor_pointer()
                        .rounded(zpx(6.))
                        .hover(|s| s.bg(theme::hover_bg()))
                        .tooltip(kiln_ui::tooltip(tip("Actual Size", "⌘0", "Ctrl+0")))
                            .child(zoom)
                        .on_click(cx.listener(|this, _, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::Free)))),
                )
                    .child(icon_button("zoom-in", "icons/plus.svg").tooltip(kiln_ui::tooltip(tip("Zoom In", "⌘+", "Ctrl++"))).on_click(cx.listener(|this, _, _, cx| {
                    this.with_viewer(cx, |v| v.zoom_step(true));
                    this.show_zoom(cx);
                })))
        });
        bar.child(
            div()
                .flex_none()
                .h_full()
                .pr(zpx(10.))
                .flex()
                .items_center()
                .gap(zpx(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(zpx(2.))
                        .mr(zpx(10.))
                        .child(page_field)
                        .child(div().text_size(zpx(13.)).text_color(theme::ink_subtle()).child(of)),
                )
                .children(zoom_group)
                .child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mx(zpx(6.)))
                .child(
                    toggle("night", "icons/moon.svg", self.night)
                        .tooltip(kiln_ui::tooltip(tip("Night Mode", "⇧⌘N", "Ctrl+Shift+N")))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_night(cx))),
                )
                .child(
                    toggle("fit-width", "icons/folio/fit-width.svg", mode == ZoomMode::FitWidth)
                        .tooltip(kiln_ui::tooltip(tip("Fit Width", "⌘8", "Ctrl+8")))
                        .on_click(cx.listener(|this, _, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitWidth)))),
                )
                .child(
                    toggle("fit-page", "icons/folio/fit-page.svg", mode == ZoomMode::FitPage)
                        .tooltip(kiln_ui::tooltip(tip("Fit Page", "⌘9", "Ctrl+9")))
                        .on_click(cx.listener(|this, _, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitPage)))),
                )
                .child(
                    toggle("view-menu", "icons/folio/view.svg", self.view_menu.is_some() || v.paged || v.layout.spread() != folio_core::layout::Spread::Single)
                        .tooltip(kiln_ui::tooltip("Reading Mode"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                            if this.view_menu.take().is_none() {
                                let w = f32::from(window.viewport_size().width);
                                let x = f32::from(ev.position().x).min(w - 280.).max(8.);
                                this.view_menu = Some(point(px(x - 20.), zpx(TOOLBAR_H + 4.)));
                            }
                            cx.notify();
                        })),
                )
                .child({
                    let blocked = !self.doc.markup.on && self.markup_blocked().is_some();
                    toggle("markup", "icons/folio/square-pen.svg", self.doc.markup.on)
                        .when(blocked, |b| b.opacity(0.45))
                        .tooltip(kiln_ui::tooltip(tip("Markup", "⇧⌘A", "Ctrl+Shift+A")))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_markup(window, cx)))
                })
                // Ask AI shows here once it's set up (hidden unless wanted), and while its panel is
                // open: a connect card that steps aside for the sidebar in a narrow window comes
                // back from here (VERIFY-CLEAN4 N-6)
                .when(ask_shown, |d| {
                    d.child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mx(zpx(6.))).child(
                        toggle("ask", "icons/folio/sparkles.svg", self.doc.ask.open && !self.doc.ask.squeezed)
                            .tooltip(kiln_ui::tooltip(tip("Ask", "⌘↩", "Ctrl+Enter")))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_ask(window, cx))),
                    )
                }),
        )
    }

    fn start_screen(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let error = self.engine.error.clone();
        let hover = self.drop_hover;
        // The app's mark and one button; the whole window takes a dropped file, and says so
        let mark = div()
            .size(zpx(76.))
            .rounded(zpx(20.))
            .flex()
            .items_center()
            .justify_center()
            .bg(alpha(theme::accent(), if hover { 0.16 } else { 0.09 }))
            .child(
                svg()
                    .path(if hover { "icons/folio/drop.svg" } else { "icons/folio/mark.svg" })
                    .size(zpx(if hover { 36. } else { 46. }))
                    .text_color(theme::accent()),
            );
        let action = if hover {
            div().h(zpx(32.)).flex().items_center().text_size(zpx(14.)).font_weight(FontWeight::MEDIUM).text_color(theme::accent()).child("Drop to open").into_any_element()
        } else {
            Button::new("choose", "Open a PDF…")
                .variant(ButtonVariant::Primary)
                .tab_index(0)
                .focus_visible(|s| s.shadow(theme::focus_ring().to_vec()))
                .tooltip(kiln_ui::tooltip(tip("Open", "⌘O", "Ctrl+O")))
                .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx)))
                .into_any_element()
        };
        let mut col = div().id("drop-card").flex().flex_col().items_center().gap(zpx(20.)).child(mark).child(action);
        if let Some(e) = error {
            col = col.child(div().max_w(zpx(420.)).text_center().text_size(zpx(12.)).text_color(theme::hsl(4., 62., 46.)).child(e));
        }
        let body = if self.recents.is_empty() {
            div().size_full().flex().items_center().justify_center().px(zpx(16.)).child(col).into_any_element()
        } else {
            div()
                .id("start")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .items_center()
                .pt(zpx(36.))
                .pb(zpx(40.))
                .px(zpx(16.))
                .child(col)
                .child(self.recent_grid(cx))
                .into_any_element()
        };
        div()
            .size_full()
            .relative()
            .bg(theme::desk())
            .child(body)
            .when(hover, |d| d.child(div().absolute().inset(zpx(10.)).rounded(zpx(14.)).border_2().border_dashed().border_color(theme::accent())))
            .into_any_element()
    }

    /// The documents opened lately, newest first, each with its first page
    fn recent_grid(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        const CARD_W: f32 = 148.;
        const BOX_H: f32 = 172.;
        let mut grid = div().flex().flex_wrap().justify_center().gap_x(zpx(22.)).gap_y(zpx(24.)).max_w(zpx(4. * CARD_W + 3. * 22.));
        for r in &self.recents {
            let path = r.path.clone();
            let key = r.key;
            let (box_w, box_h) = (CARD_W - 16., BOX_H - 12.);
            let sheet = match &r.img {
                Some((img, w, h)) => {
                    let k = (box_w / *w as f32).min(box_h / *h as f32);
                    div()
                        .w(zpx(*w as f32 * k))
                        .h(zpx(*h as f32 * k))
                        .bg(theme::paper())
                        .shadow(theme::thumb_shadows().to_vec())
                        .child(gpui_kit::img(img.clone()).size_full())
                }
                None => div()
                    .w(zpx(box_w * 0.77))
                    .h(zpx(box_h))
                    .bg(theme::paper())
                    .shadow(theme::thumb_shadows().to_vec())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(svg().path("icons/folio/document.svg").size(zpx(28.)).text_color(hsla(0., 0., 0.75, 1.))),
            };
            let card = div()
                .id(("recent", key as usize))
                .group("recent")
                .relative()
                .w(zpx(CARD_W))
                .flex()
                .flex_col()
                .gap(zpx(3.))
                .cursor_pointer()
                .child(
                    div()
                        .h(zpx(BOX_H))
                        .rounded(zpx(10.))
                        .flex()
                        .items_end()
                        .justify_center()
                        .pb(zpx(6.))
                        .group_hover("recent", |s| s.bg(theme::hover_bg()))
                        .when(r.missing, |d| d.opacity(0.45))
                        .child(sheet),
                )
                .child(
                    div()
                        .mt(zpx(6.))
                        .px(zpx(4.))
                        .truncate()
                        .text_center()
                        .text_size(zpx(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if r.missing { theme::ink_subtle() } else { theme::ink() })
                        .child(r.title.clone()),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(zpx(11.))
                        .text_color(theme::ink_subtle())
                        .child(if r.missing { SharedString::from("Not found") } else { r.meta.clone() }),
                )
                .child(
                    div()
                        .id(("forget", key as usize))
                        .absolute()
                        .top(zpx(6.))
                        .right(zpx(6.))
                        .w(zpx(22.))
                        .h(zpx(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(theme::toolbar_bg())
                        .border_1()
                        .border_color(theme::hairline())
                        .invisible()
                        .group_hover("recent", |s| s.visible())
                        .child(svg().path("icons/folio/x.svg").size(zpx(11.)).text_color(theme::ink_muted()))
                        .tooltip(kiln_ui::tooltip("Remove from Recents"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.forget_recent(key, cx);
                        })),
                )
                .tooltip(kiln_ui::tooltip(r.path.display().to_string()))
                .on_click(cx.listener(move |this, _, _, cx| this.open_path(path.clone(), Instant::now(), cx)));
            grid = grid.child(card);
        }
        div().mt(zpx(48.)).child(grid)
    }

    fn failure(&mut self, v: &Viewer, cx: &mut Context<Self>) -> AnyElement {
        let (e, _) = v.error.clone().unwrap_or((OpenError::Other, String::new()));
        let detail = match e {
            OpenError::NotFound => "The file was moved or deleted.",
            OpenError::NotPdf => "It isn't a PDF, or it's damaged.",
            // (Its own question: `unlock`)
            OpenError::Password => "It needs a password.",
            OpenError::Security => "It uses a security scheme Folio can't read.",
            OpenError::Other => "Something went wrong reading it.",
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::desk())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(zpx(10.))
                    .max_w(zpx(440.))
                    .child(
                        div()
                            .text_size(zpx(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::ink())
                            .text_center()
                            .child(format!("Folio can't open “{}”", v.title)),
                    )
                    .child(div().text_size(zpx(13.)).text_color(theme::ink_muted()).text_center().child(detail))
                    .child(
                        Button::new("other", "Open Another…")
                            .variant(ButtonVariant::Secondary)
                            .mt(zpx(8.))
                            .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn document(&mut self, side_w: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now = Instant::now();
        if self.perf.borrow().frames.frames_total < 3 {
            crate::trace(format_args!("render() of the document view"));
        }
        let vs = window.viewport_size();
        let scale = window.scale_factor() as f64;
        let presenting = self.presenting();
        let toolbar = self.chrome_top();
        let entity = cx.entity().downgrade();
        let perf = self.perf.clone();
        let hud = self.hud;
        if self.drag_scroll() {
            window.request_animation_frame();
        }
        self.find_frame(now, window);
        let Some(v) = self.doc.viewer.as_mut() else { return div().into_any_element() };
        v.set_viewport(f64::from(f32::from(vs.width) - side_w), f64::from(f32::from(vs.height)) - toolbar, scale);
        let moving = v.step(now);
        self.doc.sidebar.prepare(v);
        self.dev_frame(now, cx);
        let Some(v) = self.doc.viewer.as_mut() else { return div().into_any_element() };
        v.pump(&mut self.engine);
        v.note_settled();
        let animating = moving || v.animating() || self.dev.animating() || self.doc.sidebar.animating() || self.doc.ask.animating();
        if animating {
            window.request_animation_frame();
        }
        let draws = v.draw_list();
        // Pages still waiting for their first picture (a slow page, like a big map): say so
        // after a moment instead of showing a bare sheet
        let waited = v.times.opened_ms.is_some_and(|o| v.t0.elapsed().as_secs_f64() * 1000. > o + 250.);
        let pending: Vec<Bounds<Pixels>> =
            if waited { draws.iter().filter(|d| d.base.is_none() && d.tiles.is_empty() && !d.broken).map(|d| d.rect).collect() } else { Vec::new() };
        // A page with nothing to show once the document has shown something (a preview arrives
        // within a few ms of a page coming near, so this counts what scrolling outran)
        let blank = if v.times.first_preview_ms.is_some() { v.blank_pages() } else { 0 };
        let first_sharp = v.opened && v.times.first_sharp_ms.is_none() && v.first_page_sharp();
        if first_sharp {
            // The frame after this one is when this one is on screen (see first_sharp_shown)
            window.request_animation_frame();
        }
        let drops = std::mem::take(&mut v.drops);
        perf.borrow_mut().drops.extend(drops);
        self.arm(cx);
        let Some(v) = self.doc.viewer.as_mut() else { return div().into_any_element() };
        perf.borrow_mut().animating = animating;
        let opened = v.opened;
        let failed = v.error.is_some() && !v.opened;
        let waiting = !opened && v.t0.elapsed() > Duration::from_millis(300);
        let (cw, ch) = v.content_size();
        let (sy, view_h, max_y, sx) = (v.sy, v.view_h, v.max_y(), v.sx);
        let _ = cw;
        let current = v.current_page();
        let pages = v.pages;
        let zoom_pct = v.zoom_percent();

        if let Some(el) = self.unlock_el(cx) {
            return el;
        }
        if failed {
            let v = self.doc.viewer.take().unwrap();
            let el = self.failure(&v, cx);
            self.doc.viewer = Some(v);
            return el;
        }

        let origin = self.pages_origin.clone();
        let marks = Marks {
            night: self.night,
            rot: self.doc.viewer.as_ref().map_or(0, |v| v.layout.rotation()),
            bookmarked: self.doc.bookmarks.iter().map(|b| b.page as usize).collect(),
            link: self.hover_link.as_ref().filter(|(_, l)| link_opens(l)).map(|(p, l)| (*p, l.rect)),
            hl: self.highlights(),
        };
        // (With Markup on, a selection's bar offers its marks instead; Ask is still ⌘↩)
        let pill = if self.mark_bar_shown() { None } else { self.ask_pill(cx) };
        // Markup's: what moves under the pointer, and edits a page's picture doesn't show yet
        let overlay = self.markup_overlay();
        let markup_canvas = (!overlay.inks.is_empty() || overlay.selected.is_some() || overlay.hover.is_some())
            .then(|| canvas(|_, _, _| {}, move |bounds, _, window, _| crate::markup::paint_overlay(bounds, &overlay, window)).absolute().inset_0());
        let fades = fade_layers(&draws);
        if !fades.is_empty() {
            window.request_animation_frame();
        }
        let night = marks.night;
        let draws = Arc::new(draws);
        let marks_draws = draws.clone();
        let marks_canvas = canvas(|_, _, _| {}, move |bounds, _, window, _| paint_marks(bounds, &marks_draws, &marks, window)).absolute().inset_0();
        let canvas = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                origin.set((f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
                paint_pages(bounds, &draws, night, window);
                let mut p = perf.borrow_mut();
                let drops = std::mem::take(&mut p.drops);
                p.released += drops.len() as u64;
                for img in drops {
                    let _ = window.drop_image(img);
                }
                p.painted(blank);
                drop(p);
                if first_sharp {
                    let entity = entity.clone();
                    window.on_next_frame(move |_, cx| {
                        entity.update(cx, |this, cx| this.first_sharp_shown(cx)).ok();
                    });
                }
                let _ = cx;
            },
        )
        .size_full();

        let mut area = div()
            .id("pages")
            .flex_1()
            .relative()
            .overflow_hidden()
            .bg(if presenting { theme::hsl(0., 0., 4.) } else { theme::desk() })
            .on_scroll(cx.listener(Self::on_scroll))
            .on_pinch(cx.listener(Self::on_pinch))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                this.wake_present_chrome(cx);
                if ev.pressed_button.is_none() {
                    let (x, y) = this.in_pages(ev.position);
                    if this.markup_hover(x, y) {
                        cx.notify();
                    }
                }
                this.on_pages_move(ev, cx)
            }))
            .on_hover(cx.listener(|this, h: &bool, _, cx| {
                if !*h && this.hover_link.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.press_link = this.hover_link.as_ref().map(|l| l.1.clone());
                    if this.view_menu.take().is_some() || this.ai.model_menu.take().is_some() || this.file_menu.take().is_some() || this.strip.menu.take().is_some() {
                        cx.notify();
                        return;
                    }
                    // Presentation: a click turns the page (with Shift, back)
                    if this.presenting() && this.press_link.is_none() {
                        this.step_page(if ev.modifiers.shift { -1 } else { 1 }, cx);
                        return;
                    }
                    if this.press_link.is_none() || this.doc.markup.on {
                        let (x, y) = this.in_pages(ev.position);
                        if this.markup_press(x, y, window, cx) {
                            this.press_link = None;
                            return;
                        }
                        this.text_press(x, y, ev.click_count, ev.modifiers.shift, cx);
                        // The pages take the keyboard (⌘C, shift-arrows) from the find bar
                        this.focus.focus(window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    let (x, y) = this.in_pages(ev.position);
                    this.open_menu(ev.position, x, y, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    let pressed = this.press_link.take();
                    if let (Some(p), Some((_, h))) = (pressed, this.hover_link.as_ref()) {
                        if p == *h {
                            this.hover_link = None;
                            this.follow_link(p, cx);
                        }
                    }
                }),
            )
            .when(self.doc.text.over_text || self.doc.text.drag.is_some(), |d| d.cursor(CursorStyle::IBeam))
            .when(self.hover_link.as_ref().is_some_and(|(_, l)| link_opens(l)) && self.doc.text.drag.is_none(), |d| d.cursor_pointer())
            .when_some(self.markup_cursor(), |d, c| d.cursor(c))
            .child(canvas)
            .children(fades)
            .child(marks_canvas)
            .children(markup_canvas)
            .children(self.text_editor_el(cx))
            .children(self.style_popover_el(cx))
            .children(self.mark_bar_el(cx))
            .children(self.note_el())
            .children(pill);
        // Where the link under the pointer goes
        if let Some((_, link)) = &self.hover_link {
            let text = match &link.target {
                LinkTarget::Uri(u) => match folio_core::links::check(u) {
                    Ok(u) => u,
                    Err(why) => format!("Won't open ({why})"),
                },
                LinkTarget::Page(d) => format!("Go to page {}", fmt_n(d.page as usize + 1)),
            };
            let external = matches!(link.target, LinkTarget::Uri(_));
            area = area.child(
                div().absolute().bottom(zpx(14.)).left(zpx(14.)).max_w(zpx(520.)).child(
                    div()
                        .h(zpx(26.))
                        .px(zpx(10.))
                        .flex()
                        .items_center()
                        .gap(zpx(6.))
                        .rounded(zpx(7.))
                        .bg(theme::pill_bg())
                        .text_color(theme::pill_fg())
                        .text_size(zpx(12.))
                        .when(external, |d| d.child(svg().path("icons/folio/external.svg").size(zpx(12.)).flex_none().text_color(theme::pill_fg())))
                        .child(div().truncate().child(text)),
                ),
            );
        }

        // The scrollbar: shows while scrolling, on hover, while dragged; fades out
        let bar_fade = if self.thumb_drag.is_some() || self.hover_bar { 1. } else { fade_out(self.bar_until, now, window) };
        let show_bar = opened && !presenting && max_y > 0. && bar_fade > 0.;
        if opened && max_y > 0. && !presenting {
            let track = view_h - 8.;
            let thumb = (track * view_h / ch).clamp(36., track);
            let top = 4. + (sy / max_y).clamp(0., 1.) * (track - thumb);
            let wide = self.hover_bar || self.thumb_drag.is_some();
            area = area.child(
                div()
                    .id("scrollbar")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(zpx(14.))
                    .on_hover(cx.listener(|this, h: &bool, _, cx| {
                        this.hover_bar = *h;
                        if !*h {
                            this.scrub_y = None;
                        }
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        this.scrub_y = Some(f64::from(f32::from(ev.position.y)) - toolbar);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let y = f64::from(f32::from(ev.position.y)) - toolbar;
                            let grab = if y >= top && y <= top + thumb { y - top } else { thumb / 2. };
                            this.thumb_drag = Some(grab);
                            this.drag_thumb(y, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .when(show_bar, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(zpx(3.))
                                .top(px(top as f32))
                                .h(px(thumb as f32))
                                .w(zpx(if wide { 8. } else { 6. }))
                                .rounded_full()
                                .opacity(bar_fade)
                                .bg(alpha(theme::ink(), if wide { 0.42 } else { 0.28 })),
                        )
                    }),
            );
            // The scrubber: hovering the bar shows the page a click would go to, with its
            // picture; dragging the thumb, the page it's on
            let scrub = match (self.thumb_drag, self.scrub_y) {
                (Some(_), _) => Some((top + thumb / 2., current)),
                (None, Some(y)) => {
                    let frac = ((y - 4. - thumb / 2.) / (track - thumb).max(1.)).clamp(0., 1.);
                    let v = self.doc.viewer.as_ref().unwrap();
                    Some((y, v.layout.page_at(frac * max_y + view_h / 2.)))
                }
                _ => None,
            };
            // Its page's preview is asked for (a long jump's page isn't near the view)
            let want = scrub.filter(|_| self.thumb_drag.is_none()).map(|(_, p)| p);
            if let Some(v) = self.doc.viewer.as_mut().filter(|v| v.scrub != want) {
                v.scrub = want;
                v.pump(&mut self.engine);
            }
            if let Some((y, page)) = scrub {
                let pic = self.doc.viewer.as_ref().and_then(|v| v.preview(page).map(|p| (p.img.clone(), p.w, p.h)));
                let (pw, ph) = pic.as_ref().map_or((0., 0.), |(_, w, h)| {
                    let k = 120. / (*w).max(*h).max(1) as f32;
                    (*w as f32 * k, *h as f32 * k)
                });
                let box_h = if pic.is_some() { ph + 40. } else { 30. };
                let top_y = (y as f32 - box_h / 2.).clamp(6., (view_h as f32 - box_h - 6.).max(6.));
                area = area.child(
                    div()
                        .absolute()
                        .right(zpx(22.))
                        .top(px(top_y))
                        .p(zpx(6.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(zpx(5.))
                        .rounded(zpx(10.))
                        .bg(theme::pill_bg())
                        .shadow(theme::popover_shadows().to_vec())
                        .when_some(pic, |d, (img, _, _)| {
                            d.child(div().w(px(pw)).h(px(ph)).rounded(zpx(2.)).overflow_hidden().bg(theme::page_paper(self.night)).child(gpui_kit::img(img).size_full()))
                        })
                        .child(
                            div()
                                .px(zpx(6.))
                                .text_size(zpx(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::pill_fg())
                                .child(format!("Page {} of {}", fmt_n(page + 1), fmt_n(pages))),
                        ),
                );
            }
        }
        // While scrolling, the page the reader is on, by the top right of the pages
        let indicator = if self.thumb_drag.is_none() && !self.hover_bar { bar_fade } else { 0. };
        if opened && indicator > 0. && !presenting && pages > 1 {
            area = area.child(
                div()
                    .absolute()
                    .top(zpx(12.))
                    .right(zpx(22.))
                    .opacity(indicator)
                    .h(zpx(26.))
                    .px(zpx(10.))
                    .flex()
                    .items_center()
                    .rounded(zpx(13.))
                    .bg(theme::pill_bg())
                    .text_color(theme::pill_fg())
                    .text_size(zpx(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{} of {}", fmt_n(current + 1), fmt_n(pages))),
            );
        }
        // The zoom (or a notice) for a moment after it changes
        let pill_fade = fade_out(self.zoom_pill_until, now, window);
        if pill_fade > 0. {
            let text = self.notice.map_or_else(|| format!("{zoom_pct:.0}%"), |n| n.to_string());
            area = area.child(
                div().absolute().bottom(zpx(22.)).left_0().right_0().flex().justify_center().opacity(pill_fade).child(
                    div()
                        .h(zpx(30.))
                        .px(zpx(14.))
                        .flex()
                        .items_center()
                        .rounded(zpx(15.))
                        .bg(theme::pill_bg())
                        .text_color(theme::pill_fg())
                        .text_size(zpx(13.))
                        .child(text),
                ),
            );
        }
        for (i, r) in pending.into_iter().enumerate() {
            area = area.child(
                div()
                    .absolute()
                    .left(r.origin.x)
                    .top(r.origin.y)
                    .w(r.size.width)
                    .h(r.size.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(kiln_ui::Breathe::new(("rendering", i), div().text_size(zpx(13.)).text_color(hsla(0., 0., 0.45, 1.)).child("Rendering…"))),
            );
        }
        if waiting {
            area = area.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(kiln_ui::Breathe::new("opening", div().text_size(zpx(13.)).text_color(theme::ink_subtle()).child("Opening…"))),
            );
        }
        if hud {
            if let Some(v) = self.doc.viewer.as_ref() {
                area = area.child(crate::hud::panel(v, &self.engine, &self.perf.borrow(), now));
            }
        }
        let _ = sx;
        if let Some(bar) = self.find_bar(cx) {
            area = area.child(bar);
        }
        if let Some(menu) = self.context_menu(px(f32::from(vs.height) - 16.), cx) {
            area = area.child(menu);
        }
        if let Some(chrome) = self.present_chrome(cx) {
            area = area.child(chrome);
        }
        if let Some(strip) = self.markup_strip_el(cx) {
            area = area.child(strip);
        }
        area.into_any_element()
    }

    fn drag_thumb(&mut self, y: f64, cx: &mut Context<Self>) {
        let Some(grab) = self.thumb_drag else { return };
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let (_, ch) = v.content_size();
        let track = v.view_h - 8.;
        let thumb = (track * v.view_h / ch).clamp(36., track);
        let frac = ((y - 4. - grab) / (track - thumb).max(1.)).clamp(0., 1.);
        let target = frac * v.max_y();
        v.jump_to(target);
        v.pump(&mut self.engine);
        self.show_bar(cx);
        cx.notify();
    }

    fn first_sharp_shown(&mut self, _cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_mut() else { return };
        if v.times.first_sharp_ms.is_none() {
            let ms = v.t0.elapsed().as_secs_f64() * 1000.;
            crate::trace(format_args!("first sharp frame presented"));
            v.times.first_sharp_ms = Some(ms);
            log::info!(
                "open {}: opened {:.1} ms, first preview {:.1} ms, first page sharp on screen {:.1} ms",
                v.title,
                v.times.opened_ms.unwrap_or(-1.),
                v.times.first_preview_ms.unwrap_or(-1.),
                ms
            );
            self.dev.on_first_sharp(v);
        }
    }
}

/// How much of a transient thing (scrollbar, a pill) still shows: 1 until the last quarter
/// second before `until`, then fading to 0; asks for the frames the fade needs
fn fade_out(until: Option<Instant>, now: Instant, window: &mut Window) -> f32 {
    let Some(until) = until else { return 0. };
    let left = until.saturating_duration_since(now).as_secs_f32();
    let fade = theme::motion(Duration::from_millis(260)).as_secs_f32();
    if left <= 0. {
        return 0.;
    }
    if fade <= 0. || left >= fade {
        return 1.;
    }
    window.request_animation_frame();
    left / fade
}

/// A key, drawn as a keycap
/// Copy a file, never onto itself
fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::canonicalize(to).ok().as_deref() == Some(from) {
        return Err(std::io::Error::other("that's the file itself"));
    }
    std::fs::copy(from, to).map(|_| ())
}

/// A page's picture (BGRA, as drawn) as PNG bytes
fn page_png(mut bgra: Vec<u8>, w: u32, h: u32) -> Option<Vec<u8>> {
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let rgba = image::RgbaImage::from_raw(w, h, bgra)?;
    let mut out = std::io::Cursor::new(Vec::new());
    rgba.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Over an open document while a file is dragged across the window
fn drop_overlay() -> Div {
    div()
        .absolute()
        .inset(zpx(10.))
        .rounded(zpx(16.))
        .border_2()
        .border_dashed()
        .border_color(theme::accent())
        .bg(alpha(theme::accent(), 0.07))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(zpx(8.))
                .px(zpx(18.))
                .h(zpx(42.))
                .rounded_full()
                .bg(theme::accent_fill())
                .shadow(theme::popover_shadows().to_vec())
                .text_size(zpx(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::hsl(0., 0., 100.))
                .child(svg().path("icons/folio/drop.svg").size(zpx(16.)).text_color(theme::hsl(0., 0., 100.)))
                .child("Drop to open"),
        )
}

/// 5364 -> "5,364"
pub fn fmt_n(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What is drawn over the pages besides their pictures
pub struct Marks {
    pub night: bool,
    /// The view's quarter turns: marks given as fractions of the page as the PDF has it turn too
    pub rot: u8,
    pub bookmarked: Vec<usize>,
    /// The link under the pointer: its page, and its rect as fractions of the page
    pub link: Option<(usize, [f32; 4])>,
    /// Selected text and find's matches: page, rect as fractions of the page, what it is
    pub hl: Vec<(usize, [f32; 4], crate::text::Hl)>,
}

/// Whether a link does anything when clicked (a web or mail link Folio will hand on, or a page)
fn link_opens(l: &Link) -> bool {
    match &l.target {
        LinkTarget::Page(_) => true,
        LinkTarget::Uri(u) => folio_core::links::check(u).is_ok(),
    }
}

/// A rect given as fractions of the page `r`, in window pixels
fn on_page(r: Bounds<Pixels>, f: [f32; 4], rot: u8) -> Bounds<Pixels> {
    let f = folio_core::layout::turn(f, rot);
    let (w, h) = (r.size.width, r.size.height);
    Bounds {
        origin: point(r.origin.x + w * f[0], r.origin.y + h * f[1]),
        size: size(w * (f[2] - f[0]).max(0.), h * (f[3] - f[1]).max(0.)),
    }
}

/// The pages: shadow, paper, picture and the tiles that have faded in (`fade_layers` draws
/// those fading in, over this)
fn paint_pages(bounds: Bounds<Pixels>, draws: &[PageDraw], night: bool, window: &mut Window) {
    let shadows = theme::page_shadows();
    let o = bounds.origin;
    let at = |b: Bounds<Pixels>| Bounds { origin: point(b.origin.x + o.x, b.origin.y + o.y), size: b.size };
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for d in draws {
            let r = at(d.rect);
            window.paint_drop_shadows(r, Corners::default(), &shadows);
            window.paint_quad(fill(r, theme::page_paper(night)));
            if theme::is_dark() && !night {
                // On a dark desk a shadow doesn't show: a hairline edge keeps the page apart
                window.paint_quad(fill(r, gpui_kit::transparent_black()).border_widths(px(0.5)).border_color(alpha(hsla(0., 0., 1., 1.), 0.08)));
            }
            if let Some(img) = &d.base {
                let _ = window.paint_image(r, r, Corners::default(), img.clone(), 0, false);
            }
            for (b, img, shown) in &d.tiles {
                if *shown >= 1. {
                    let b = at(*b);
                    let _ = window.paint_image(r, b, Corners::default(), img.clone(), 0, false);
                }
            }
            if d.broken {
                let c = Bounds { origin: point(r.origin.x + r.size.width / 2. - px(12.), r.origin.y + r.size.height / 2. - px(1.)), size: size(px(24.), px(2.)) };
                window.paint_quad(fill(c, alpha(theme::ink(), 0.2)));
            }
        }
    });
}

/// Pictures fading in (a sharp page over its preview, a tile over the stretched page): each its
/// own layer at its opacity, over the pages and under the marks
fn fade_layers(draws: &[PageDraw]) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let layer = |r: Bounds<Pixels>, b: Bounds<Pixels>, img: Arc<RenderImage>, shown: f32| {
        div()
            .absolute()
            .left(r.origin.x)
            .top(r.origin.y)
            .w(r.size.width)
            .h(r.size.height)
            .opacity(shown)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let o = bounds.origin;
                        let img_b = Bounds { origin: point(o.x + (b.origin.x - r.origin.x), o.y + (b.origin.y - r.origin.y)), size: b.size };
                        let _ = window.paint_image(bounds, img_b, Corners::default(), img.clone(), 0, false);
                    },
                )
                .size_full(),
            )
            .into_any_element()
    };
    for d in draws {
        if let Some((img, shown)) = &d.fade {
            out.push(layer(d.rect, d.rect, img.clone(), *shown));
        }
        for (b, img, shown) in &d.tiles {
            if *shown < 1. {
                out.push(layer(d.rect, *b, img.clone(), *shown));
            }
        }
    }
    out
}

/// What's drawn over the pages: highlights, the link under the pointer, bookmark ribbons
fn paint_marks(bounds: Bounds<Pixels>, draws: &[PageDraw], marks: &Marks, window: &mut Window) {
    let o = bounds.origin;
    let at = |b: Bounds<Pixels>| Bounds { origin: point(b.origin.x + o.x, b.origin.y + o.y), size: b.size };
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for d in draws {
            let r = at(d.rect);
            for (_, f, kind) in marks.hl.iter().filter(|h| h.0 == d.page) {
                let b = on_page(r, *f, marks.rot);
                let (fill_c, edge) = crate::text::hl_colors(*kind, marks.night);
                let mut q = fill(b, fill_c).corner_radii(px(1.5));
                if let Some(e) = edge {
                    q = q.border_widths(px(1.)).border_color(e);
                }
                window.paint_quad(q);
            }
            if let Some((_, f)) = marks.link.filter(|(p, _)| *p == d.page) {
                // A soft wash over the link and a line under it, a little larger than its box
                let b = on_page(r, f, marks.rot);
                let b = Bounds { origin: point(b.origin.x - px(2.), b.origin.y - px(1.)), size: size(b.size.width + px(4.), b.size.height + px(2.)) };
                window.paint_quad(fill(b, alpha(theme::accent(), 0.12)).corner_radii(px(3.)));
                let line = Bounds { origin: point(b.origin.x + px(1.), b.origin.y + b.size.height - px(1.5)), size: size(b.size.width - px(2.), px(1.5)) };
                window.paint_quad(fill(line, alpha(theme::accent(), 0.65)));
            }
            if marks.bookmarked.contains(&d.page) {
                // A ribbon over the page's top edge, near its right corner
                let w = px(12.);
                let b = Bounds { origin: point(r.origin.x + r.size.width - px(36.), r.origin.y - px(3.)), size: size(w, px(22.)) };
                window.paint_quad(fill(b, theme::accent()).corner_radii(Corners { top_left: px(1.), top_right: px(1.), bottom_left: px(2.), bottom_right: px(2.) }));
            }
        }
    });
}

impl Render for FolioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.perf.borrow_mut().render_started();
        let now = Instant::now();
        // The window's title (task bars, window switchers): the document's, else its file's
        let title: SharedString = self.doc.viewer.as_ref().map_or("Folio".into(), |v| v.doc_title.clone().unwrap_or_else(|| v.title.clone()));
        let title: SharedString = match self.save_state(cx) {
            Some(state) if self.doc.viewer.is_some() => format!("{title} \u{2014} {state}").into(),
            _ => title,
        };
        // A quit from outside Folio (the Dock, a logout) waits for the question while there's
        // something it would lose
        kiln_ui::quit::hold(self.unsettled(cx));
        if title != self.win_title {
            window.set_window_title(&title);
            self.win_title = title;
        }
        self.unlock_frame(window, cx);
        // (Asked for where there was no window at hand)
        if std::mem::take(&mut self.later.leave_full) && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        if std::mem::take(&mut self.later.focus) {
            match self.doc.unlock.as_ref().map(|u| u.input.clone()) {
                Some(input) => input.update(cx, |s, cx| {
                    s.focus(window, cx);
                    s.select_all(window, cx);
                }),
                None => self.focus.focus(window, cx),
            }
        }
        let failed = self.doc.viewer.as_ref().is_some_and(|v| v.error.is_some() && !v.opened) || self.doc.unlock.is_some();
        let sliding = self.doc.sidebar.animating() || self.doc.ask.sliding();
        self.fit_columns(window);
        // Signed in from Settings: it closes, and the welcome shows on its own, not stacked
        // over it (VERIFY-CLEAN L-2)
        if self.ai.chatgpt.welcome && self.ai.settings.is_some() {
            self.close_settings(window, cx);
            self.ai.chatgpt.back_to_settings = true;
        }
        // and once it's read, Settings is back where the reader was (VERIFY-CLEAN2 N-3)
        if self.ai.chatgpt.back_to_settings && !self.ai.chatgpt.welcome {
            self.ai.chatgpt.back_to_settings = false;
            self.open_settings(true, window, cx);
        }
        let side_w = if self.doc.viewer.is_some() && !failed { self.doc.sidebar.width(now, cx) } else { 0. };
        let ask_w = if self.doc.viewer.is_some() && !failed { self.doc.ask.width(now, cx) } else { 0. };
        if sliding && !self.doc.sidebar.animating() && !self.doc.ask.sliding() {
            // The panel has stopped: like the end of a pinch, sharp pages can come now
            if let Some(v) = self.doc.viewer.as_mut() {
                v.zoom_ended();
            }
        }
        if self.doc.sidebar.animating() || self.doc.ask.animating() {
            window.request_animation_frame();
        }
        self.ask_frame(cx);
        // Presentation: the page alone (the panels keep their state for when it ends)
        let presenting = self.presenting();
        let (side_w, ask_w) = if presenting { (0., 0.) } else { (side_w, ask_w) };
        let content = match &self.doc.viewer {
            None => self.start_screen(cx),
            Some(_) => self.document(side_w + ask_w, window, cx),
        };
        let side = (side_w > 0.5).then(|| self.sidebar(side_w, cx));
        let ask = (ask_w > 0.5).then(|| self.ask_panel(ask_w, window, cx));
        let win_w = f32::from(window.viewport_size().width);
        let toolbar = (!presenting).then(|| self.toolbar(win_w, cx));
        let strip = self.strip_el(window, cx);
        let root = kiln_ui::shell::root_frame(div(), cx)
            .relative()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &Open, window, cx| this.prompt_open(window, cx)))
            .on_action(cx.listener(|this, _: &CloseDocument, _, cx| this.close_front(cx)))
            .on_action(cx.listener(|this, _: &CloseWindow, _, cx| this.guard(crate::saving::Then::Quit, cx)))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.step_tab(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.step_tab(-1, cx)))
            .on_action(cx.listener(|this, a: &SelectTab, _, cx| this.nth_tab(a.index, cx)))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(None, window, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| this.save_as(None, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleMarkup, window, cx| this.toggle_markup(window, cx)))
            .on_action(cx.listener(|this, a: &MarkupTool, window, cx| {
                if let Some(t) = crate::markup::Tool::KEYED.get(a.index) {
                    this.key_tool(*t, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Undo, window, cx| this.markup_undo(false, window, cx)))
            .on_action(cx.listener(|this, _: &Redo, window, cx| this.markup_undo(true, window, cx)))
            .on_action(cx.listener(|this, _: &DeleteEdit, window, cx| {
                if this.doc.markup.on {
                    this.markup_delete(window, cx);
                }
            }))
            // The menu bar's Quit (⌘Q) asks about unsaved edits too
            .on_action(cx.listener(|this, _: &kiln_ui::shell::Quit, _, cx| this.guard(crate::saving::Then::Quit, cx)))
            .on_action(|_: &MinimizeWindow, window: &mut Window, _: &mut App| window.minimize_window())
            .on_action(|_: &ZoomWindow, window: &mut Window, _: &mut App| window.zoom_window())
            .on_action(cx.listener(|this, _: &QuitFolio, _, cx| this.guard(crate::saving::Then::Quit, cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
                this.with_viewer(cx, |v| v.zoom_step(true));
                this.show_zoom(cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
                this.with_viewer(cx, |v| v.zoom_step(false));
                this.show_zoom(cx);
            }))
            .on_action(cx.listener(|this, _: &ActualSize, _, cx| {
                this.with_viewer(cx, |v| v.set_mode(ZoomMode::Free));
                this.show_zoom(cx);
            }))
            .on_action(cx.listener(|this, _: &FitWidth, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitWidth))))
            .on_action(cx.listener(|this, _: &FitPage, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitPage))))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page_down(true, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page_down(false, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| {
                if this.presenting() {
                    return this.step_page(1, cx);
                }
                this.with_viewer(cx, |v| v.glide_by(ARROW));
                this.show_bar(cx);
            }))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| {
                if this.presenting() {
                    return this.step_page(-1, cx);
                }
                this.with_viewer(cx, |v| v.glide_by(-ARROW));
                this.show_bar(cx);
            }))
            .on_action(cx.listener(|this, _: &ScrollLeft, _, cx| {
                if this.doc.viewer.as_ref().is_some_and(|v| v.paged && v.content_size().0 <= v.view_w + 1.) {
                    return this.step_page(-1, cx);
                }
                this.with_viewer(cx, |v| {
                    if v.content_size().0 > v.view_w + 1. {
                        v.scroll_by(-ARROW, 0.)
                    } else {
                        let p = v.current_page();
                        v.go_to_page(p.saturating_sub(1), true)
                    }
                })
            }))
            .on_action(cx.listener(|this, _: &ScrollRight, _, cx| {
                if this.doc.viewer.as_ref().is_some_and(|v| v.paged && v.content_size().0 <= v.view_w + 1.) {
                    return this.step_page(1, cx);
                }
                this.with_viewer(cx, |v| {
                    if v.content_size().0 > v.view_w + 1. {
                        v.scroll_by(ARROW, 0.)
                    } else {
                        let p = v.current_page();
                        v.go_to_page(p + 1, true)
                    }
                })
            }))
            .on_action(cx.listener(|this, _: &NextPage, _, cx| this.step_page(1, cx)))
            .on_action(cx.listener(|this, _: &PrevPage, _, cx| this.step_page(-1, cx)))
            .on_action(cx.listener(|this, _: &FirstPage, _, cx| this.with_viewer(cx, |v| v.go_to_page_remembering(0))))
            .on_action(cx.listener(|this, _: &LastPage, _, cx| this.with_viewer(cx, |v| v.go_to_page_remembering(usize::MAX))))
            .on_action(cx.listener(|this, _: &GoToPage, window, cx| this.open_goto(window, cx)))
            .on_action(cx.listener(|this, _: &Back, _, cx| this.go_back(true, cx)))
            .on_action(cx.listener(|this, _: &Forward, _, cx| this.go_back(false, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.show_panel(None, true, cx)))
            .on_action(cx.listener(|this, _: &ShowThumbnails, _, cx| this.show_panel(Some(Panel::Thumbs), true, cx)))
            .on_action(cx.listener(|this, _: &ShowOutline, _, cx| this.show_panel(Some(Panel::Outline), true, cx)))
            .on_action(cx.listener(|this, _: &ShowBookmarks, _, cx| this.show_panel(Some(Panel::Bookmarks), true, cx)))
            .on_action(cx.listener(|this, _: &ToggleBookmark, _, cx| this.toggle_bookmark(None, cx)))
            .on_action(cx.listener(|this, _: &ToggleNight, _, cx| this.toggle_night(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(false, window, cx)))
            .on_action(cx.listener(|this, _: &AskAI, window, cx| this.ask_about_selection(window, cx)))
            .on_action(cx.listener(|this, _: &ContinuousScroll, _, cx| this.set_paged(false, cx)))
            .on_action(cx.listener(|this, _: &PageByPage, _, cx| this.set_paged(true, cx)))
            .on_action(cx.listener(|this, _: &OnePage, _, cx| this.set_spread(folio_core::layout::Spread::Single, cx)))
            // A choice, as the menu's check marks say: choosing the layout in use keeps it
            // (VERIFY-CLEAN5 N-1)
            .on_action(cx.listener(|this, _: &TwoPages, _, cx| this.set_spread(folio_core::layout::Spread::Two, cx)))
            .on_action(cx.listener(|this, _: &TwoPagesCover, _, cx| this.set_spread(folio_core::layout::Spread::Cover, cx)))
            .on_action(cx.listener(|this, _: &RotateLeft, _, cx| this.rotate(-1, cx)))
            .on_action(cx.listener(|this, _: &RotateRight, _, cx| this.rotate(1, cx)))
            .on_action(cx.listener(|this, _: &Presentation, window, cx| this.toggle_present(window, cx)))
            .on_action(cx.listener(|this, a: &OpenRecent, _, cx| this.open_recent(a.index, cx)))
            .on_action(cx.listener(|this, _: &SaveCopy, window, cx| this.save_copy(window, cx)))
            .on_action(cx.listener(|this, _: &CopyPageImage, _, cx| this.copy_page_image(cx)))
            .on_action(|_: &FocusNextControl, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevControl, window, cx| window.focus_prev(cx))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.go_back(true, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.go_back(false, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleHud, _, cx| {
                this.hud = !this.hud;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                // The nearest thing first: the menu, Settings, Go to Page, the find bar, an
                // answer coming in, the Ask panel when it has the keyboard, the selection
                if this.markup_dismiss(window, cx) {
                } else if this.ai.model_menu.take().is_some() {
                    this.model_menu_dismissed(window, cx);
                } else if this.strip.menu.take().is_some() || this.doc.text.menu.take().is_some() || this.view_menu.take().is_some() || this.file_menu.take().is_some() {
                } else if this.presenting() {
                    this.toggle_present(window, cx);
                } else if this.ai.settings.is_some() {
                    this.close_settings(window, cx);
                } else if this.doc.unlock.is_some() {
                    this.close_tab(this.doc.id, cx);
                } else if this.goto.take().is_some() {
                    this.focus.focus(window, cx);
                } else if this.doc.find.as_ref().is_some_and(|f| f.closing.is_none()) {
                    this.close_find(window, cx);
                } else if this.doc.ask.history.is_some() && this.doc.ask.open {
                    this.close_history(window, cx);
                } else if this.doc.ask.running() {
                    this.ask_stop(cx);
                } else if this.doc.ask.open && (!this.focus.contains_focused(window, cx) || this.doc.text.sel.is_none()) {
                    this.close_ask(window, cx);
                } else if !this.focus.contains_focused(window, cx) {
                    // A toolbar control has the keyboard (Tab): back to the pages
                    this.focus.focus(window, cx);
                } else {
                    this.doc.text.sel = None;
                    this.doc.ask.settled = None;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy_selection(cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &FindNext, window, cx| {
                if this.doc.find.as_ref().is_some_and(|f| f.query.is_some()) {
                    this.find_step(true, cx);
                } else {
                    this.open_goto(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.find_step(false, cx)))
            .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| this.extend_selection(folio_core::select::Step::Left, cx)))
            .on_action(cx.listener(|this, _: &ExtendRight, _, cx| this.extend_selection(folio_core::select::Step::Right, cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.extend_selection(folio_core::select::Step::Up, cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.extend_selection(folio_core::select::Step::Down, cx)))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if this.strip.drag.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.end_tab_drag(cx);
                    } else {
                        this.drag_tab(f32::from(ev.position.x), cx);
                    }
                    return;
                }
                if this.doc.markup.drag.is_some() || this.doc.markup.drawing.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.markup_release(window, cx);
                    } else {
                        let (x, y) = this.in_pages(ev.position);
                        this.markup_drag_move(x, y, cx);
                    }
                    return;
                }
                if this.doc.text.drag.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.text_release(cx);
                    } else {
                        let (x, y) = this.in_pages(ev.position);
                        this.text_drag(x, y, cx);
                    }
                    return;
                }
                if this.doc.ask.drag.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.end_ask_drag(cx);
                    } else {
                        this.drag_ask_edge(f32::from(ev.position.x), cx);
                    }
                    return;
                }
                if this.doc.sidebar.drag.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.end_panel_drag(cx);
                    } else {
                        this.drag_panel(ev.position, cx);
                    }
                    return;
                }
                if this.thumb_drag.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.thumb_drag = None;
                        cx.notify();
                        return;
                    }
                    let y = this.in_pages(ev.position).1;
                    this.drag_thumb(y, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.end_tab_drag(cx);
                    this.markup_release(window, cx);
                    this.text_release(cx);
                    this.end_ask_drag(cx);
                    if this.doc.sidebar.drag.is_some() {
                        this.end_panel_drag(cx);
                    }
                    if this.thumb_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_drag_move::<ExternalPaths>(cx.listener(|this, _, _, cx| {
                if !this.drop_hover {
                    this.drop_hover = true;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.drop_hover = false;
                let mut pdfs: Vec<PathBuf> = paths.paths().iter().filter(|p| is_pdf(p)).cloned().collect();
                if pdfs.is_empty() {
                    pdfs.extend(paths.paths().first().cloned());
                }
                this.open_paths(pdfs, Instant::now(), cx);
            }))
            .children(toolbar)
            .children(strip)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .children(side)
                    // The pages' column has the keyboard focus and the reading keys (`bind_keys`)
                    .child(div().flex_1().min_w_0().flex().flex_col().min_h_0().key_context(if self.doc.markup.on { MARKUP_CONTEXT } else { DOC_CONTEXT }).track_focus(&self.focus).tab_index(0).child(content))
                    .children(ask),
            )
            .children(self.message_card(cx))
            // A file dragged over an open document: where it goes
            .when(self.drop_hover && self.doc.viewer.is_some(), |d| d.child(drop_overlay()))
            .children(self.view_menu_el(px(f32::from(window.viewport_size().height) - 16.), cx))
            .children(self.file_menu_el(px(f32::from(window.viewport_size().height) - 16.), cx))
            .children(self.tab_menu_el(px(f32::from(window.viewport_size().height) - 16.), cx))
            .children(self.model_menu_el(cx))
            .children(self.settings_sheet(cx))
            .children(self.sign_sheet_el(cx))
            .children(self.ask_sheet_el(cx))
            .children(self.plan_welcome(cx));
        root
    }
}

impl FolioApp {
    /// The side and Ask panels fitted to the window as it is now (`ask::fit_columns`): their
    /// widths this frame, and how wide each may be dragged
    fn fit_columns(&mut self, window: &Window) {
        let point = f32::from(zpx(1.)).max(0.1);
        let win = f32::from(window.viewport_size().width) / point;
        let side = if self.doc.sidebar.open { self.doc.sidebar.panel_w } else { 0. };
        let ask = if self.doc.ask.open { self.doc.ask.w } else { 0. };
        let (s, a) = crate::ask::fit_columns(win, side, ask, self.doc.sidebar.first);
        self.doc.sidebar.squeezed = side > 0. && s == 0.;
        self.doc.ask.squeezed = ask > 0. && a == 0.;
        if ask > 0. && a > 0. {
            self.doc.ask.fit_w = a;
        }
        if side > 0. && s > 0. {
            self.doc.sidebar.fit_w = s;
        }
        self.doc.ask.max_w = crate::ask::fit_columns(win, s, crate::ask::PANEL_MAX, false).1;
        let room = win - crate::ask::DOC_MIN - if self.doc.ask.open { a } else { 0. };
        self.doc.sidebar.max_w = room.max(crate::panels::PANEL_MIN);
    }
}

/// The title of the outline entry `page` (from 0) is in, once the outline is in
pub fn outline_title(v: &Viewer, page: u32) -> Option<String> {
    v.outline.as_ref()?.iter().rev().find(|it| it.dest.is_some_and(|d| d.page <= page)).map(|it| it.title.clone())
}

fn is_pdf(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

impl FolioApp {
    /// Each text field's contents and the current page (dev steps: typing tests). The key field
    /// gives only its length.
    pub fn fields_line(&self, cx: &App) -> String {
        let ask = self.doc.ask.input.as_ref().map(|(i, _)| i.read(cx).value().to_string());
        let find = self.doc.find.as_ref().map(|f| f.input.read(cx).value().to_string());
        let goto = self.goto.as_ref().map(|(i, _)| i.read(cx).value().to_string());
        let key = self.ai.settings.as_ref().map(|s| s.key_input.read(cx).value().chars().count());
        let q = |v: Option<String>| v.map_or("null".into(), |v| format!("{v:?}"));
        format!(
            "{{\"kind\":\"fields\",\"ask\":{},\"find\":{},\"goto\":{},\"key_chars\":{},\"page\":{},\"y\":{:.0},\"selection\":{}}}",
            q(ask),
            q(find),
            q(goto),
            key.map_or("null".into(), |n| n.to_string()),
            self.doc.viewer.as_ref().map_or(0, |v| v.current_page() + 1),
            self.doc.viewer.as_ref().map_or(0., |v| v.sy),
            self.doc.text.sel.is_some(),
        )
    }
}

impl Focusable for FolioApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_get_thousands_separators() {
        assert_eq!(super::fmt_n(5), "5");
        assert_eq!(super::fmt_n(5364), "5,364");
        assert_eq!(super::fmt_n(1234567), "1,234,567");
    }

    #[test]
    fn base_zoom_is_a_point_per_96th_inch_off_mac() {
        if !cfg!(target_os = "macos") {
            assert!((crate::viewer::BASE_ZOOM - 4. / 3.).abs() < 1e-12);
        }
    }
}

/// Log why no file chooser could open (the reader is told only that it couldn't): on Linux the
/// chooser is the desktop portal's, which a bare window manager may not run
fn no_chooser(why: Option<String>) {
    log::warn!("no file chooser could open: {}", why.as_deref().unwrap_or("its answer was dropped"));
}
