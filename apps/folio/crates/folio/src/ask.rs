//! Ask AI (SPEC §4, M4): select text, ask, and read a streamed answer in a panel at the right.
//!
//! - Asking starts from a selection: the small "Ask" pill that settles beside it, ⌘↩, or the
//!   right-click menu. The panel slides in with the passage quoted and the cursor in its field.
//! - A question goes to OpenAI only when the reader sends it. The first time, the panel says
//!   what will go. The work runs on a thread of its own (`folio_core::ai::session`); the answer
//!   streams into a Markdown view, page citations are links that go to the page and flash the
//!   words cited, and follow-up questions keep the thread.
//! - The key is read from the system's secret store once per session, when it is first needed.

use crate::app::FolioApp;
use crate::theme;
use crate::viewer::Viewer;
use folio_core::ai::openai::{self, AskError, Context as Passage, Turn};
use folio_core::ai::session::{self, Sent, Update};
use folio_core::ai::{cite, math, net, secrets};
use folio_core::store::ChatId;
use gpui_kit::base::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::base::text::TextView;
use gpui_kit::component::text::TextViewState;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::motion::Easing;
use kiln_ui::px as zpx;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The panel's width, unzoomed points
pub const PANEL_W: f32 = 384.;
/// The panel's width can be dragged between these (points)
pub const PANEL_MIN: f32 = 300.;
pub const PANEL_MAX: f32 = 760.;
/// The pages keep at least this much room beside the panels (points): the Ask panel narrows
/// toward its least width to leave it
pub const DOC_MIN: f32 = 320.;
/// In a window too narrow for that, the pages still keep this much: the side panel hides, and
/// the Ask panel narrows past its least width, down to `ASK_FLOOR`
pub const DOC_FLOOR: f32 = 240.;
pub const ASK_FLOOR: f32 = 260.;
/// The least window (points): the pages' floor beside the narrower of the two panels at its
/// least, with room to spare, so either panel always fits (VERIFY-CLEAN4 N-2). macOS, X11 and
/// Wayland all hold the window to it.
pub const WINDOW_MIN: (f32, f32) = (520., 380.);
/// Below `WINDOW_MIN` (an interface zoomed in, or a window manager that ignores the minimum) a
/// side panel asked for still shows at its least; the pages keep what's left, down to this
const DOC_LEAST: f32 = 120.;

/// The side panel's and the Ask panel's widths in a window `win` points wide, given the widths
/// they'd like (0: closed). The window is never overfilled: the Ask panel gives way first (down
/// to its least width), then the side panel hides, then the Ask panel narrows further, so the
/// pages always keep room (VERIFY-CLEAN B-2). Worked out every frame, so a resized window
/// re-fits at once; what the reader chose is kept for when there's room again.
///
/// `side_first`: the reader asked for the side panel last, so when the window can't hold both
/// it is the Ask panel that steps aside (VERIFY-CLEAN2 M-3: the sidebar button lit up and
/// showed nothing). A side panel shown alone narrows to fit, down to its least width, rather
/// than hiding (VERIFY-CLEAN3 M-2: one dragged wide never came back in a narrower window).
pub fn fit_columns(win: f32, side: f32, ask: f32, side_first: bool) -> (f32, f32) {
    let ask_beside = |side: f32| {
        if ask <= 0. {
            return 0.;
        }
        ask.min((win - side - DOC_MIN).max(PANEL_MIN)).min((win - side - DOC_FLOOR).max(ASK_FLOOR)).max(0.)
    };
    // Alone: as wide as chosen, or as the pages leave room for; in a window narrower than any
    // Folio allows, at its least (the button must always do something)
    let side_alone = || {
        let s = side.min(win - DOC_FLOOR);
        if s >= crate::panels::PANEL_MIN {
            s
        } else if win - crate::panels::PANEL_MIN >= DOC_LEAST {
            crate::panels::PANEL_MIN.min(side)
        } else {
            0.
        }
    };
    let a = ask_beside(side);
    if side > 0. && win - side - a < DOC_FLOOR {
        if ask <= 0. || side_first {
            let s = side_alone();
            if s > 0. {
                return (s, 0.);
            }
        }
        return (0., ask_beside(0.));
    }
    (side, a)
}

/// The Ask pill's forms: with its word, a shorter one, a round button (the word in its tooltip)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PillKind {
    Wide,
    Short,
    Round,
}

/// The pill shows once a selection has been still this long
const PILL_DELAY: Duration = Duration::from_millis(320);
const PILL_FADE: Duration = Duration::from_millis(140);
/// A cited passage glows this long
const FLASH: Duration = Duration::from_millis(1800);
/// What goes with a question: the selection (at most), the text either side of it, and in the
/// text fallback, pages either side and their text (at most)
const MAX_SELECTION: usize = 12_000;
const NEARBY: usize = 1_500;
const FALLBACK_PAGES: usize = 3;
const FALLBACK_CHARS: usize = 120_000;
/// How often streamed words reach the answer's view
const APPLY_EVERY: Duration = Duration::from_millis(120);
/// How long a question waits for those pages' text to be read
const FALLBACK_WAIT_MS: u64 = 3000;

/// The settings keys
pub const SET_CONNECTED: &str = "ai_connected";
pub const SET_MODEL: &str = "ai_model";
pub const SET_HINT: &str = "ai_key_hint";
const SET_FILE: &str = "ai_file:";

/// Ask AI's state for the whole app: settings, the key once read (each tab has its own [`Panel`])
pub struct Ai {
    pub connected: bool,
    pub model: String,
    /// The model switcher is open, with this entry lit (the keyboard's place in it)
    pub model_menu: Option<usize>,
    /// Where the switcher's button is (last frame), so its menu opens against it
    model_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// The button's and the menu's keyboard focus
    model_focus: Option<(FocusHandle, FocusHandle)>,
    /// The key's last characters, to recognise it in Settings
    pub hint: String,
    key: Option<String>,
    /// The keyring holding the key was locked when Folio last looked
    pub locked: bool,
    /// When streamed words last reached an answer's view, and whether a frame is due for more
    applied: Option<Instant>,
    apply_timer: bool,
    pub store: Option<Arc<secrets::Store>>,
    /// Uploaded copies by document: file id, expiry (Unix s), the key's tag
    files: HashMap<i64, (String, u64, String)>,
    pub settings: Option<crate::settings::Sheet>,
    /// The thread, drawn as a cached view: the pages scrolling beside it don't lay it out again
    thread: Option<Entity<AskThread>>,
    /// What the thread showed when last drawn (`ask_frame` redraws it when this changes)
    thread_sig: u64,
    /// Sign in with ChatGPT (`signin.rs`)
    pub chatgpt: crate::signin::ChatGpt,
    /// Try Again as last painted: its bounds and label (dev steps: a frozen card shows here)
    pub retry_painted: Painted,
    /// Where the last answer's text was last painted (dev steps: a real drag over it)
    pub answer_painted: Painted,
}

/// Where something was last painted, and what it said
pub type Painted = std::rc::Rc<std::cell::RefCell<Option<(Bounds<Pixels>, SharedString)>>>;

/// One document's Ask panel: its conversation, and the pill and flash on its pages
pub struct Panel {
    /// The selection settled at (the pill waits a moment after)
    pub settled: Option<Instant>,
    flash: Option<Flash>,
    pub open: bool,
    anim: Option<(f32, f32, Instant)>,
    pub turns: Vec<UiTurn>,
    /// The passage the next question is about
    pub pending: Option<Passage>,
    pub(crate) input: Option<(Entity<TextareaState>, Subscription)>,
    running: Option<Arc<AtomicBool>>,
    /// Bumped by a new thread, so a stale thread's updates are dropped
    gen: u64,
    pub scroll: ScrollHandle,
    /// Keep the newest words in view (until the reader scrolls up)
    pub follow: bool,
    /// Its width (points, unzoomed; dragged at its left edge, remembered)
    pub w: f32,
    /// The width it has now: `w`, or less when the window is narrow (`fit_columns`)
    pub fit_w: f32,
    /// Open, but hidden this frame: the window is too narrow, and the side panel was asked for last
    pub squeezed: bool,
    /// The widest the window allows now
    pub max_w: f32,
    /// The field's placeholder now
    hint: &'static str,
    /// The left edge held: where the pointer was (window px) and the width then
    pub drag: Option<(f32, f32)>,
    /// The chat these turns are kept as (made when the first is kept)
    pub chat: Option<ChatId>,
    /// The number the next turn kept gets in it
    pub(crate) next_n: u32,
    /// The list of chats, shown in place of the thread
    pub history: Option<crate::chats::History>,
    /// A chat asked of the store, shown when it comes
    pub loading: Option<ChatId>,
}

pub struct UiTurn {
    pub turn: Turn,
    view: Entity<TextViewState>,
    /// The question, as text the window's selection runs through in its place among the answers
    question: Entity<TextViewState>,
    /// The view is behind the answer (it is updated once a frame)
    dirty: bool,
    pub state: State,
    /// How the document went, when not as a file
    pub note: Option<String>,
    started: Instant,
    pub first_ms: Option<f64>,
    pub done_ms: Option<f64>,
    /// Failed with a wait asked for: when Try Again may be pressed, and the countdown's ticks
    until: Option<Instant>,
    _tick: Option<Task<()>>,
    /// Its number in the chat, once kept
    pub(crate) n: Option<u32>,
}

impl UiTurn {
    pub(crate) fn new(turn: Turn, state: State, cx: &mut App) -> UiTurn {
        let view = cx.new(|cx| TextViewState::markdown("", cx));
        let question = cx.new(|cx| TextViewState::markdown(&literal(&turn.question), cx));
        UiTurn {
            // A kept answer is shown at once (`ask_frame` parses it)
            dirty: !turn.answer.is_empty(),
            turn,
            view,
            question,
            state,
            note: None,
            started: Instant::now(),
            first_ms: None,
            done_ms: None,
            until: None,
            _tick: None,
            n: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting(&'static str),
    Streaming,
    Done,
    Stopped,
    Failed(AskError),
}

struct Flash {
    page: usize,
    quote: Option<String>,
    /// Fractions of the page; empty: the whole page
    rects: Vec<[f32; 4]>,
    resolved: bool,
    start: Instant,
}

impl Ai {
    pub fn new() -> Ai {
        Ai {
            connected: false,
            model: openai::default_model().to_string(),
            model_menu: None,
            model_anchor: Default::default(),
            model_focus: None,
            hint: String::new(),
            key: None,
            locked: false,
            applied: None,
            apply_timer: false,
            store: None,
            files: HashMap::new(),
            settings: None,
            thread: None,
            thread_sig: 0,
            chatgpt: crate::signin::ChatGpt::new(),
            retry_painted: Default::default(),
            answer_painted: Default::default(),
        }
    }

    /// From the store's settings at startup
    pub fn load(&mut self, s: &HashMap<String, String>) {
        self.chatgpt.load(s);
        self.connected = s.get(SET_CONNECTED).map(String::as_str) == Some("1");
        self.hint = s.get(SET_HINT).cloned().unwrap_or_default();
        if let Some(m) = s.get(SET_MODEL).filter(|m| openai::MODELS.iter().any(|x| x.0 == m.as_str())) {
            self.model = m.clone();
        }
        for (k, v) in s {
            let Some(doc) = k.strip_prefix(SET_FILE).and_then(|d| d.parse::<i64>().ok()) else { continue };
            let mut p = v.split('|');
            if let (Some(id), Some(exp), Some(tag)) = (p.next(), p.next().and_then(|e| e.parse().ok()), p.next()) {
                if !id.is_empty() {
                    self.files.insert(doc, (id.to_string(), exp, tag.to_string()));
                }
            }
        }
    }

    pub fn set_key(&mut self, key: Option<String>) {
        self.key = key;
    }

    /// The key, once read
    pub fn key_now(&self) -> Option<String> {
        self.key.clone()
    }
}

impl Default for Panel {
    fn default() -> Panel {
        Panel { settled: None, flash: None, open: false, anim: None, turns: Vec::new(), pending: None, input: None, running: None, gen: 0, scroll: ScrollHandle::new(), follow: true, w: PANEL_W, fit_w: PANEL_W, squeezed: false, max_w: PANEL_MAX, hint: "", drag: None, chat: None, next_n: 0, history: None, loading: None }
    }
}

impl Panel {
    /// The width now (it eases open and shut like the side panel)
    pub fn width(&mut self, now: Instant, cx: &App) -> f32 {
        let full = if self.squeezed { 0. } else { f32::from(zpx(self.fit_w)) };
        let p = &mut *self;
        let Some((from, to, t0)) = p.anim else { return if p.open { full } else { 0. } };
        let t = (now - t0).as_secs_f32() / Duration::from_millis(motion_ms(cx)).as_secs_f32();
        if t >= 1. {
            p.anim = None;
            return to * full;
        }
        (from + (to - from) * Easing::EaseOutQuint.apply(t)) * full
    }

    pub fn animating(&self) -> bool {
        self.anim.is_some() || self.flash.as_ref().is_some_and(|f| f.start.elapsed() < FLASH)
    }

    pub fn set_open(&mut self, open: bool) {
        let p = &mut *self;
        if p.open == open {
            return;
        }
        let now = Instant::now();
        let from = match p.anim {
            Some((f, t, t0)) => f + (t - f) * ((now - t0).as_secs_f32() / 0.3).min(1.),
            None => {
                if p.open {
                    1.
                } else {
                    0.
                }
            }
        };
        p.open = open;
        p.anim = Some((from, if open { 1. } else { 0. }, now));
    }

    /// The panel is sliding
    pub fn sliding(&self) -> bool {
        self.anim.is_some()
    }

    /// A question is on its way: its key being read, its PDF uploading, or its answer coming
    pub fn running(&self) -> bool {
        self.running.is_some() || self.turns.last().is_some_and(|t| matches!(t.state, State::Waiting(_) | State::Streaming))
    }
}

fn motion_ms(cx: &App) -> u64 {
    use kiln_ui::theme::ThemeExt;
    if crate::theme::reduce_motion() {
        return 1;
    }
    u64::from(cx.kiln_theme().motion.normal_ms.max(1))
}

/// An answer as the view shows it: math in the forms it typesets (while the answer streams, a
/// display still being written waits for its end; a formula folio-math can't read shows as
/// written), citations as links (never inside a formula), and each table row marked for the
/// fade at a cut edge
fn display(md: &str, pages: usize, streaming: bool) -> String {
    crate::tables::mark(&cite::link_within(&math::render_checked(md, streaming, &crate::texmath::readable), pages))
}

/// The answer's citation links, as `display` makes them
fn linked(md: &str, pages: usize) -> String {
    cite::link_within(&math::render(md, false), pages)
}

/// New words in an answer fade in as they stream (the kit's stream fade; the answer view is the
/// kit's base view, which takes Folio's own style per answer)
fn answer_motion() -> gpui_kit::base::text::TextViewMotion {
    use std::time::Duration;
    gpui_kit::base::text::TextViewMotion::default()
        .with_stream_fade(Duration::from_millis(280))
        .with_stream_fade_stagger(Duration::from_millis(10))
        .with_stream_fade_easing(gpui_kit::base::Easing::EaseOut)
}

fn take_chars(s: &str, n: usize, from_end: bool) -> String {
    let count = s.chars().count();
    if count <= n {
        return s.to_string();
    }
    if from_end {
        format!("…{}", s.chars().skip(count - n).collect::<String>())
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// Pieces of text joined as they sit on the page: with a space between them (the page's own
/// break between two characters isn't part of either), never "(2020).Before"
fn seam(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" ")
}

/// The Ask field's placeholder: about the passage in the chip, a follow-up in a thread, or
/// just "Ask…"
pub fn placeholder(passage: bool, thread: bool) -> &'static str {
    if passage {
        "Ask about the selection\u{2026}"
    } else if thread {
        "Ask a follow-up\u{2026}"
    } else {
        "Ask\u{2026}"
    }
}

fn pages_label((a, b): (usize, usize)) -> String {
    if a == b {
        format!("p. {a}")
    } else {
        format!("pp. {a}\u{2013}{b}")
    }
}

impl FolioApp {
    /// The passage under the selection: its text, pages and surroundings. None without a
    /// selection, or while its pages' text hasn't come.
    fn passage(&mut self) -> Option<Passage> {
        let sel = self.doc.text.sel.filter(|s| !s.is_empty())?;
        let text = self.selection_text(&sel)?;
        let v = self.doc.viewer.as_ref()?;
        let (a, b) = sel.range();
        let (pa, pb) = (a.page as usize, (b.page as usize).min(v.pages.saturating_sub(1)));
        let before = v.text(pa).and_then(|t| sel.on_page(pa, t.chars.len()).map(|(s, _)| t.copy(0, s).to_string())).unwrap_or_default();
        let after = v.text(pb).and_then(|t| sel.on_page(pb, t.chars.len()).map(|(_, e)| t.copy(e, t.chars.len()).to_string())).unwrap_or_default();
        let nearby = seam(&[&take_chars(before.trim_end(), NEARBY, true), text.trim(), &take_chars(after.trim_start(), NEARBY, false)]);
        Some(Passage { selection: take_chars(text.trim(), MAX_SELECTION, false), pages: (pa + 1, pb + 1), nearby })
    }

    /// ⌘↩, the pill, or the menu: open the panel about the selection
    pub fn ask_about_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.text.menu = None;
        if self.doc.viewer.as_ref().is_none_or(|v| !v.opened) {
            return;
        }
        let passage = self.passage();
        if passage.is_none() && self.doc.text.sel.is_some_and(|s| !s.is_empty()) {
            self.tell("The selection's text isn't ready yet. Try again in a moment.", cx);
        }
        if passage.is_some() {
            self.doc.ask.pending = passage;
        }
        self.doc.ask.settled = None;
        self.open_ask(window, cx);
    }

    pub fn open_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.ask.set_open(true);
        // Asked for last: in a window too narrow for both, the side panel steps aside for it
        self.doc.sidebar.first = false;
        let input = self.ask_input(window, cx);
        input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn close_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.ask.set_open(false);
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn toggle_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.ask.open && self.doc.ask.squeezed {
            // Hidden for the side panel: the button shows it again
            self.open_ask(window, cx);
        } else if self.doc.ask.open {
            self.close_ask(window, cx);
        } else if self.doc.text.sel.is_some_and(|s| !s.is_empty()) {
            self.ask_about_selection(window, cx);
        } else {
            self.open_ask(window, cx);
        }
    }

    fn ask_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some((i, _)) = &self.doc.ask.input {
            return i.clone();
        }
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true).placeholder(placeholder(self.doc.ask.pending.is_some(), false)));
        let sub = cx.subscribe_in(&input, window, |this: &mut FolioApp, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = ev {
                this.ask_send(window, cx);
            }
        });
        self.doc.ask.input = Some((input.clone(), sub));
        input
    }

    /// The field's question, asked
    pub fn ask_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.doc.ask.input.as_ref().map(|(i, _)| i.clone()) else { return };
        let q = input.read(cx).value().trim().to_string();
        if q.is_empty() || self.doc.ask.running() {
            return;
        }
        if self.ai_provider().is_none() {
            cx.notify();
            return;
        }
        input.update(cx, |s, cx| s.set_value("", window, cx));
        self.ask(q, cx);
    }

    /// Ask `question` (about the pending passage, if any) as the thread's next turn
    pub fn ask(&mut self, question: String, cx: &mut Context<Self>) {
        let context = self.doc.ask.pending.take();
        let t = UiTurn::new(Turn { question, context, answer: String::new() }, State::Waiting("Reading the PDF…"), cx);
        self.doc.ask.turns.push(t);
        // The question shows at once, under the thread, wherever it was scrolled to
        self.doc.ask.follow = true;
        self.doc.ask.scroll.scroll_to_bottom();
        let gen = self.doc.ask.gen;
        let n = self.doc.ask.turns.len();
        let tab = self.doc.id;
        self.with_auth(cx, move |this, auth, cx| {
            this.in_doc(tab, |this| {
                // Unless stopped, or the thread was replaced, while the key or sign-in was being read
                let p = &this.doc.ask;
                if p.gen == gen && p.turns.len() == n && p.turns.last().is_some_and(|t| matches!(t.state, State::Waiting(_))) {
                    match auth {
                        Ok(a) => this.ask_start(a, cx),
                        Err(e) => this.ask_failed(e, cx),
                    }
                }
            });
        });
        cx.notify();
    }

    /// Run `then` once the key is at hand (read from the store the first time; `with_auth`
    /// says what pays)
    pub(crate) fn with_key(&mut self, cx: &mut Context<Self>, then: impl FnOnce(&mut FolioApp, &mut Context<Self>) + 'static) {
        if self.ai.key.is_some() {
            return then(self, cx);
        }
        let store = self.ai.store.clone();
        let dir = crate::DIRS.data_dir();
        cx.spawn(async move |this, cx| {
            let (store, key) = cx
                .background_executor()
                .spawn(async move {
                    let store = store.unwrap_or_else(|| Arc::new(secrets::open(&dir)));
                    let key = store.store.get(secrets::SERVICE, secrets::OPENAI_KEY);
                    (store, key)
                })
                .await;
            this.update(cx, |this, cx| {
                this.ai.store = Some(store);
                this.ai.locked = false;
                match key {
                    Ok(Some(k)) => this.ai.key = Some(String::from_utf8_lossy(&k).trim().to_string()),
                    Ok(None) => {}
                    Err(e) if secrets::is_locked(&e) => this.ai.locked = true,
                    Err(e) => log::warn!("ask: couldn't read the key: {e}"),
                }
                then(this, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The pages around the passage (1-based) whose text goes when the file can't
    fn fallback_range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let v = self.doc.viewer.as_ref()?;
        let (pa, pb) = self.doc.ask.turns.iter().rev().find_map(|t| t.turn.context.as_ref().map(|c| c.pages)).unwrap_or_else(|| {
            let p = v.current_page() + 1;
            (p, p)
        });
        Some(pa.saturating_sub(FALLBACK_PAGES).max(1)..=(pb + FALLBACK_PAGES).min(v.pages))
    }

    /// A page's text if it's here: read for the view, or by the search index
    fn page_text(v: &Viewer, p: usize) -> Option<String> {
        v.text(p - 1).map(|t| t.text.to_string()).or_else(|| v.index.pages.get(p - 1).cloned().flatten().map(|s| s.to_string()))
    }

    /// Start answering the last turn: first make sure the text of the pages around the passage
    /// is at hand (asked of the workers, waited for briefly), so that whenever the file can't go
    /// whole (over 50 MB, or its upload fails) those pages' text goes, not only the ones that
    /// happened to be loaded (VERIFY-M4 M-4)
    fn ask_start(&mut self, key: session::Auth, cx: &mut Context<Self>) {
        let Some(range) = self.fallback_range() else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.doc.ask.running = Some(cancel.clone());
        let missing: Vec<usize> = match self.doc.viewer.as_mut() {
            Some(v) => {
                let missing: Vec<usize> = range.clone().filter(|&p| Self::page_text(v, p).is_none()).collect();
                for &p in &missing {
                    v.want_text(p - 1);
                }
                missing
            }
            None => return,
        };
        if missing.is_empty() {
            return self.ask_go(key, cancel, cx);
        }
        log::info!("ask: reading pages {missing:?} first");
        let tab = self.doc.id;
        let gen = self.doc.ask.gen;
        let n = self.doc.ask.turns.len();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let deadline = Instant::now() + Duration::from_millis(FALLBACK_WAIT_MS);
            loop {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                let go = this
                    .update(cx, |this, cx| this.in_doc(tab, |this| {
                        let ready = this.doc.viewer.as_ref().is_some_and(|v| missing.iter().all(|&p| Self::page_text(v, p).is_some()));
                        if !ready && Instant::now() < deadline {
                            // Keep the frames coming: the viewer asks its workers on a frame (or
                            // now, in a tab that has been left)
                            if let Some(v) = this.doc.viewer.as_mut() {
                                v.pump(&mut this.engine);
                            }
                            cx.notify();
                            return false;
                        }
                        let p = &this.doc.ask;
                        if p.gen == gen && p.turns.len() == n && !cancel.load(Ordering::Relaxed) {
                            this.ask_go(key.clone(), cancel.clone(), cx);
                        }
                        true
                    }))
                    .ok()
                    .flatten()
                    .unwrap_or(true);
                if go {
                    break;
                }
            }
        })
        .detach();
    }

    /// The thread as sent: a failed turn isn't (its passage goes with the next question), and
    /// an answer stopped part way says it was cut short (VERIFY-M4 L-5)
    fn turns_to_send(&self) -> Vec<Turn> {
        let all = &self.doc.ask.turns;
        let mut out: Vec<Turn> = Vec::new();
        let mut carry = None;
        for (j, t) in all.iter().enumerate() {
            let mut turn = t.turn.clone();
            if j + 1 < all.len() {
                let kept = !turn.answer.trim().is_empty();
                match &t.state {
                    State::Done => {}
                    // What came before the reader stopped it, or Folio did (too long, too slow)
                    State::Stopped | State::Failed(AskError::LongAnswer | AskError::TooSlow { started: true, .. }) if kept => {
                        turn.answer.push_str("\n\n[This answer was cut short.]")
                    }
                    _ => {
                        carry = turn.context.take().or(carry);
                        continue;
                    }
                }
            }
            if turn.context.is_none() {
                turn.context = carry.take();
            } else {
                carry = None;
            }
            out.push(turn);
        }
        out
    }

    fn ask_go(&mut self, auth: session::Auth, cancel: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let (Some(v), Some(i), Some(range)) = (self.doc.viewer.as_ref(), self.doc.ask.turns.len().checked_sub(1), self.fallback_range()) else { return };
        let now_s = kiln_core::time::now_ms() / 1000;
        let doc = self.doc.doc_key;
        // An uploaded copy is the key's alone; the ChatGPT plan sends the PDF each time
        let (tag, file_id, model) = match &auth {
            session::Auth::Key(key) => {
                let tag = net::key_tag(key);
                let file_id = doc
                    .and_then(|d| self.ai.files.get(&d))
                    .filter(|(_, exp, t)| *t == tag && (*exp == 0 || *exp > now_s as u64 + 3600))
                    .map(|(id, _, _)| id.clone());
                (tag, file_id, self.ai.model.clone())
            }
            session::Auth::Plan(_) => (String::new(), None, self.ai.chatgpt.model.clone()),
        };
        let mut pages = Vec::new();
        let mut total = 0;
        for p in range {
            if let Some(t) = Self::page_text(v, p) {
                total += t.len();
                if total > FALLBACK_CHARS {
                    break;
                }
                pages.push((p, t));
            }
        }
        let job = session::Job {
            base: net::base(),
            auth,
            model,
            pdf: v.path.clone(),
            title: v.title.to_string(),
            page_count: v.pages,
            turns: self.turns_to_send(),
            file_id,
            pages,
            locked: self.doc.password.is_some(),
        };
        if crate::dev::requested() {
            let got: Vec<usize> = job.pages.iter().map(|(p, _)| *p).collect();
            log::info!("ask: the pages' text at hand: {got:?}");
        }
        self.doc.ask.running = Some(cancel.clone());
        let gen = self.doc.ask.gen;
        let tab = self.doc.id;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Update>();
        std::thread::Builder::new()
            .name("folio-ask".into())
            .spawn(move || session::run(job, &cancel, |u| drop(tx.unbounded_send(u))))
            .ok();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(u) = rx.next().await {
                // (Its tab may be behind another by now, or closed)
                let alive = this.update(cx, |this, cx| this.in_doc(tab, |this| this.ask_update(gen, i, doc, &tag, u, cx)).is_some()).unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    fn ask_update(&mut self, gen: u64, i: usize, doc: Option<i64>, tag: &str, u: Update, cx: &mut Context<Self>) {
        if gen != self.doc.ask.gen {
            return;
        }
        let Some(t) = self.doc.ask.turns.get_mut(i) else { return };
        let ms = t.started.elapsed().as_secs_f64() * 1000.;
        match u {
            Update::Uploading => t.state = State::Waiting("Sending the PDF…"),
            Update::Uploaded(id, exp) => {
                if let (Some(d), false) = (doc, tag.is_empty()) {
                    let exp = exp.unwrap_or(0);
                    self.ai.files.insert(d, (id.clone(), exp, tag.to_string()));
                    self.remember_setting(&format!("{SET_FILE}{d}"), format!("{id}|{exp}|{tag}"));
                }
            }
            Update::Models(m) => {
                self.ai_plan_models(m, cx);
                return;
            }
            Update::Sending(sent) => {
                t.state = State::Waiting("Thinking…");
                t.note = match sent {
                    Sent::File => None,
                    Sent::TextTooLarge(_) => Some("Sent the nearby pages\u{2019} text: the PDF is over 50 MB.".into()),
                    Sent::TextUploadFailed(why) => Some(format!("Sent the nearby pages\u{2019} text: the PDF couldn\u{2019}t be sent ({why}).")),
                    Sent::TextLocked => Some("Sent the nearby pages\u{2019} text: the PDF itself needs its password.".into()),
                    Sent::TextTooLong => Some("Sent the nearby pages\u{2019} text: the PDF is too long for the model.".into()),
                };
            }
            Update::Delta(d) => {
                if t.first_ms.is_none() {
                    t.first_ms = Some(ms);
                }
                t.state = State::Streaming;
                t.turn.answer.push_str(&d);
                t.dirty = true;
            }
            Update::Done => {
                t.state = State::Done;
                t.done_ms = Some(ms);
                t.dirty = true;
                self.doc.ask.running = None;
                self.keep_turn(i);
            }
            Update::Cancelled => {
                t.state = State::Stopped;
                t.dirty = true;
                self.doc.ask.running = None;
                self.keep_turn(i);
            }
            Update::Failed(e) => {
                let ended = matches!(e, AskError::SignedOut | AskError::Refused { .. });
                let refused = matches!(e, AskError::Refused { .. }).then(|| (e.detail(), e == AskError::Refused { revoked: false }));
                let off = e == AskError::PlanOff;
                let wait = e.retry_after();
                t.state = State::Failed(e);
                t.dirty = true;
                self.doc.ask.running = None;
                // What came before it failed (too long, too slow) is kept, as a stopped answer is
                self.keep_turn(i);
                if let Some(s) = wait {
                    self.ask_countdown(i, s, cx);
                }
                if ended {
                    self.ai_plan_ended(cx);
                    // Settings says so too, where the reader can act on it
                    if let Some(said) = refused {
                        self.ai.chatgpt.msg = Some(said);
                    }
                } else if off {
                    self.ai_plan_off(cx);
                }
            }
        }
        cx.notify();
    }

    /// A wait OpenAI asked for (VERIFY-CLEAN2 L-3): Try Again counts it down, a second at a
    /// time, and is pressable once it's over
    fn ask_countdown(&mut self, i: usize, secs: u64, cx: &mut Context<Self>) {
        let Some(t) = self.doc.ask.turns.get_mut(i) else { return };
        let until = Instant::now() + Duration::from_secs(secs);
        t.until = Some(until);
        t._tick = Some(cx.spawn(async move |this, cx| {
            while Instant::now() < until {
                let left = until - Instant::now();
                // Wake as the shown number changes
                let step = Duration::from_millis((left.as_millis() % 1000) as u64).max(Duration::from_millis(20));
                cx.background_executor().timer(step).await;
                // The thread is a cached view: it's told itself, or the card keeps the frame
                // it was first drawn with (VERIFY-CLEAN3 M-1)
                let told = this.update(cx, |this, cx| {
                    if let Some(t) = &this.ai.thread {
                        t.update(cx, |_, cx| cx.notify());
                    }
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
        }));
    }

    pub(crate) fn ask_failed(&mut self, e: AskError, cx: &mut Context<Self>) {
        if let Some(t) = self.doc.ask.turns.last_mut() {
            t.state = State::Failed(e);
            t.dirty = true;
        }
        self.doc.ask.running = None;
        cx.notify();
    }

    /// Stop the answer coming in (what came stays)
    pub fn ask_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.doc.ask.running.take() {
            c.store(true, Ordering::Relaxed);
        }
        if let Some(t) = self.doc.ask.turns.last_mut().filter(|t| matches!(t.state, State::Waiting(_) | State::Streaming)) {
            t.state = State::Stopped;
            t.dirty = true;
            // Kept now: a new thread or another document drops the stopped answer's last word
            let i = self.doc.ask.turns.len() - 1;
            self.keep_turn(i);
        }
        cx.notify();
    }

    /// The thread stops and goes (it's kept, to be found among the chats)
    pub(crate) fn ask_clear(&mut self, cx: &mut Context<Self>) {
        self.ask_stop(cx);
        let p = &mut self.doc.ask;
        p.gen += 1;
        p.turns.clear();
        p.chat = None;
        p.next_n = 0;
        p.loading = None;
        p.follow = true;
    }

    /// Another document (or none): its thread isn't about this one. The panel stays as it was,
    /// open or shut, empty.
    pub fn ask_leave_document(&mut self, cx: &mut Context<Self>) {
        self.ask_clear(cx);
        self.doc.ask.pending = None;
        self.doc.ask.history = None;
        self.doc.ask.flash = None;
        self.doc.ask.settled = None;
    }

    /// A new thread: the old one stops and goes
    pub fn ask_new_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_clear(cx);
        self.doc.ask.history = None;
        if let Some(p) = self.passage() {
            self.doc.ask.pending = Some(p);
        }
        if let Some((i, _)) = &self.doc.ask.input {
            i.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    /// Ask the last question again (after an error)
    pub fn ask_retry(&mut self, cx: &mut Context<Self>) {
        if self.doc.ask.running() {
            return;
        }
        self.ask_retry_any(cx);
    }

    /// A way to ask is back (signed in again, or the key chosen): the question that failed for
    /// want of one goes again, as its card promised
    pub fn ask_resume(&mut self, cx: &mut Context<Self>) {
        let waiting = self.doc.ask.turns.last().is_some_and(|t| {
            matches!(t.state, State::Failed(AskError::SignedOut | AskError::Refused { .. } | AskError::PlanOff | AskError::NoKey))
        });
        if waiting && self.ai_ready() {
            self.ask_retry(cx);
        }
    }

    fn ask_retry_any(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.doc.ask.turns.pop() else { return };
        self.doc.ask.pending = t.turn.context;
        self.ask(t.turn.question, cx);
        // In its place in the chat, if what it got before was kept
        if let Some(last) = self.doc.ask.turns.last_mut() {
            last.n = t.n;
        }
    }

    /// Unlock the keyring (the desktop asks for its password), then ask again
    pub fn ask_unlock(&mut self, cx: &mut Context<Self>) {
        let store = self.ai.store.clone();
        let item = if self.ai_provider() == Some(crate::signin::Provider::Plan) { secrets::CHATGPT } else { secrets::OPENAI_KEY };
        let dir = crate::DIRS.data_dir();
        let tab = self.doc.id;
        if let Some(t) = self.doc.ask.turns.last_mut() {
            t.state = State::Waiting("Waiting for the keyring…");
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (store, r) = cx
                .background_executor()
                .spawn(async move {
                    let store = store.unwrap_or_else(|| Arc::new(secrets::open(&dir)));
                    let r = store.unlock(item);
                    (store, r)
                })
                .await;
            this.update(cx, |this, cx| {
                this.ai.store = Some(store);
                match r {
                    Ok(()) => {
                        this.ai.locked = false;
                        this.ai.chatgpt.account = None;
                        this.in_doc(tab, |this| this.ask_retry_any(cx));
                    }
                    Err(e) => {
                        log::info!("ask: the keyring stayed locked ({e})");
                        this.in_doc(tab, |this| this.ask_failed(AskError::Locked, cx));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn ask_copy(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(t) = self.doc.ask.turns.get(i) else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(t.turn.answer.clone()));
        if crate::dev::requested() {
            self.doc.text.copied = Some(t.turn.answer.clone());
        }
        self.notice("Copied", cx);
    }

    /// A citation link: go to its page and make the cited words (or the page) glow
    pub fn ask_follow(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some(c) = cite::parse(url) else {
            // Any other link in an answer opens as a link on a page would
            if let Ok(u) = folio_core::links::check(url) {
                cx.open_url(&u);
            }
            return;
        };
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let page = (c.page - 1).min(v.pages.saturating_sub(1));
        v.go_to_page_remembering(page);
        v.want_text(page);
        self.doc.ask.flash = Some(Flash { page, quote: c.quote, rects: Vec::new(), resolved: false, start: Instant::now() });
        cx.notify();
    }

    /// Once a frame: answer views catch up, a citation's words are found once its page's text
    /// is here
    pub fn ask_frame(&mut self, cx: &mut Context<Self>) {
        let pages = self.doc.viewer.as_ref().map_or(usize::MAX, |v| v.pages);
        // New words reach the answer's view a few times a second, not per token, and wait while
        // the pages are flung: each time, the whole answer is parsed and laid out again, and
        // its words fade in, which would cost the flinging pages frames (VERIFY-M4 bench)
        let now = Instant::now();
        let moving = self.doc.viewer.as_ref().is_some_and(|v| v.fast(now));
        let due = self.ai.applied.is_none_or(|t| now - t >= APPLY_EVERY);
        let dirty = self.doc.ask.turns.iter().any(|t| t.dirty);
        if dirty && (moving || !due) {
            if !self.ai.apply_timer {
                self.ai.apply_timer = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(APPLY_EVERY).await;
                    this.update(cx, |this, cx| {
                        this.ai.apply_timer = false;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        } else if dirty {
            self.ai.applied = Some(now);
        }
        for t in self.doc.ask.turns.iter_mut().filter(|t| t.dirty && !moving && due) {
            t.dirty = false;
            let md = display(&t.turn.answer, pages, t.state == State::Streaming);
            t.view.update(cx, |v, cx| v.set_text(&md, cx));
        }
        // Following, the thread is kept at its end each time it's drawn (`ask_thread`)
        let sig = self.thread_sig();
        if sig != self.ai.thread_sig {
            self.ai.thread_sig = sig;
            if let Some(t) = &self.ai.thread {
                t.update(cx, |_, cx| cx.notify());
            }
        }
        let Some(f) = self.doc.ask.flash.as_mut().filter(|f| !f.resolved) else { return };
        let Some(t) = self.doc.viewer.as_ref().and_then(|v| v.text(f.page)) else { return };
        f.resolved = true;
        let Some(q) = f.quote.as_deref() else { return };
        // The words, or failing that their first few
        let words: Vec<&str> = q.split_whitespace().collect();
        for take in [words.len(), 6, 4] {
            let probe = words[..take.min(words.len())].join(" ");
            let Some(query) = folio_core::search::Query::new(&probe, false, false) else { continue };
            if let Some(&(s, e)) = folio_core::search::find(&t.text, &query).first() {
                let (a, b) = t.chars_of(s as usize, e as usize);
                f.rects = t.rects(a, b).into_iter().map(|r| [r[0] / t.w, r[1] / t.h, r[2] / t.w, r[3] / t.h]).collect();
                break;
            }
        }
        // The glow starts when there is something to show
        f.start = Instant::now();
    }

    /// The flash's highlights on `page`: (rect as page fractions, strength 0–1)
    pub fn flash_on(&self, page: usize) -> Vec<([f32; 4], f32)> {
        let Some(f) = self.doc.ask.flash.as_ref().filter(|f| f.page == page && f.resolved) else { return Vec::new() };
        let t = f.start.elapsed().as_secs_f32() / FLASH.as_secs_f32();
        if t >= 1. {
            return Vec::new();
        }
        // Up quickly, then a slow fade
        let k = if t < 0.12 { t / 0.12 } else { (1. - (t - 0.12) / 0.88).powi(2) };
        if f.rects.is_empty() {
            vec![([0., 0., 1., 1.], k * 0.5)]
        } else {
            f.rects.iter().map(|r| (*r, k)).collect()
        }
    }

    /// Where the Ask pill goes (canvas left and top) and in which form; None when it doesn't show
    pub fn pill_place(&self) -> Option<(f64, f64, PillKind)> {
        if self.doc.text.drag.is_some() || self.doc.text.menu.is_some() || self.doc.ask.pending.is_some() && self.doc.ask.open {
            return None;
        }
        let sel = self.doc.text.sel.filter(|s| !s.is_empty())?;
        let v = self.doc.viewer.as_ref()?;
        let (_, b) = sel.range();
        let page = b.page as usize;
        if !v.visible_pages().contains(&page) {
            return None;
        }
        let t = v.text(page)?;
        let (s, e) = sel.on_page(page, t.chars.len())?;
        let rects = t.rects(s, e);
        let pr = v.page_on_canvas(page);
        let canvas = |r: [f32; 4]| -> [f64; 4] {
            let c = v.frac_on_canvas(page, [r[0] / t.w, r[1] / t.h, r[2] / t.w, r[3] / t.h]);
            [c.x, c.y, c.x + c.w, c.y + c.h]
        };
        let (first, last) = (canvas(*rects.first()?), canvas(*rects.last()?));
        let wide = f64::from(f32::from(zpx(64.)));
        let h = f64::from(f32::from(zpx(26.)));
        let (short_w, short_h) = (f64::from(f32::from(zpx(50.))), f64::from(f32::from(zpx(22.))));
        // Somewhere it covers no text (VERIFY-M4: it sat on the next line's words): the pill past
        // the end of the selection's last line, just below the selection, or above it; then a
        // shorter pill beside the line, in the page's margin or the column gap, or in the gap
        // between the lines; else, as a round button (its tooltip says "Ask"), in the margin
        // (VERIFY-M4b: the round button came too often, so "Ask" was rarely seen)
        let lines: Vec<[f64; 4]> = t.lines.iter().map(|l| canvas(l.r)).collect();
        // A line's box runs from its ascenders to its descenders; in the gap between lines the
        // short pill may overlap an eighth of it at the top and bottom, where only the tallest
        // letters and the descenders reach
        let free = |l: f64, tp: f64, w: f64, hh: f64, slack: f64| {
            l >= 4.
                && l + w <= v.view_w - 18.
                && tp >= 4.
                && tp + hh <= v.view_h - 4.
                && !lines.iter().any(|c| {
                    let inset = (c[3] - c[1]) * slack;
                    c[0] < l + w + 3. && c[2] > l - 3. && c[1] + inset < tp + hh + 1. && c[3] - inset > tp - 1.
                })
        };
        let line = t.lines.iter().find(|l| (l.start as usize) < e && e <= l.end as usize).map_or(last, |l| canvas(l.r));
        let mid = |hh: f64| (line[1] + line[3]) / 2. - hh / 2.;
        // The gap under the selection's last line, between it and the next line down
        let below = lines.iter().filter(|c| c[1] >= line[3] - 1. && c[0] < line[2] && c[2] > line[0]).map(|c| c[1]).fold(f64::INFINITY, f64::min);
        let gap = if below.is_finite() { (line[3] + below) / 2. - short_h / 2. } else { line[3] + 3. };
        let (left, top, kind) = [
            (line[2] + 8., mid(h), PillKind::Wide, 0.),
            (last[2] - wide, last[3] + 4., PillKind::Wide, 0.),
            (first[0], first[1] - h - 4., PillKind::Wide, 0.),
            (line[2] + 6., mid(short_h), PillKind::Short, 0.),
            (line[0] - short_w - 6., mid(short_h), PillKind::Short, 0.),
            (pr.x + pr.w + 6., mid(short_h), PillKind::Short, 0.),
            (pr.x - short_w - 6., mid(short_h), PillKind::Short, 0.),
            ((last[2] - short_w).max(line[0]), gap, PillKind::Short, 0.12),
            ((last[2] - short_w * 0.5).max(line[0]), gap, PillKind::Short, 0.12),
            (line[0] - h - 8., mid(h), PillKind::Round, 0.),
            (line[2] + 6., mid(h), PillKind::Round, 0.),
            (pr.x + pr.w + 6., mid(h), PillKind::Round, 0.),
            (pr.x - h - 6., mid(h), PillKind::Round, 0.),
        ]
        .into_iter()
        .find(|&(l, tp, k, slack)| {
            let (w, hh) = match k {
                PillKind::Wide => (wide, h),
                PillKind::Short => (short_w, short_h),
                PillKind::Round => (h, h),
            };
            free(l, tp, w, hh, slack)
        })
        // Nowhere free (zoomed in, text edge to edge): the short pill in the gap under the
        // selection's end, where it covers least
        .map_or_else(
            || ((last[2] - short_w).clamp(4., (v.view_w - short_w - 18.).max(4.)), gap.clamp(4., (v.view_h - short_h - 4.).max(4.)), PillKind::Short),
            |(l, tp, k, _)| (l, tp, k),
        );
        Some((left, top, kind))
    }

    /// The small "Ask" pill at the selection's end, once it has settled
    pub fn ask_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let since = self.doc.ask.settled?;
        let age = since.elapsed();
        if age < PILL_DELAY {
            return None;
        }
        let (left, top, kind) = self.pill_place()?;
        let (round, short) = (kind == PillKind::Round, kind == PillKind::Short);
        let fade = ((age - PILL_DELAY).as_secs_f32() / PILL_FADE.as_secs_f32()).min(1.);
        let key = if cfg!(target_os = "macos") { "Ask  \u{2318}\u{21a9}" } else { "Ask  Ctrl+Enter" };
        Some(
            div()
                .id("ask-pill")
                .occlude()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32 + (1. - fade) * 4.))
                .opacity(fade)
                .h(zpx(if short { 22. } else { 26. }))
                .when(round, |d| d.w(zpx(26.)).justify_center())
                .when(short, |d| d.w(zpx(50.)).justify_center())
                .when(!round && !short, |d| d.px(zpx(10.)))
                .flex()
                .items_center()
                .gap(zpx(if short { 4. } else { 5. }))
                .rounded_full()
                .bg(theme::toolbar_bg())
                .border_1()
                .border_color(theme::hairline())
                .shadow(theme::popover_shadows().to_vec())
                .text_size(zpx(if short { 11.5 } else { 12. }))
                .text_color(theme::ink())
                .cursor_pointer()
                .hover(|d| d.bg(theme::hover_bg()))
                .tooltip(kiln_ui::tooltip(key))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| this.ask_about_selection(window, cx)))
                .child(svg().flex_none().path("icons/folio/sparkles.svg").size(zpx(if short { 12. } else { 13. })).text_color(theme::accent()))
                .when(!round, |d| d.child("Ask"))
                .into_any_element(),
        )
    }

    /// After a selection is made: the pill comes once it has been still a moment
    pub fn selection_settled(&mut self, cx: &mut Context<Self>) {
        if self.ai_provider().is_none() || self.doc.text.sel.is_none_or(|s| s.is_empty()) {
            self.doc.ask.settled = None;
            return;
        }
        self.doc.ask.settled = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PILL_DELAY).await;
            for _ in 0..12 {
                this.update(cx, |_, cx| cx.notify()).ok();
                cx.background_executor().timer(Duration::from_millis(16)).await;
            }
        })
        .detach();
    }

    /// The panel itself, `width` wide (it slides: the content keeps its width and is clipped)
    pub fn ask_panel(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let input = self.ask_input(window, cx);
        // What the field is for right now (VERIFY-CLEAN M-3: it said "the selection" with none)
        let hint = placeholder(self.doc.ask.pending.is_some(), !self.doc.ask.turns.is_empty());
        if self.doc.ask.hint != hint {
            self.doc.ask.hint = hint;
            input.update(cx, |s, cx| s.set_placeholder(hint, window, cx));
        }
        let full = zpx(self.doc.ask.fit_w);
        // The answers' column, for displays fitting themselves to it
        crate::texmath::set_column(full - zpx(32.));
        let running = self.doc.ask.running();
        let icon_button = |id: &'static str, icon: &'static str, tip: &'static str| {
            div()
                .id(id)
                .size(zpx(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(zpx(7.))
                .cursor_pointer()
                .hover(|d| d.bg(theme::hover_bg()))
                .tooltip(kiln_ui::tooltip(tip))
                .child(svg().flex_none().path(icon).size(zpx(15.)).text_color(theme::ink_muted()))
        };
        let plan = self.ai_provider() == Some(crate::signin::Provider::Plan);
        let model_name = if plan {
            let c = &self.ai.chatgpt;
            c.models.iter().find(|m| m.0 == c.model).map_or(if c.model.is_empty() { "ChatGPT".to_string() } else { c.model.clone() }, |m| m.1.clone())
        } else {
            openai::MODELS.iter().find(|m| m.0 == self.ai.model).map_or(self.ai.model.clone(), |m| m.1.to_string())
        };

        let listing = self.doc.ask.history.is_some();
        let header = div()
            .h(zpx(44.))
            .flex_none()
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .border_b_1()
            .border_color(theme::hairline())
            .when(listing, |d| {
                // The chats: back to the thread at the left, where the sparkle stands
                d.ml(zpx(-6.))
                    .child(icon_button("ask-back", "icons/folio/chevron-left.svg", "Back to the Chat  Esc").on_click(cx.listener(|this, _, window, cx| this.close_history(window, cx))))
                    .child(div().text_size(zpx(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("Chats"))
            })
            .when(!listing, |d| {
                d.child(svg().flex_none().path("icons/folio/sparkles.svg").size(zpx(15.)).text_color(theme::accent()))
                    .child(div().text_size(zpx(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("Ask"))
            })
            .child(div().flex_1())
            .when(!listing, |d| {
                d.child(icon_button("ask-history", "icons/folio/history.svg", "Chats").on_click(cx.listener(|this, _, window, cx| this.open_history(window, cx))))
            })
            .when(!listing && !self.doc.ask.turns.is_empty(), |d| {
                d.child(icon_button("ask-new", "icons/folio/square-pen.svg", "New Chat").on_click(cx.listener(|this, _, window, cx| this.ask_new_thread(window, cx))))
            })
            .child(icon_button("ask-close", "icons/folio/x.svg", "Close").on_click(cx.listener(|this, _, window, cx| this.close_ask(window, cx))));

        // The thread: its own cached view (see `AskThread`)
        let thread = self.ai.thread.get_or_insert_with(|| {
            let app = cx.entity().downgrade();
            cx.new(|_| AskThread { app, watched: HashMap::new() })
        });
        let thread = thread.clone().cached(StyleRefinement::default().flex_1().min_h_0().w_full());

        // The field, with the passage it's about
        let composer = if self.ai_provider().is_some() {
            // A follow-up's passage, as a chip by the field (the first question's shows as its
            // quote, at the top of the empty thread)
            let pending = self.doc.ask.pending.as_ref().filter(|_| !self.doc.ask.turns.is_empty()).map(|c| {
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .px(zpx(8.))
                    .py(zpx(5.))
                    .rounded(zpx(7.))
                    .bg(theme::selected_bg())
                    .text_size(zpx(11.5))
                    .text_color(theme::ink_muted())
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(pages_label(c.pages)))
                    .child(div().flex_1().min_w_0().truncate().child(format!("\u{201c}{}\u{201d}", c.selection.replace('\n', " "))))
                    .child(
                        div()
                            .id("ask-unpin")
                            .flex_none()
                            .cursor_pointer()
                            .tooltip(kiln_ui::tooltip("Ask Without This Passage"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.doc.ask.pending = None;
                                cx.notify();
                            }))
                            .child(svg().flex_none().path("icons/folio/x.svg").size(zpx(11.)).text_color(theme::ink_subtle())),
                    )
            });
            // Send, or Stop while an answer comes: a filled round button
            let has_text = self.doc.ask.input.as_ref().is_some_and(|(i, _)| !i.read(cx).value().trim().is_empty());
            let send = div()
                .id(if running { "ask-stop" } else { "ask-send" })
                .flex_none()
                .size(zpx(28.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(if running { theme::ink() } else if has_text { theme::accent() } else { theme::alpha(theme::ink(), 0.16) })
                .tooltip(kiln_ui::tooltip(if running { "Stop  Esc" } else { "Ask  \u{21a9}" }))
                .child(
                    svg()
                        .flex_none()
                        .path(if running { "icons/folio/stop.svg" } else { "icons/folio/send.svg" })
                        .size(zpx(if running { 14. } else { 16. }))
                        .text_color(theme::field_bg()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if running {
                        this.ask_stop(cx)
                    } else {
                        this.ask_send(window, cx)
                    }
                }));
            // The model, a switcher: a tab stop; a click, Return, Space or an arrow opens its menu
            let (btn_focus, _) = self.model_focus(cx);
            let anchor = self.ai.model_anchor.clone();
            let model = div()
                .id("ask-model")
                .track_focus(&btn_focus)
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .gap(zpx(3.))
                .h(zpx(24.))
                .px(zpx(7.))
                .ml(zpx(-7.))
                .rounded(zpx(6.))
                .cursor_pointer()
                .text_size(zpx(12.))
                .text_color(theme::ink_muted())
                .hover(|d| d.bg(theme::hover_bg()))
                .when(self.ai.model_menu.is_some(), |d| d.bg(theme::hover_bg()))
                .focus_visible(|st| st.shadow(theme::focus_ring().to_vec()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_model_menu(window, cx)))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if matches!(ev.keystroke.key.as_str(), "up" | "down") && this.ai.model_menu.is_none() {
                        this.toggle_model_menu(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(model_name)
                .child(svg().flex_none().path("icons/folio/chevron-down.svg").size(zpx(12.)).text_color(theme::ink_subtle()))
                .child(canvas(move |b, _, _| anchor.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
            div()
                .flex_none()
                .px(zpx(10.))
                .pb(zpx(10.))
                .pt(zpx(4.))
                .flex()
                .flex_col()
                .gap(zpx(6.))
                .children(pending)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(zpx(4.))
                        .pl(zpx(10.))
                        .pr(zpx(6.))
                        .pt(zpx(8.))
                        .pb(zpx(6.))
                        .rounded(zpx(12.))
                        .border_1()
                        .border_color(theme::hairline())
                        .bg(theme::field_bg())
                        .child(div().min_w_0().text_size(zpx(13.)).child(Textarea::new(&input)))
                        .child(div().flex().items_center().child(model).child(div().flex_1()).child(send)),
                )
                .into_any_element()
        } else {
            self.connect_card(cx)
        };

        // The left edge: dragged to resize, like the side panel's right edge
        let edge_on = self.doc.ask.drag.is_some();
        let edge = div()
            .id("ask-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(6.))
            .cursor(CursorStyle::ResizeLeftRight)
            .child(div().absolute().top_0().bottom_0().left_0().w(px(2.)).when(edge_on, |d| d.bg(theme::accent())))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    // From the width it has now, which a narrow window may have made less than chosen
                    this.doc.ask.w = this.doc.ask.fit_w;
                    this.doc.ask.drag = Some((f32::from(ev.position.x), this.doc.ask.w));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        div()
            .id("ask-panel")
            .occlude()
            // The edge let go over the panel: the window's own handler doesn't hear it through
            // the occluding panel (VERIFY-CLEAN L-5)
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_ask_drag(cx)))
            // Nor the pointer moving over it, which is where it goes when the edge is dragged
            // right: the panel only grew, and never shrank again
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.doc.ask.drag.is_none() {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.end_ask_drag(cx);
                } else {
                    this.drag_ask_edge(f32::from(ev.position.x), cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.ai.model_menu.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .overflow_hidden()
            .border_l_1()
            .border_color(theme::hairline())
            .bg(theme::sidebar_bg())
            .child(if listing {
                let list = self.history_view(cx);
                div().w(full).h_full().flex().flex_col().child(header).child(list)
            } else if self.ai_provider().is_none() && self.doc.ask.turns.is_empty() {
                // Nothing to ask with yet, and nothing asked: the passage at the top, where the
                // question about it will be, and the way to connect in the middle of the panel,
                // not a tall empty column with everything at its foot (VERIFY-CLEAN3 design pass)
                div()
                    .w(full)
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .children(self.doc.ask.pending.as_ref().map(|c| div().flex_none().px(zpx(16.)).pt(zpx(14.)).child(self.pending_quote(c, cx))))
                    .child(div().flex_1().min_h_0().flex().flex_col().justify_center().child(composer))
            } else {
                div().w(full).h_full().flex().flex_col().child(header).child(thread).child(composer)
            })
            .child(edge)
            .into_any_element()
    }

    /// The passage the first question will be about, as its quote will show, with the button
    /// that asks without it
    fn pending_quote(&self, c: &Passage, cx: &mut Context<Self>) -> Div {
        // The × sits beside the page label, on its line, so the quote is laid out exactly as the
        // asked question's will be, and away from the header's × above it, which closes the panel
        // (VERIFY-CLEAN5 N-3: the two were stacked in one column)
        let unpin = div()
            .id("ask-unpin")
            .size(zpx(16.))
            .my(zpx(-2.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(zpx(4.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::hover_bg()))
            .tooltip(kiln_ui::tooltip("Ask Without This Passage"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.doc.ask.pending = None;
                cx.notify();
            }))
            .child(svg().flex_none().path("icons/folio/x.svg").size(zpx(9.)).text_color(theme::ink_subtle()));
        quote_with(c, Some(unpin.into_any_element()))
    }

    /// The model switcher's focus handles (its button's, its menu's), made once
    fn model_focus(&mut self, cx: &mut Context<Self>) -> (FocusHandle, FocusHandle) {
        self.ai.model_focus.get_or_insert_with(|| (cx.focus_handle().tab_index(0).tab_stop(true), cx.focus_handle())).clone()
    }

    /// The models this way of asking offers (the ChatGPT account's own list, or the API's),
    /// and which is chosen
    fn model_choices(&self) -> (Vec<(String, String)>, usize) {
        let plan = self.ai_provider() == Some(crate::signin::Provider::Plan);
        let models: Vec<(String, String)> = if plan {
            let c = &self.ai.chatgpt;
            if c.models.is_empty() {
                vec![(c.model.clone(), if c.model.is_empty() { "ChatGPT".into() } else { c.model.clone() })]
            } else {
                c.models.clone()
            }
        } else {
            openai::MODELS.iter().map(|(id, name, _)| (id.to_string(), name.to_string())).collect()
        };
        let current = if plan { self.ai.chatgpt.model.clone() } else { self.ai.model.clone() };
        let at = models.iter().position(|m| m.0 == current).unwrap_or(0);
        (models, at)
    }

    /// Open the model menu (the chosen model lit, the keyboard in it), or shut it
    pub fn toggle_model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (btn, menu) = self.model_focus(cx);
        if self.ai.model_menu.take().is_some() {
            btn.focus(window, cx);
        } else {
            self.ai.model_menu = Some(self.model_choices().1);
            menu.focus(window, cx);
        }
        cx.notify();
    }

    /// Choose the `i`th model in the menu, and shut it
    fn pick_model(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.model_menu = None;
        let (models, _) = self.model_choices();
        if let Some((id, _)) = models.get(i) {
            if self.ai_provider() == Some(crate::signin::Provider::Plan) {
                self.set_plan_model(id, cx);
            } else {
                self.set_model(id, cx);
            }
        }
        // Back to the question
        if let Some((i, _)) = &self.doc.ask.input {
            i.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    /// The model menu shut by Esc or a click elsewhere: the keyboard goes back to its button
    pub fn model_menu_dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((btn, menu)) = &self.ai.model_focus {
            if menu.is_focused(window) {
                btn.focus(window, cx);
            }
        }
    }

    /// The model switcher's menu: opens just above its button, left edges flush, the chosen
    /// model checked; arrows move, Return or Space chooses, Esc shuts it
    pub fn model_menu_el(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lit = self.ai.model_menu?;
        self.ai_provider()?;
        let b = self.ai.model_anchor.get()?;
        let (models, current) = self.model_choices();
        let n = models.len();
        let (_, menu_focus) = self.model_focus(cx);
        let mut list = div()
            .track_focus(&menu_focus)
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let Some(lit) = this.ai.model_menu else { return };
                match ev.keystroke.key.as_str() {
                    "up" => this.ai.model_menu = Some((lit + n - 1) % n.max(1)),
                    "down" => this.ai.model_menu = Some((lit + 1) % n.max(1)),
                    "home" => this.ai.model_menu = Some(0),
                    "end" => this.ai.model_menu = Some(n.saturating_sub(1)),
                    "enter" | "space" => this.pick_model(lit, window, cx),
                    "escape" | "tab" => {
                        this.ai.model_menu = None;
                        this.model_menu_dismissed(window, cx);
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }));
        // As a Mac menu: the lit row (the keyboard's, or the one under the pointer) is filled with
        // the accent, white text on it, inset with rounded ends (VERIFY-CLEAN2 L-4: a faint
        // band edge to edge was lost in light)
        list = list.px(px(5.));
        let white = hsla(0., 0., 1., 1.);
        for (i, (_, name)) in models.into_iter().enumerate() {
            let on = i == lit;
            list = list.child(
                kiln_ui::PopoverItem::new(SharedString::from(format!("model-pick-{i}")), false)
                    .gap(px(8.))
                    .rounded(px(5.))
                    .hover(|s| s.bg(transparent_black()))
                    .when(on, |d| d.bg(theme::accent_fill()).text_color(white))
                    .child(div().w(px(14.)).flex_none().when(i == current, |d| {
                        d.child(svg().path("icons/folio/check.svg").size(px(14.)).text_color(if on { white } else { theme::accent() }))
                    }))
                    .child(name)
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.ai.model_menu.is_some_and(|l| l != i) {
                            this.ai.model_menu = Some(i);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_model(i, window, cx))),
            );
        }
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::BottomLeft)
                    .position(point(b.left(), b.top() - px(4.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(kiln_ui::PopoverPanel::new(210.).child(list)),
            )
            .with_priority(kiln_ui::popover::CONTEXT_MENU_PRIORITY)
            .into_any_element(),
        )
    }

    /// The left edge dragged to window x `x`
    pub fn drag_ask_edge(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some((x0, w0)) = self.doc.ask.drag else { return };
        let point = f32::from(zpx(1.)).max(0.1);
        let max = self.doc.ask.max_w.clamp(PANEL_MIN.min(self.doc.ask.fit_w), PANEL_MAX);
        let w = (w0 + (x0 - x) / point).clamp(PANEL_MIN.min(max), max).round();
        if w != self.doc.ask.w {
            self.doc.ask.w = w;
            cx.notify();
        }
    }

    /// The left edge let go: the width is remembered
    pub fn end_ask_drag(&mut self, cx: &mut Context<Self>) {
        if let Some((_, w0)) = self.doc.ask.drag.take() {
            if (w0 - self.doc.ask.w).abs() >= 1. {
                self.remember_setting("ask_w", self.doc.ask.w.to_string());
                if let Some(v) = self.doc.viewer.as_mut() {
                    v.zoom_ended();
                }
            }
            cx.notify();
        }
    }

    fn connect_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.ai.chatgpt;
        // Signed out of the plan without choosing to, with a key that could pay instead
        let lapsed = self.ai_plan_lapsed() && self.ai.connected;
        // A question just failed for it: its card above already says the sign-in ended
        let said = self.doc.ask.turns.last().is_some_and(|t| matches!(t.state, State::Failed(AskError::SignedOut | AskError::Refused { .. })));
        let status = if c.signing_in.is_some() {
            Some(("Waiting for your browser\u{2026}".to_string(), false))
        } else {
            c.msg.clone().filter(|(_, bad)| *bad)
        };
        div()
            .flex_none()
            .px(zpx(16.))
            .pt(zpx(8.))
            .pb(zpx(16.))
            .flex()
            .flex_col()
            .items_center()
            .gap(zpx(12.))
            .when(lapsed && !said, |d| d.child(div().text_size(zpx(13.)).text_color(theme::ink_muted()).child("Signed out of ChatGPT")))
            .child(self.chatgpt_button("ask-chatgpt", crate::signin::How::Continue, cx))
            .children(status.map(|(m, bad)| {
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .child(div().flex_1().text_size(zpx(12.)).text_color(if bad { crate::signin::problem() } else { theme::ink_muted() }).child(m))
                    .when(c.signing_in.is_some(), |d| {
                        d.child(kiln_ui::Button::new("ask-signin-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| this.ai_sign_in_cancel(cx))))
                    })
            }))
            .child(
                div()
                    .id("ask-use-key")
                    .tab_index(0)
                    .text_size(zpx(12.))
                    .text_color(theme::ink_muted())
                    .cursor_pointer()
                    .hover(|d| d.text_color(theme::ink()))
                    .focus_visible(|s| s.underline())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if lapsed {
                            this.ai_set_provider(crate::signin::Provider::Key, cx);
                            // The question that met the ended sign-in goes again, with the key
                            this.ask_resume(cx);
                        } else {
                            this.open_settings_key(window, cx);
                        }
                    }))
                    .child(if lapsed { "Ask with Your API Key" } else { "Use an API Key…" }),
            )
            .into_any_element()
    }

    fn error_card(&self, e: &AskError, until: Option<Instant>, last: bool, cx: &mut Context<Self>) -> AnyElement {
        let settings = e.wants_settings();
        // A wait asked for: Try Again counts it down in its own label, and is pressable once
        // it's over. Nothing else on the card changes, so nothing moves under the pointer
        // (VERIFY-CLEAN3 M-1: a line above it went, and the button jumped up)
        let left = until.map(|u| u.saturating_duration_since(Instant::now())).filter(|l| !l.is_zero());
        let waiting = left.is_some();
        let detail = if until.is_some() { String::new() } else { e.detail() };
        let retry_label: SharedString = left.map_or("Try Again".into(), |l| retry_in(l).into());
        // With a wait, the button is as wide as its countdown, in figures of one width, so
        // neither it nor its right edge moves as the seconds go or when the wait is over
        // (VERIFY-CLEAN4 N-1)
        let retry_sizer: Option<SharedString> = until.map(|_| left.map_or("Try Again in 0:00".into(), |l| retry_in(l).replace(|c: char| c.is_ascii_digit(), "0")).into());
        let locked = *e == AskError::Locked;
        let usage = e.wants_usage();
        let signed_out = matches!(e, AskError::SignedOut | AskError::Refused { .. });
        let key_too = self.ai.connected;
        // Signed out with nothing else to ask with: the card under the thread holds the sign-in
        // and the key, so this card only says what happened (VERIFY-CLEAN M-1: both had them)
        let actions = last && !(signed_out && self.ai_provider().is_none());
        div()
            .p(zpx(10.))
            .rounded(zpx(8.))
            .bg(theme::alpha(theme::hsl(28., 90., 55.), 0.12))
            .flex()
            .flex_col()
            .gap(zpx(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .text_size(zpx(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::ink())
                    .child(svg().flex_none().path("icons/circle-alert.svg").size(zpx(13.)).text_color(theme::hsl(28., 85., 50.)))
                    .child(e.title()),
            )
            .children(Some(detail).filter(|d| !d.is_empty()).map(|d| div().text_size(zpx(12.)).text_color(theme::ink_muted()).child(d)))
            .when(actions, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(zpx(6.))
                        .pt(zpx(4.))
                        // A usage limit: Manage usage first, an API key second (/siwc/ui-ux-guidelines)
                        .when(usage, |d| {
                            d.child(
                                kiln_ui::Button::new("ask-usage-limit", "Manage Usage")
                                    .variant(kiln_ui::ButtonVariant::Primary)
                                    .on_click(cx.listener(|this, _, _, cx| this.open_usage(cx))),
                            )
                            .child(if key_too {
                                kiln_ui::Button::new("ask-use-key-now", "Ask with Your API Key").on_click(cx.listener(|this, _, _, cx| {
                                    this.ai_set_provider(crate::signin::Provider::Key, cx);
                                    this.ask_retry(cx);
                                }))
                            } else {
                                kiln_ui::Button::new("ask-add-key", "Use an API Key…").on_click(cx.listener(|this, _, window, cx| this.open_settings_key(window, cx)))
                            })
                        })
                        .when(signed_out, |d| {
                            d.child(
                                kiln_ui::Button::new("ask-signin-again", "Continue with ChatGPT")
                                    .variant(kiln_ui::ButtonVariant::Primary)
                                    .disabled(self.ai.chatgpt.signing_in.is_some())
                                    .on_click(cx.listener(|this, _, _, cx| this.ai_sign_in(crate::signin::How::Continue, cx))),
                            )
                            .when(key_too, |d| {
                                d.child(kiln_ui::Button::new("ask-signed-out-key", "Ask with Your API Key").on_click(cx.listener(|this, _, _, cx| {
                                    this.ai_set_provider(crate::signin::Provider::Key, cx);
                                    this.ask_retry(cx);
                                })))
                            })
                        })
                        .when(settings, |d| {
                            d.child(kiln_ui::Button::new("ask-err-settings", "Open Settings…").on_click(cx.listener(|this, _, window, cx| this.open_settings(true, window, cx))))
                        })
                        .when(locked, |d| d.child(kiln_ui::Button::new("ask-unlock", "Unlock…").on_click(cx.listener(|this, _, _, cx| this.ask_unlock(cx)))))
                        .when(!settings && !usage && !signed_out, |d| {
                            let seen = self.ai.retry_painted.clone();
                            let label = retry_label.clone();
                            d.child(
                                div()
                                    .relative()
                                    .child(
                                        match retry_sizer.clone() {
                                            None => kiln_ui::Button::new("ask-retry", retry_label.clone()),
                                            Some(sizer) => kiln_ui::Button::bare("ask-retry").font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)]))).child(
                                                div()
                                                    .relative()
                                                    .child(div().invisible().child(sizer))
                                                    .child(div().absolute().inset_0().flex().justify_center().child(retry_label.clone())),
                                            ),
                                        }
                                        .disabled(waiting)
                                        .on_click(cx.listener(|this, _, _, cx| this.ask_retry(cx))),
                                    )
                                    .child(canvas(move |b, _, _| *seen.borrow_mut() = Some((b, label)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    /// Copy over the answers: the selection as it reads, from its Markdown (`md::plain`): a
    /// list keeps its numbers and bullets, a table its cells a tab apart, and nothing of the
    /// markup or of Folio's table markers comes along (VERIFY-CLEAN4 M-2, N-5). Taken before the
    /// view's own Copy, which would put the source on the clipboard as it is.
    ///
    /// Each answer is read on its own, and the answers and the questions selected with them are a
    /// blank line apart (VERIFY-CLEAN5 L-2): read as one, the kit's single line break between
    /// them would join one answer's last line, item or quote to the next one's first.
    fn copy_answer_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The window's own reading, which also brings each answer's selection up to date
        let joined = gpui_kit::base::TextSelection::selected_text(window, cx);
        // Displays a drag swept over: the view copies one only between text it selected
        // (VERIFY-CLEAN5 L-4)
        let displays = crate::texmath::swept_displays();
        if joined.trim().is_empty() && displays.is_empty() {
            return;
        }
        let mut parts: Vec<String> = Vec::new();
        for t in &self.doc.ask.turns {
            let question = t.question.read(cx).selected_text();
            if !question.trim().is_empty() {
                parts.push(question.trim().to_string());
            }
            let answer = t.view.read(cx).selected_text();
            if !answer.trim().is_empty() {
                parts.push(folio_core::ai::md::plain(&answer));
            }
        }
        if parts.is_empty() && !joined.trim().is_empty() {
            parts.push(folio_core::ai::md::plain(&joined));
        }
        // A display the selection starts in goes first, one it ends in last, unless the view
        // copied it already
        let shown = |tex: &str| format!("$$\n{}\n$$", tex.trim());
        let missing: Vec<(String, bool)> = displays.into_iter().filter(|(t, _)| !parts.iter().any(|p| p.contains(&shown(t)))).collect();
        let first: Vec<String> = missing.iter().filter(|d| d.1 || parts.is_empty()).map(|d| shown(&d.0)).collect();
        let last: Vec<String> = missing.iter().filter(|d| !d.1 && !parts.is_empty()).map(|d| shown(&d.0)).collect();
        let text = first.into_iter().chain(parts).chain(last).collect::<Vec<_>>().join("\n\n");
        cx.stop_propagation();
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        if crate::dev::requested() {
            self.doc.text.copied = Some(text);
        }
    }

    /// Forget everything tied to the key (it was removed)
    pub fn ai_disconnected(&mut self) {
        self.ai.key = None;
        self.ai.connected = false;
        let docs: Vec<i64> = self.ai.files.keys().copied().collect();
        self.ai.files.clear();
        for d in docs {
            self.remember_setting(&format!("{SET_FILE}{d}"), String::new());
        }
        self.remember_setting(SET_CONNECTED, "0".into());
        self.remember_setting(SET_HINT, String::new());
    }

    /// A line for the dev steps: the thread's state
    pub fn ask_state_line(&self) -> String {
        let p = &self.doc.ask;
        let last = p.turns.last();
        let cites: Vec<String> = last
            .map(|t| {
                let l = linked(&t.turn.answer, self.doc.viewer.as_ref().map_or(usize::MAX, |v| v.pages));
                l.match_indices("folio://page/").map(|(i, _)| l[i..].split(')').next().unwrap_or("").to_string()).collect()
            })
            .unwrap_or_default();
        let state = last.map_or("none".to_string(), |t| match &t.state {
            State::Waiting(w) => format!("waiting: {w}"),
            State::Streaming => "streaming".into(),
            State::Done => "done".into(),
            State::Stopped => "stopped".into(),
            State::Failed(e) => format!("failed: {}", e.title()),
        });
        format!(
            "{{\"kind\":\"ask\",\"open\":{},\"connected\":{},\"provider\":{:?},\"turns\":{},\"state\":{:?},\"answer_chars\":{},\"first_ms\":{},\"done_ms\":{},\"note\":{},\"citations\":{:?},\"pending\":{},\"flash\":{}}}",
            p.open,
            self.ai.connected,
            match self.ai_provider() {
                Some(crate::signin::Provider::Plan) => "plan",
                Some(crate::signin::Provider::Key) => "key",
                None => "none",
            },
            p.turns.len(),
            state,
            last.map_or(0, |t| t.turn.answer.chars().count()),
            last.and_then(|t| t.first_ms).map_or("null".into(), |m| format!("{m:.1}")),
            last.and_then(|t| t.done_ms).map_or("null".into(), |m| format!("{m:.1}")),
            last.and_then(|t| t.note.clone()).map_or("null".into(), |n| format!("{n:?}")),
            cites,
            p.pending.as_ref().map_or("null".into(), |c| format!("{{\"pages\":[{},{}],\"chars\":{}}}", c.pages.0, c.pages.1, c.selection.chars().count())),
            self.doc.ask.flash.as_ref().map_or("null".into(), |f| format!("{{\"page\":{},\"rects\":{}}}", f.page + 1, f.rects.len())),
        )
    }

    /// The thread's contents (drawn by `AskThread`)
    fn ask_thread(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity().downgrade();
        crate::texmath::forget_displays();
        // Before the first question: the passage it will be about, at the top, where its quote
        // stands once asked and where it stood before there was a way to ask (VERIFY-CLEAN4 L-4);
        // else nothing. No mark of its own: the header's sparkle already says what this is.
        if self.doc.ask.turns.is_empty() {
            return div()
                .id("ask-thread")
                .size_full()
                .children(self.doc.ask.pending.as_ref().map(|c| div().px(zpx(16.)).pt(zpx(14.)).child(self.pending_quote(c, cx))))
                .into_any_element();
        }
        // Following the newest words: at the end, as laid out this time. Asked for on every
        // drawing, not once when words arrive: an answer's text settles its height over the
        // next frames (wrapping, formulas), and a scroll measured before that falls short.
        if self.doc.ask.follow {
            self.doc.ask.scroll.scroll_to_bottom();
        }
        let mut body = div().flex().flex_col().gap(zpx(26.)).px(zpx(16.)).pt(zpx(14.)).pb(zpx(18.));
        for (i, t) in self.doc.ask.turns.iter().enumerate() {
            let mut turn = div().flex().flex_col().gap(zpx(10.));
            // The reader's question, and the passage it's about, in a bubble at the right; the
            // answer below is plain text across the column, so which is which shows at a glance
            let mut asked = div()
                .max_w(relative(0.88))
                .flex()
                .flex_col()
                .gap(zpx(7.))
                .px(zpx(12.))
                .py(zpx(9.))
                .rounded(zpx(14.))
                .bg(theme::question_bg());
            if let Some(c) = &t.turn.context {
                asked = asked.child(quote(c));
            }
            asked = asked.child(
                div()
                    .text_size(zpx(13.5))
                    .text_color(theme::ink())
                    .child(TextView::new(&t.question).style(theme::text_view_style(true)).selectable(true)),
            );
            turn = turn.child(div().flex().justify_end().child(asked));
            if let Some(n) = &t.note {
                turn = turn.child(div().text_size(zpx(11.5)).text_color(theme::ink_subtle()).child(n.clone()));
            }
            let e = entity.clone();
            if !t.turn.answer.is_empty() {
                let seen = (i + 1 == self.doc.ask.turns.len()).then(|| self.ai.answer_painted.clone());
                turn = turn.child(
                    div()
                        .relative()
                        .text_size(zpx(13.5))
                        .line_height(rems(1.5))
                        .text_color(theme::ink())
                        .child(crate::tables::reset())
                        .when_some(seen, |d, seen| {
                            d.child(canvas(move |b, _, _| *seen.borrow_mut() = Some((b, SharedString::default())), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                        })
                        .child(
                        TextView::new(&t.view)
                            .plugin(crate::texmath::InlineMath)
                            .plugin(crate::texmath::DisplayMath)
                            .plugin(crate::tables::Edge)
                            .table_actions(crate::tables::fade_under)
                            .style(theme::text_view_style(true))
                            .selectable(true)
                            // A selection's source, which `copy_answer_selection` turns into text
                            .selection_format(gpui_kit::base::SelectionFormat::Source)
                            .motion(answer_motion())
                            .on_link_click(move |url, _, _, cx| {
                                let url = url.to_string();
                                e.update(cx, |this, cx| this.ask_follow(&url, cx)).ok();
                            }),
                    ),
                );
            }
            match &t.state {
                State::Waiting(what) => turn = turn.child(waiting(what)),
                State::Streaming => {}
                State::Done | State::Stopped => {
                    let stopped = t.state == State::Stopped;
                    turn = turn.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(4.))
                            .text_size(zpx(11.5))
                            .text_color(theme::ink_subtle())
                            .when(stopped, |d| d.child("Stopped."))
                            .when(!t.turn.answer.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id(("ask-copy", i))
                                        .flex()
                                        .items_center()
                                        .gap(zpx(4.))
                                        .px(zpx(6.))
                                        .h(zpx(22.))
                                        .rounded(zpx(6.))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(theme::hover_bg()).text_color(theme::ink_muted()))
                                        .on_click(cx.listener(move |this, _, _, cx| this.ask_copy(i, cx)))
                                        .child(svg().flex_none().path("icons/copy.svg").size(zpx(12.)).text_color(theme::ink_subtle()))
                                        .child("Copy"),
                                )
                            }),
                    );
                }
                State::Failed(e) => turn = turn.child(self.error_card(e, t.until, i + 1 == self.doc.ask.turns.len(), cx)),
            }
            body = body.child(turn);
        }
        div()
            .id("ask-thread")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.doc.ask.scroll)
            .capture_action(cx.listener(|this, _: &gpui_kit::base::input::Copy, window, cx| this.copy_answer_selection(window, cx)))
            // Where a drag over the answers goes, for the displays it sweeps (texmath)
            .capture_any_mouse_down(|ev, _, _| {
                if ev.button == MouseButton::Left {
                    crate::texmath::drag_press(ev.position);
                }
            })
            .on_mouse_move(|ev, _, _| crate::texmath::drag_to(ev.position, ev.pressed_button == Some(MouseButton::Left)))
            .capture_any_mouse_up(|ev, _, _| crate::texmath::drag_to(ev.position, false))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, _| {
                // Scrolling up stops following the newest words; back at the bottom resumes
                let dy = f32::from(ev.delta.pixel_delta(px(16.)).y);
                if dy > 0. {
                    this.doc.ask.follow = false;
                } else {
                    let s = &this.doc.ask.scroll;
                    let max = f32::from(s.max_offset().y);
                    this.doc.ask.follow = max - (-f32::from(s.offset().y)) < 24.;
                }
            }))
            .child(body)
            .into_any_element()
    }

    /// Draw the thread again (it's a cached view: a change it can't see, such as its scroll set
    /// from outside, shows only then)
    pub fn redraw_thread(&self, cx: &mut Context<Self>) {
        if let Some(t) = &self.ai.thread {
            t.update(cx, |_, cx| cx.notify());
        }
    }

    /// What decides how the thread looks, besides the answers' text (their views tell
    /// `AskThread` themselves)
    fn thread_sig(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let p = &self.doc.ask;
        (self.doc.id, p.gen, p.turns.len(), p.pending.is_some(), self.ai_provider().is_some(), theme::is_dark(), kiln_ui::zoom::zoom().to_bits()).hash(&mut h);
        for t in &p.turns {
            let state = match &t.state {
                State::Waiting(w) => format!("w{w}"),
                State::Streaming => "s".into(),
                State::Done => "d".into(),
                State::Stopped => "x".into(),
                State::Failed(e) => format!("f{}", e.title()),
            };
            (state, t.turn.answer.is_empty(), t.note.is_some(), t.turn.context.is_some(), shown_secs(t.until)).hash(&mut h);
        }
        h.finish()
    }

    /// The first citation link in the last answer (dev steps follow it)
    pub fn first_citation(&self, n: usize) -> Option<String> {
        let t = self.doc.ask.turns.last()?;
        let l = linked(&t.turn.answer, self.doc.viewer.as_ref().map_or(usize::MAX, |v| v.pages));
        l.match_indices("folio://page/").nth(n).map(|(i, _)| l[i..].split(')').next().unwrap_or("").to_string())
    }

    /// Put `text` in the panel's field (dev steps)
    pub fn ask_type(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.ask_input(window, cx);
        input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
    }
}

fn quote(c: &Passage) -> Div {
    quote_with(c, None)
}

/// The passage's quote, with something beside its page label
fn quote_with(c: &Passage, beside: Option<AnyElement>) -> Div {
    div()
        .pl(zpx(10.))
        .border_l_2()
        .border_color(theme::alpha(theme::accent(), 0.6))
        .flex()
        .flex_col()
        .gap(zpx(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(zpx(3.))
                .text_size(zpx(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::ink_subtle())
                .child(pages_label(c.pages))
                .children(beside),
        )
        .child(
            div()
                .text_size(zpx(12.5))
                .line_height(rems(1.45))
                .text_color(theme::ink_muted())
                .line_clamp(5)
                .text_ellipsis()
                .child(c.selection.clone()),
        )
}

fn waiting(what: &str) -> Div {
    div().flex().items_center().gap(zpx(8.)).text_size(zpx(12.)).text_color(theme::ink_subtle()).child(kiln_ui::Breathe::new("ask-wait", div().size(zpx(7.)).rounded_full().bg(theme::accent()))).child(what.to_string())
}

/// The thread as a view of its own, drawn cached: while the pages scroll, a long answer beside
/// them isn't laid out and painted again each frame. It is drawn again when `ask_frame` sees the
/// thread change, when an answer's view changes (new text parsed, its words fading in, a
/// selection in it), or when something in it is hovered, clicked or scrolled.
pub struct AskThread {
    app: WeakEntity<FolioApp>,
    watched: HashMap<EntityId, Subscription>,
}

impl Render for AskThread {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else { return div().into_any_element() };
        let views: Vec<Entity<TextViewState>> = app.read(cx).doc.ask.turns.iter().flat_map(|t| [t.question.clone(), t.view.clone()]).collect();
        self.watched.retain(|id, _| views.iter().any(|v| v.entity_id() == *id));
        for v in views {
            self.watched.entry(v.entity_id()).or_insert_with(|| cx.observe(&v, |_, _, cx| cx.notify()));
        }
        let _ = window;
        app.update(cx, |app, cx| app.ask_thread(cx))
    }
}

/// Try Again while a wait still runs: whole seconds, rounded up, as a clock ("Try Again in
/// 0:12"), so the label keeps one form whatever the wait
fn retry_in(left: Duration) -> String {
    let s = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    format!("Try Again in {}:{:02}", s / 60, s % 60)
}

/// The seconds a wait still shows (the thread is drawn again when it changes)
fn shown_secs(until: Option<Instant>) -> u64 {
    until.map_or(u64::MAX, |u| {
        let l = u.saturating_duration_since(Instant::now());
        l.as_secs() + u64::from(l.subsec_nanos() > 0)
    })
}


/// A question as markdown that reads as typed: every mark escaped, so nothing in it is taken
/// for emphasis, a formula or a link
fn literal(question: &str) -> String {
    let mut out = String::with_capacity(question.len());
    for c in question.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod fit_tests {
    use super::{fit_columns, retry_in, ASK_FLOOR, DOC_FLOOR, DOC_MIN, PANEL_MAX, PANEL_MIN};
    use std::time::Duration;

    /// A question reads as typed: no mark in it is taken for markdown or a formula
    #[test]
    fn a_question_reads_as_typed() {
        for q in ["Is $x$ *really* `p < 0.05`?", "What's [1] at 10_000 # of_runs?", "a\\b & <i>"] {
            assert_eq!(folio_core::ai::md::plain(&super::literal(q)), q);
        }
    }

    #[test]
    fn a_wait_counts_down_in_whole_seconds() {
        assert_eq!(retry_in(Duration::from_millis(11_200)), "Try Again in 0:12");
        assert_eq!(retry_in(Duration::from_millis(1_000)), "Try Again in 0:01");
        assert_eq!(retry_in(Duration::from_millis(300)), "Try Again in 0:01");
        assert_eq!(retry_in(Duration::from_secs(150)), "Try Again in 2:30");
    }

    #[test]
    fn the_panels_never_overfill_the_window() {
        // VERIFY-CLEAN B-2: the default window, thumbnails open, Ask dragged to its widest
        let (s, a) = fit_columns(960., 232., PANEL_MAX, false);
        assert_eq!((s, a), (232., 960. - 232. - DOC_MIN));
        // No side panel: the pages keep their room
        assert_eq!(fit_columns(960., 0., PANEL_MAX, false), (0., 960. - DOC_MIN));
        // Room enough: what was chosen
        assert_eq!(fit_columns(1900., 232., 384., false), (232., 384.));
        assert_eq!(fit_columns(960., 232., 0., false), (232., 0.));
        // A narrow window: Ask at its least, then the side panel hides, then Ask narrows on
        assert_eq!(fit_columns(850., 232., 384., false), (232., PANEL_MIN));
        let (s, a) = fit_columns(700., 232., 384., false);
        assert_eq!(s, 0.);
        assert!(a >= ASK_FLOOR && 700. - a >= DOC_FLOOR, "{a}");
        // The least window (520): the pages still have room, Ask still fits its controls
        for side in [0., 232., 480.] {
            for ask in [0., PANEL_MIN, 384., PANEL_MAX] {
                let (s, a) = fit_columns(520., side, ask, false);
                assert!(520. - s - a >= DOC_FLOOR - 0.5, "{side} {ask}: {s} {a}");
                assert!(ask == 0. || a >= ASK_FLOOR, "{side} {ask}: {a}");
            }
        }
        // And everywhere between
        let mut w = 520.;
        while w < 2600. {
            for side in [0., 180., 232., 480.] {
                for ask in [0., PANEL_MIN, 384., PANEL_MAX] {
                    let (s, a) = fit_columns(w, side, ask, false);
                    assert!(w - s - a >= DOC_FLOOR - 0.5, "{w} {side} {ask}: {s} {a}");
                    assert!(s == 0. || s == side || (ask == 0. && s >= crate::panels::PANEL_MIN && s < side));
                    assert!(a <= ask);
                    // With Ask closed the side panel always shows, narrowed if it must
                    assert!(ask > 0. || side == 0. || s > 0., "{w} {side}: hidden");
                }
            }
            w += 7.;
        }
    }

    /// The least window holds either panel beside the pages' floor; narrower still (a zoomed
    /// interface), a side panel asked for shows at its least (VERIFY-CLEAN4 N-2)
    #[test]
    fn the_least_window_holds_either_panel() {
        const { assert!(super::WINDOW_MIN.0 >= crate::panels::PANEL_MIN + DOC_FLOOR) };
        const { assert!(super::WINDOW_MIN.0 >= ASK_FLOOR + DOC_FLOOR) };
        for w in [400., 380., 320.] {
            assert_eq!(fit_columns(w, 232., 0., false), (crate::panels::PANEL_MIN, 0.), "{w}");
            assert_eq!(fit_columns(w, 232., 384., true), (crate::panels::PANEL_MIN, 0.), "{w}");
        }
        // Too narrow even for that: the pages keep the window
        assert_eq!(fit_columns(280., 232., 0., false), (0., 0.));
    }

    /// The side panel asked for last takes the room and Ask steps aside, never both hidden
    /// (VERIFY-CLEAN2 M-3)
    #[test]
    fn the_panel_asked_for_last_wins_a_narrow_window() {
        assert_eq!(fit_columns(520., 232., 384., true), (232., 0.));
        assert_eq!(fit_columns(700., 232., 384., true), (232., 0.));
        // Room for both: both, whichever came last
        assert_eq!(fit_columns(1900., 232., 384., true), (232., 384.));
        assert_eq!(fit_columns(850., 232., 384., true), (232., PANEL_MIN));
        // VERIFY-CLEAN3 M-2: a 480 pt side panel in a 660 pt window, Ask closed or not
        assert_eq!(fit_columns(660., 480., 0., false), (420., 0.));
        assert_eq!(fit_columns(660., 480., 384., true), (420., 0.));
        assert_eq!(fit_columns(520., 480., 0., false), (280., 0.));
        let mut w = 520.;
        while w < 2600. {
            for side in [180., 232., 480.] {
                for ask in [PANEL_MIN, 384., PANEL_MAX] {
                    let (s, a) = fit_columns(w, side, ask, true);
                    // It always shows: narrowed when the window can't hold its width (VERIFY-CLEAN3 M-2)
                    assert!(s >= crate::panels::PANEL_MIN && s <= side, "{w} {side} {ask}: the side panel shows ({s})");
                    assert!(w - s - a >= DOC_FLOOR - 0.5, "{w} {side} {ask}: {s} {a}");
                }
            }
            w += 7.;
        }
    }
}
