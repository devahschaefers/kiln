//! One open document: its page column, where the reader is, the zoom, the bitmaps it has, the
//! requests in flight, and what each frame draws. GPUI only appears at the edges (images and
//! the paint snapshot); the decisions are folio-core's.

use crate::engine::Engine;
use folio_core::cache::Cache;
use folio_core::history::History;
use folio_core::index::TextIndex;
use folio_core::layout::{Anchor, Layout, Rect, Spread, MAX_ZOOM, MIN_ZOOM};
use folio_core::scheduler::{sharp_for, Config, Key, Planner, Sharp, Tier, View};
use folio_core::scroll::{Coast, Glide, Velocity};
use folio_core::store::DocState;
use folio_engine::text::PageText;
use folio_engine::{Bitmap, Dest, DocId, Event, Link, OpenError, OutlineItem, ReqId, ToWorker};
use gpui_kit::{point, px, size, Bounds, Pixels, RenderImage, SharedString};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Logical pixels per point at 100 %: a point is 1/72 inch; on macOS a logical pixel is a point,
/// elsewhere 1/96 inch (as browsers and pdf.js do)
pub const BASE_ZOOM: f64 = if cfg!(target_os = "macos") { 1.0 } else { 96. / 72. };
/// Fit Width goes no further than this (250%)
pub const FIT_WIDTH_CAP: f64 = 2.5 * BASE_ZOOM;
/// Zoom stops for the keys, in percent
const STOPS: &[f64] = &[
    10., 25., 33., 50., 67., 75., 90., 100., 110., 125., 150., 175., 200., 250., 300., 400., 500., 600., 800., 1000.,
    1200., 1600., 2400., 3200., 4800.,
];
/// Faster than this (px/s) is a fling: previews first, no tiles
const FLING: f64 = 2500.;
/// Faster than this many view heights a second, a page is in view for less than a sharp
/// render takes to arrive (~20 ms): previews only
const HURRY_VIEWS: f64 = 20.;
/// A zoom gesture counts as ongoing this long after its last step
pub const ZOOM_SETTLE: Duration = Duration::from_millis(160);
/// A cancelled request should come back within this; then its worker is presumed stuck
const CANCEL_GRACE: Duration = Duration::from_millis(1500);
/// No render takes this long (the slowest corpus page takes ~1 s)
const RENDER_LIMIT: Duration = Duration::from_secs(25);
/// A request that failed (or crashed its worker) this often isn't asked for again
const GIVE_UP: u8 = 3;
/// The wait before asking again after the first failure; it triples after each one
const RETRY: Duration = Duration::from_millis(300);

/// A request that failed: how often, and when it may be asked for again
#[derive(Clone, Copy, Debug)]
struct Failure {
    count: u8,
    retry_at: Instant,
}

impl Failure {
    fn given_up(&self) -> bool {
        self.count >= GIVE_UP
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomMode {
    FitWidth,
    FitPage,
    Free,
}

#[derive(Clone)]
pub struct Pic {
    pub img: Arc<RenderImage>,
    pub w: u32,
    pub h: u32,
    /// In night mode's look: drawn until a picture in the current look replaces it
    pub night: bool,
    /// The page's edits as they were when it was asked for (see `Viewer::set_rev`): drawn until
    /// a picture of the current ones replaces it
    pub rev: u32,
    /// When it arrived, and whether it fades in over what was there (a first sharp picture over
    /// the preview, a tile over the stretched page)
    pub born: Instant,
    pub fade: bool,
}

/// How long a sharp picture takes to fade in over the preview (M5: not a pop)
pub const FADE: Duration = Duration::from_millis(140);

impl Pic {
    pub fn new(b: Bitmap, night: bool) -> Option<Pic> {
        let (w, h) = (b.w, b.h);
        let buf = image::RgbaImage::from_raw(w, h, b.data)?;
        let img = Arc::new(RenderImage::new([image::Frame::new(buf)]));
        Some(Pic { img, w, h, night, rev: 0, born: Instant::now(), fade: false })
    }

    /// How far it has faded in, 0–1
    pub fn shown(&self, now: Instant) -> f32 {
        let fade = crate::theme::motion(FADE);
        if !self.fade || fade.is_zero() {
            return 1.;
        }
        let k = (now.saturating_duration_since(self.born).as_secs_f32() / fade.as_secs_f32()).min(1.);
        // Ease out: most of the change early
        1. - (1. - k) * (1. - k)
    }

    fn bytes(&self) -> usize {
        self.w as usize * self.h as usize * 4
    }
}

struct Flight {
    key: Key,
    /// Asked for in night mode's look
    night: bool,
    /// Asked for turned this many quarter turns (a picture of another turn is thrown away)
    rot: u8,
    /// The page's edits' revision when asked for
    rev: u32,
    worker: usize,
    sent: Instant,
    cancelled: Option<Instant>,
}

/// Timings of one open, from the moment the file was asked for (or the process started)
#[derive(Clone, Debug, Default)]
pub struct OpenTimes {
    pub opened_ms: Option<f64>,
    pub first_preview_ms: Option<f64>,
    pub first_sharp_ms: Option<f64>,
}

/// Render latency samples per tier, for the HUD
#[derive(Default)]
pub struct Latency {
    pub preview: VecDeque<f32>,
    pub sharp: VecDeque<f32>,
    pub tile: VecDeque<f32>,
    pub copy: VecDeque<f32>,
    /// From the scroll settling to every visible page sharp, ms
    pub settle: VecDeque<f32>,
}

fn keep(q: &mut VecDeque<f32>, v: f32) {
    q.push_back(v);
    if q.len() > 200 {
        q.pop_front();
    }
}

/// What a frame draws for one page, in canvas coordinates (logical px, device-aligned)
pub struct PageDraw {
    pub page: usize,
    pub rect: Bounds<Pixels>,
    /// The whole page: a sharp render if there is one (of any size), else the preview
    pub base: Option<Arc<RenderImage>>,
    /// A sharp picture fading in over `base` (the preview), and how far (0–1)
    pub fade: Option<(Arc<RenderImage>, f32)>,
    /// Tiles, each with how far it has faded in
    pub tiles: Vec<(Bounds<Pixels>, Arc<RenderImage>, f32)>,
    pub broken: bool,
}

/// The first page, asked for at a guessed fit-width size while the window was being made
#[derive(Clone, Copy, Debug)]
pub struct FirstGuess {
    pub id: ReqId,
    pub worker: usize,
    pub view_w: f64,
    pub scale: f64,
}

/// The outline and links are asked for once the first page is sharp, or after this
const ASK_AFTER: Duration = Duration::from_millis(500);
/// Pages whose text (with every character's box) is kept: those in view and a few more
const TEXTS_KEPT: usize = 48;

pub struct Viewer {
    pub doc: DocId,
    pub path: PathBuf,
    /// The file's name
    pub title: SharedString,
    /// The title the document gives itself, when it has a real one
    pub doc_title: Option<SharedString>,
    pub opened: bool,
    pub error: Option<(OpenError, String)>,
    pub pages: usize,
    pub layout: Layout,
    pub sx: f64,
    pub sy: f64,
    pub mode: ZoomMode,
    /// The canvas, logical px
    pub view_w: f64,
    pub view_h: f64,
    pub scale: f64,
    /// The canvas has been measured (nothing is rendered for a guessed size)
    sized: bool,
    pub cfg: Config,
    previews: Cache<u32, Pic>,
    sharp: Cache<u32, Pic>,
    tiles: Cache<Key, Pic>,
    flights: HashMap<ReqId, Flight>,
    flying: HashMap<Key, ReqId>,
    failures: HashMap<Key, Failure>,
    /// Pages whose ranges each worker was asked to size (re-asked after a respawn)
    size_ranges: Vec<(u32, u32)>,
    /// The size requests wait until the first renders have been sent
    sizes_sent: bool,
    /// A first-page render asked for before the window existed: (id, worker, view_w, scale)
    pub guess: Option<FirstGuess>,
    pub velocity: Velocity,
    glide: Option<Glide>,
    coast: Option<Coast>,
    last_step: Option<Instant>,
    pub dir: i8,
    zoom_at: Option<Instant>,
    pub moved_at: Instant,
    settling: bool,
    epoch: Instant,
    /// Bitmaps evicted since the last frame: their textures are released at the next paint
    pub drops: Vec<Arc<RenderImage>>,
    pub t0: Instant,
    pub times: OpenTimes,
    pub latency: Latency,
    pub requests: u64,
    pub cancels: u64,
    last_center: usize,
    /// The document's outline, once a worker has read it (empty: it has none)
    pub outline: Option<Arc<Vec<OutlineItem>>>,
    outline_asked: bool,
    /// Each page's links, once a worker has read them (asked for as pages come into view)
    links: HashMap<u32, Arc<Vec<Link>>>,
    links_asked: HashSet<u32>,
    /// Pages' text with their characters' boxes (for selecting, and for drawing find's matches),
    /// asked for as pages come into view; oldest first
    texts: HashMap<u32, Arc<PageText>>,
    text_order: VecDeque<u32>,
    text_asked: HashSet<u32>,
    /// Pages whose text is needed though they may not be in view (a selection's ends, find's
    /// current match)
    pub text_wanted: Vec<u32>,
    /// A page whose text was cut at the most a page holds, and how much was left out (taken
    /// once by the app, which tells the reader); then None for the rest of the document
    pub clipped: Option<(usize, u32)>,
    told_clipped: bool,
    /// Every page's text as a string, read in the background once find needs it
    pub index: TextIndex,
    /// The pages the thumbnail sidebar shows, while it's open
    pub thumbs: Option<(usize, usize)>,
    /// The page the scrollbar's scrubber shows (its preview is wanted, wherever it is)
    pub scrub: Option<usize>,
    /// The thumbnail sidebar's column: the same pages, small (the sidebar sets its zoom and gaps)
    pub thumb_layout: Layout,
    pub history: History,
    /// Where the reader was last time, put back when the document opens
    pub restore: Option<DocState>,
    /// Pages are asked for in night mode's look
    pub night: bool,
    /// One page (or spread) at a time: the row shown, and how far the reader has pushed past
    /// its end (a page turns past a threshold)
    pub paged: bool,
    row: usize,
    push: f64,
    /// When the last page turn happened and which way (pages slide in from that side)
    pub turned: Option<(Instant, i8)>,
    /// A zoom under way (fit, steps, actual size): eased instead of a jump
    zooming: Option<ZoomAnim>,
    /// Each edited page's revision (the reader's edits, drawn by the workers): pictures of an
    /// older one are shown until they're replaced
    revs: HashMap<u32, u32>,
    /// The document's permissions allow edits (it says so as it opens)
    pub editable: bool,
    /// In a tab behind the one shown: nothing is drawn or asked for, and only the pictures of
    /// the pages in view are kept (`hide`)
    hidden: bool,
}

/// An animated zoom: from `z0` to `z1` around a point of the view, the scroll offsets corrected
/// on the way so it ends exactly where the jump would have (`to`)
#[derive(Clone, Copy, Debug)]
struct ZoomAnim {
    start: Instant,
    z0: f64,
    z1: f64,
    fx: f64,
    fy: f64,
    to: (f64, f64),
    /// How far along the last frame was (0–1)
    k: f64,
}

/// An animated zoom's length
pub const ZOOM_ANIM: Duration = Duration::from_millis(190);

/// How far past a page's end a wheel or trackpad must push to turn to the next
const TURN_PUSH: f64 = 140.;
/// A page turn's slide
pub const TURN: Duration = Duration::from_millis(170);

fn mb_env(name: &str, default: usize) -> usize {
    kiln_core::env::parse::<usize>(name).unwrap_or(default) << 20
}

impl Viewer {
    pub fn new(doc: DocId, path: PathBuf, t0: Instant) -> Viewer {
        let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into());
        let cfg = Config { window: kiln_core::env::parse("FOLIO_PREVIEW_WINDOW").unwrap_or(500), ..Config::default() };
        Viewer {
            doc,
            path,
            title: title.into(),
            doc_title: None,
            opened: false,
            error: None,
            pages: 0,
            layout: Layout::new(0, (612., 792.)),
            sx: 0.,
            sy: 0.,
            mode: ZoomMode::FitWidth,
            view_w: 800.,
            view_h: 600.,
            scale: 1.,
            sized: false,
            cfg,
            previews: Cache::new(mb_env("FOLIO_PREVIEW_MB", 192)),
            sharp: Cache::new(mb_env("FOLIO_SHARP_MB", 320)),
            tiles: Cache::new(mb_env("FOLIO_TILE_MB", 160)),
            flights: HashMap::new(),
            flying: HashMap::new(),
            failures: HashMap::new(),
            size_ranges: Vec::new(),
            sizes_sent: false,
            guess: None,
            velocity: Velocity::default(),
            glide: None,
            coast: None,
            last_step: None,
            dir: 1,
            zoom_at: None,
            moved_at: Instant::now(),
            settling: false,
            epoch: Instant::now(),
            drops: Vec::new(),
            t0,
            times: OpenTimes::default(),
            latency: Latency::default(),
            requests: 0,
            cancels: 0,
            last_center: 0,
            outline: None,
            outline_asked: false,
            links: HashMap::new(),
            links_asked: HashSet::new(),
            texts: HashMap::new(),
            text_order: VecDeque::new(),
            text_asked: HashSet::new(),
            text_wanted: Vec::new(),
            clipped: None,
            told_clipped: false,
            index: TextIndex::default(),
            thumbs: None,
            scrub: None,
            thumb_layout: Layout::new(0, (612., 792.)),
            history: History::default(),
            restore: None,
            night: false,
            paged: false,
            row: 0,
            push: 0.,
            turned: None,
            zooming: None,
            revs: HashMap::new(),
            editable: false,
            hidden: false,
        }
    }

    // --- behind another tab ---------------------------------------------------------------------

    /// Another tab is shown now: nothing more is asked for, and only what this view was showing
    /// is kept, so coming back shows it at once. `find`: its find bar is open, so the text it
    /// searches stays. Every texture goes (`drops`); the pictures kept are uploaded again when
    /// the tab is.
    pub fn hide(&mut self, find: bool, engine: &mut Engine) {
        if self.hidden {
            return;
        }
        // A zoom or glide under way ends where it was going
        if let Some(a) = self.zooming.take() {
            self.layout.zoom = a.z1;
            (self.sx, self.sy) = a.to;
        }
        if let Some(g) = self.glide.take() {
            self.sy = g.target;
        }
        self.coast = None;
        self.turned = None;
        self.zoom_at = None;
        self.scrub = None;
        self.thumbs = None;
        self.clamp();
        self.hidden = true;
        let now = Instant::now();
        for (id, f) in self.flights.iter_mut().filter(|(_, f)| f.cancelled.is_none()) {
            engine.cancel(f.worker, *id);
            f.cancelled = Some(now);
        }
        if !self.opened {
            return;
        }
        let shown = self.visible_pages();
        let view = |p: &u32| shown.contains(&(*p as usize));
        let mut gone: Vec<Pic> = self.previews.retain(|p| view(p));
        gone.extend(self.sharp.retain(|p| view(p)));
        // Tiles of the zoom shown, of the part in view
        let planner = Planner::new(&self.layout, self.view_desc(now), &self.cfg);
        let mut tiles: HashSet<Key> = HashSet::new();
        for p in planner.visible().filter(|p| matches!(planner.sharp(*p), Sharp::Tiled { .. })) {
            tiles.extend(planner.tiles(p, 0.));
        }
        drop(planner);
        gone.extend(self.tiles.retain(|k| tiles.contains(k)));
        self.drops.extend(gone.into_iter().map(|p| p.img));
        self.drops.extend(self.pictures());
        // The words on the pages in view stay (a selection, find's marks); the others' come again
        let keep = &shown;
        self.texts.retain(|p, _| keep.contains(&(*p as usize)));
        self.text_order.retain(|p| keep.contains(&(*p as usize)));
        let texts = &self.texts;
        self.text_asked.retain(|p| texts.contains_key(p));
        if !find {
            self.index = TextIndex::default();
        }
    }

    /// Shown again
    pub fn show(&mut self) {
        self.hidden = false;
        self.last_step = None;
        self.moved_at = Instant::now();
    }

    /// The workers let go of the document (it's opened again when its tab is shown): questions
    /// they hadn't answered will be asked again
    pub fn parked(&mut self) {
        self.outline_asked &= self.outline.is_some();
        let links = &self.links;
        self.links_asked.retain(|p| links.contains_key(p));
        let texts = &self.texts;
        self.text_asked.retain(|p| texts.contains_key(p));
        for w in 0..16 {
            self.index.died(w);
        }
    }

    /// The pictures it holds now
    fn pictures(&self) -> Vec<Arc<RenderImage>> {
        let all = self.previews.iter().map(|(_, p)| p).chain(self.sharp.iter().map(|(_, p)| p)).chain(self.tiles.iter().map(|(_, p)| p));
        all.map(|p| p.img.clone()).collect()
    }

    /// Whether `img` is one it holds
    pub fn holds(&self, img: &Arc<RenderImage>) -> bool {
        let same = |p: &Pic| Arc::ptr_eq(&p.img, img);
        self.previews.iter().any(|(_, p)| same(p)) || self.sharp.iter().any(|(_, p)| same(p)) || self.tiles.iter().any(|(_, p)| same(p))
    }

    /// The memory its pictures take
    pub fn picture_bytes(&self) -> usize {
        self.previews.bytes() + self.sharp.bytes() + self.tiles.bytes()
    }

    /// Hidden, and memory is short: the sharp pictures go (the small previews stay, stretched
    /// until the sharp ones come), or with `all` every one
    pub fn slim(&mut self, all: bool) {
        let mut gone: Vec<Pic> = Vec::new();
        let small = &self.previews;
        gone.extend(self.sharp.retain(|p| !all && !small.contains(p)));
        gone.extend(self.tiles.retain(|_| false));
        if all {
            gone.extend(self.previews.retain(|_| false));
        }
        self.drops.extend(gone.into_iter().map(|p| p.img));
    }

    /// The memory the tabs behind this one take comes out of its own, so all of them together
    /// hold no more than one document would
    pub fn leave_room(&mut self, others: usize) {
        self.sharp.set_budget(mb_env("FOLIO_SHARP_MB", 320).saturating_sub(others).max(32 << 20));
    }

    fn since_t0(&self) -> f64 {
        self.t0.elapsed().as_secs_f64() * 1000.
    }

    fn secs(&self, t: Instant) -> f64 {
        (t - self.epoch).as_secs_f64()
    }

    // --- geometry -------------------------------------------------------------------------------

    pub fn content_size(&self) -> (f64, f64) {
        self.layout.content_size(self.view_w)
    }

    fn clamp(&mut self) {
        let (cw, ch) = self.content_size();
        self.sx = self.sx.clamp(0., (cw - self.view_w).max(0.));
        if self.paged && !self.layout.is_empty() {
            let (lo, hi) = self.row_span();
            self.sy = self.sy.clamp(lo, hi);
        } else {
            self.sy = self.sy.clamp(0., (ch - self.view_h).max(0.));
        }
    }

    /// One page at a time: where the view's top may go while showing the current row (the row
    /// centred when it fits, else from a gap above it to a gap below)
    fn row_span(&self) -> (f64, f64) {
        let r = self.row.min(self.layout.rows().saturating_sub(1));
        let (top, h) = (self.layout.row_top(r), self.layout.row_h(r));
        let gap = self.layout.gap;
        if h + 2. * gap <= self.view_h {
            let y = top - (self.view_h - h) / 2.;
            (y, y)
        } else {
            (top - gap, top + h + gap - self.view_h)
        }
    }

    /// The row whose middle is nearest a view whose top is at `y` (a jump lands on it)
    fn row_for(&self, y: f64) -> usize {
        self.layout.row_at(y + (self.view_h / 2.).min(self.layout.row_h(self.row.min(self.layout.rows().saturating_sub(1))) / 2. + self.layout.gap))
    }

    /// One page (or spread) at a time, or the continuous column
    pub fn set_paged(&mut self, on: bool) {
        if on == self.paged {
            return;
        }
        let page = self.current_page();
        self.paged = on;
        self.push = 0.;
        self.turned = None;
        if on {
            self.row = self.layout.row_of(page);
            self.sy = self.row_span().0;
        }
        self.clamp();
        self.moved();
    }

    /// Turn `by` pages (rows) in one-page-at-a-time reading; false at either end
    pub fn turn_page(&mut self, by: i32) -> bool {
        let rows = self.layout.rows();
        if !self.paged || rows == 0 {
            return false;
        }
        let to = (self.row as i64 + i64::from(by)).clamp(0, rows as i64 - 1) as usize;
        self.push = 0.;
        if to == self.row {
            return false;
        }
        self.row = to;
        self.glide = None;
        self.coast = None;
        let (lo, hi) = self.row_span();
        // Forward lands on the page's top; back on its end, as if read backwards
        self.sy = if by > 0 { lo } else { hi };
        self.turned = (!crate::theme::reduce_motion()).then(|| (Instant::now(), by.signum() as i8));
        self.dir = by.signum() as i8;
        self.moved();
        true
    }

    /// A push past the row's end (wheel or trackpad), in one-page-at-a-time reading: turns the
    /// page once it has gone far enough. Returns what wasn't used.
    fn push_past(&mut self, dy: f64) -> f64 {
        let (lo, hi) = self.row_span();
        let y = self.sy + dy;
        let over = if y > hi { y - hi } else if y < lo { y - lo } else { 0. };
        if over == 0. {
            self.push = 0.;
            return dy;
        }
        if self.push.signum() != over.signum() {
            self.push = 0.;
        }
        self.push += over;
        if self.push.abs() >= TURN_PUSH && self.turned.is_none_or(|(t, _)| t.elapsed() > TURN * 2) {
            self.turn_page(if self.push > 0. { 1 } else { -1 });
            return 0.;
        }
        dy - over
    }

    pub fn max_y(&self) -> f64 {
        (self.content_size().1 - self.view_h).max(0.)
    }

    /// The canvas size and scale for this frame; refits the zoom if a fit mode is on
    pub fn set_viewport(&mut self, w: f64, h: f64, scale: f64) {
        let changed = (w - self.view_w).abs() > 0.5 || (h - self.view_h).abs() > 0.5 || scale != self.scale;
        let was_sized = self.sized;
        self.view_w = w.max(50.);
        self.view_h = h.max(50.);
        self.scale = scale;
        self.sized = true;
        if changed && self.opened {
            let z = self.layout.zoom;
            self.refit();
            if was_sized && (self.layout.zoom - z).abs() > 1e-9 {
                // The window or the panels beside the pages are changing size: the pictures
                // stretch while it lasts (as in a pinch) and sharp ones follow when it stops
                self.zoom_at = Some(Instant::now());
            }
        }
    }

    fn fit_zoom(&self) -> Option<f64> {
        match self.mode {
            // Capped: on a huge window a letter page would otherwise grow to three times its
            // size, its lines too long to read; past the cap the page sits on the desk
            ZoomMode::FitWidth => Some(self.layout.fit_width(self.view_w).min(FIT_WIDTH_CAP)),
            ZoomMode::FitPage => Some(self.layout.fit_page(self.current_page(), self.view_w, self.view_h)),
            ZoomMode::Free => None,
        }
    }

    fn refit(&mut self) {
        if let Some(z) = self.fit_zoom() {
            let a = self.layout.anchor(self.sy);
            self.layout.zoom = z;
            self.sy = self.layout.resolve(a);
            if self.mode == ZoomMode::FitPage {
                self.sy = self.page_y(a.page);
            }
            self.clamp();
        }
    }

    /// The page the reader is on: the one at the middle of the view
    pub fn current_page(&self) -> usize {
        if self.layout.is_empty() {
            return 0;
        }
        if self.paged {
            return self.layout.row_pages(self.row).start;
        }
        // At the very top or bottom, the first or last page
        if self.sy <= 0.5 {
            return 0;
        }
        if self.sy >= self.max_y() - 0.5 && self.max_y() > 0. {
            return self.layout.len() - 1;
        }
        self.layout.page_at(self.sy + self.view_h / 2.)
    }

    pub fn zoom_percent(&self) -> f64 {
        self.layout.zoom / BASE_ZOOM * 100.
    }

    /// Zoom to `zoom` keeping the point at (`fx`, `fy`) of the view where it is
    pub fn zoom_to(&mut self, zoom: f64, fx: f64, fy: f64, mode: ZoomMode) {
        if !self.opened {
            return;
        }
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (cw, _) = self.content_size();
        let a = self.layout.anchor(self.sy + fy);
        let r = self.layout.page_rect(a.page, cw);
        let rel_x = (self.sx + fx - r.x) / r.w.max(1e-9);
        self.layout.zoom = zoom;
        self.mode = mode;
        let (cw2, _) = self.content_size();
        let r2 = self.layout.page_rect(a.page, cw2);
        self.sy = self.layout.resolve(a) - fy;
        self.sx = r2.x + rel_x * r2.w - fx;
        self.clamp();
        self.glide = None;
        self.coast = None;
        self.zoom_at = Some(Instant::now());
        self.moved();
    }

    pub fn zoom_step(&mut self, up: bool) {
        // From where a zoom under way is going
        let cur = self.zooming.map_or(self.layout.zoom, |a| a.z1) / BASE_ZOOM * 100.;
        let next = if up {
            STOPS.iter().copied().find(|s| *s > cur + 0.5).unwrap_or(*STOPS.last().unwrap())
        } else {
            STOPS.iter().rev().copied().find(|s| *s < cur - 0.5).unwrap_or(STOPS[0])
        };
        self.animate_zoom(next / 100. * BASE_ZOOM, self.view_w / 2., self.view_h / 2., ZoomMode::Free, |_| {});
    }

    /// Zoom to `zoom` around (`fx`, `fy`) of the view, then `then` (a fit mode's own placing),
    /// eased over [`ZOOM_ANIM`] (at once when motion is reduced)
    pub fn animate_zoom(&mut self, zoom: f64, fx: f64, fy: f64, mode: ZoomMode, then: impl FnOnce(&mut Viewer)) {
        if !self.opened {
            return;
        }
        // Finish one under way first
        if let Some(a) = self.zooming.take() {
            self.layout.zoom = a.z1;
            (self.sx, self.sy) = a.to;
            self.clamp();
        }
        let (z0, sx0, sy0) = (self.layout.zoom, self.sx, self.sy);
        self.zoom_to(zoom, fx, fy, mode);
        then(self);
        let to = (self.sx, self.sy);
        let z1 = self.layout.zoom;
        if crate::theme::reduce_motion() || (z1 / z0 - 1.).abs() < 1e-3 && (to.1 - sy0).abs() < 1. {
            self.zoom_at = None;
            return;
        }
        // Back to the start; `step` takes it from there
        self.layout.zoom = z0;
        (self.sx, self.sy) = (sx0, sy0);
        self.zooming = Some(ZoomAnim { start: Instant::now(), z0, z1, fx, fy, to, k: 0. });
        self.last_step = Some(Instant::now());
    }

    /// Advance a zoom under way; true while it goes on
    fn step_zoom(&mut self, now: Instant) -> bool {
        let Some(mut a) = self.zooming else { return false };
        let t = (now.saturating_duration_since(a.start).as_secs_f64() / ZOOM_ANIM.as_secs_f64()).min(1.);
        if t >= 1. {
            self.zooming = None;
            self.layout.zoom = a.z1;
            (self.sx, self.sy) = a.to;
            self.clamp();
            self.zoom_at = None;
            self.moved();
            return false;
        }
        // Ease out (cubic), the zoom moving evenly in its logarithm
        let k = 1. - (1. - t).powi(3);
        let z = (a.z0.ln() + (a.z1.ln() - a.z0.ln()) * k).exp();
        let mode = self.mode;
        self.zoom_to(z, a.fx, a.fy, mode);
        // Where the plain zoom would leave the view at the end, against where the jump would:
        // close that gap in step with the zoom
        let left = 1. - k;
        if left > 1e-6 {
            let ex = (a.to.0 - self.sx) * (k - a.k) / (1. - a.k).max(1e-6);
            let ey = (a.to.1 - self.sy) * (k - a.k) / (1. - a.k).max(1e-6);
            self.sx += ex;
            self.sy += ey;
            self.clamp();
        }
        a.k = k;
        self.zooming = Some(a);
        true
    }

    /// A pinch or ctrl-scroll step: multiply the zoom by `factor` around a point
    pub fn zoom_by(&mut self, factor: f64, fx: f64, fy: f64) {
        let z = self.layout.zoom * factor;
        self.zoom_to(z, fx, fy, ZoomMode::Free);
    }

    /// A zoom gesture said it ended: sharp renders can start now, not after the settle time
    pub fn zoom_ended(&mut self) {
        self.zoom_at = None;
    }

    pub fn set_mode(&mut self, mode: ZoomMode) {
        if !self.opened {
            self.mode = mode;
            return;
        }
        let z = match mode {
            ZoomMode::FitWidth => self.layout.fit_width(self.view_w).min(FIT_WIDTH_CAP),
            ZoomMode::FitPage => self.layout.fit_page(self.current_page(), self.view_w, self.view_h),
            ZoomMode::Free => BASE_ZOOM,
        };
        let page = self.current_page();
        self.animate_zoom(z, self.view_w / 2., self.view_h / 2., mode, move |v| {
            if mode == ZoomMode::FitPage {
                v.go_to_page(page, false);
            }
        });
    }

    // --- scrolling ------------------------------------------------------------------------------

    fn moved(&mut self) {
        let now = Instant::now();
        self.moved_at = now;
        self.settling = true;
        let t = self.secs(now);
        self.velocity.push(t, self.sy);
    }

    /// Scroll by a precise amount now (a trackpad, a drag)
    pub fn scroll_by(&mut self, dx: f64, dy: f64) {
        self.glide = None;
        self.coast = None;
        let dy = if self.paged { self.push_past(dy) } else { dy };
        let y0 = self.sy;
        self.sx += dx;
        self.sy += dy;
        self.clamp();
        if self.sy != y0 {
            self.dir = if self.sy > y0 { 1 } else { -1 };
        }
        self.moved();
    }

    /// Glide to `y` (wheels, keys)
    pub fn glide_to(&mut self, y: f64) {
        self.coast = None;
        if self.paged {
            let row = self.row_for(y);
            if row != self.row {
                self.row = row;
                self.turned = (!crate::theme::reduce_motion()).then(|| (Instant::now(), if y > self.sy { 1 } else { -1 }));
                self.sy = y;
                self.glide = None;
                self.clamp();
                self.moved();
                return;
            }
        }
        let y = y.clamp(0., self.max_y());
        if (y - self.sy).abs() > 0.5 {
            self.dir = if y > self.sy { 1 } else { -1 };
        }
        if crate::theme::reduce_motion() {
            self.glide = None;
            self.sy = y;
            self.clamp();
            self.moved();
            return;
        }
        self.glide = Some(Glide::new(y));
        self.last_step = Some(Instant::now());
    }

    /// Glide by `dy` from wherever the current glide is heading
    pub fn glide_by(&mut self, dy: f64) {
        let from = self.glide.map_or(self.sy, |g| g.target);
        if self.paged {
            let (lo, hi) = self.row_span();
            let to = from + dy;
            if to > hi + 0.5 || to < lo - 0.5 {
                if (from - hi).abs() < 1. && dy > 0. || (from - lo).abs() < 1. && dy < 0. {
                    // At the end of the page already: a step past it turns the page
                    self.push = 0.;
                    self.turn_page(if dy > 0. { 1 } else { -1 });
                } else {
                    self.glide = Some(Glide::new(to.clamp(lo, hi)));
                    self.last_step = Some(Instant::now());
                }
                return;
            }
        }
        self.glide_to(from + dy);
    }

    /// Go to `y` so the eye can follow: a glide when it's near; from afar, a cut to just short
    /// of it and a glide the rest of the way (a long glide would crawl); at once when motion is
    /// reduced
    pub fn travel_to(&mut self, y: f64) {
        if crate::theme::reduce_motion() || self.paged {
            self.jump_to(y);
            return;
        }
        let d = y - self.sy;
        if d.abs() > self.view_h * 3. {
            self.jump_to(y - d.signum() * self.view_h * 0.75);
        }
        self.glide_to(y);
    }

    pub fn jump_to(&mut self, y: f64) {
        self.glide = None;
        self.coast = None;
        if self.paged {
            self.row = self.row_for(y);
        }
        let y0 = self.sy;
        self.sy = y;
        self.clamp();
        if self.sy != y0 {
            self.dir = if self.sy > y0 { 1 } else { -1 };
        }
        self.moved();
    }

    /// A flick ended: coast on at the measured speed
    pub fn release(&mut self) {
        let v = self.velocity.get(self.secs(Instant::now()));
        if v.abs() > 400. {
            self.coast = Some(Coast::new(v));
            self.last_step = Some(Instant::now());
        }
    }

    pub fn stop_motion(&mut self) {
        self.glide = None;
        self.coast = None;
    }

    /// Advance glides and coasts to now; true while something is still moving
    pub fn step(&mut self, now: Instant) -> bool {
        let dt = self.last_step.map_or(1. / 60., |t| (now - t).as_secs_f64().min(0.1));
        self.last_step = Some(now);
        let mut moving = self.step_zoom(now);
        if let Some(g) = self.glide {
            match g.step(self.sy, dt) {
                Some(y) => {
                    self.sy = y;
                    moving = true;
                }
                None => {
                    self.sy = g.target;
                    self.glide = None;
                }
            }
            self.clamp();
            self.moved();
        }
        if let Some(c) = self.coast.as_mut() {
            let (d, still) = c.step(dt);
            let y0 = self.sy;
            self.sy += d;
            self.clamp();
            if !still || self.sy == y0 {
                self.coast = None;
            } else {
                moving = true;
            }
            self.moved();
        }
        moving
    }

    pub fn animating(&self) -> bool {
        self.glide.is_some() || self.coast.is_some() || self.zooming.is_some() || self.turned.is_some_and(|(t, _)| t.elapsed() < TURN)
    }

    /// Where the view's top goes to show `page`: a gap of desk above it and nothing of the page
    /// before; in Fit Page, the page centred
    pub fn page_y(&self, page: usize) -> f64 {
        let top = self.layout.page_top(page);
        if self.mode == ZoomMode::FitPage {
            let r = self.layout.row_of(page);
            let (top, h) = (self.layout.row_top(r), self.layout.row_h(r));
            top - ((self.view_h - h) / 2.).max(0.)
        } else {
            top - self.layout.pad_y.min(self.layout.gap)
        }
    }

    pub fn go_to_page(&mut self, page: usize, glide: bool) {
        if self.layout.is_empty() {
            return;
        }
        let page = page.min(self.layout.len() - 1);
        if self.paged {
            let row = self.layout.row_of(page);
            let by = row as i32 - self.row as i32;
            if by != 0 {
                self.turn_page(by);
            }
            return;
        }
        let y = self.page_y(page);
        if glide {
            self.travel_to(y);
        } else {
            self.jump_to(y);
        }
    }

    /// Whether the view is moving fast (a fling, a zoom gesture): previews first
    pub fn fast(&self, now: Instant) -> bool {
        self.velocity.get(self.secs(now)).abs() > FLING || self.zoom_at.is_some_and(|t| now - t < ZOOM_SETTLE)
    }

    pub fn speed(&self, now: Instant) -> f64 {
        self.velocity.get(self.secs(now))
    }

    fn view_desc(&self, now: Instant) -> View {
        let (cw, _) = self.content_size();
        View {
            rect: Rect::new(self.sx, self.sy, self.view_w, self.view_h),
            content_w: cw,
            scale: self.scale,
            dir: self.dir,
            fast: self.fast(now),
            hurry: self.velocity.get(self.secs(now)).abs() > self.view_h * HURRY_VIEWS,
            zooming: self.zoom_at.is_some_and(|t| now - t < ZOOM_SETTLE),
            // The scrubber's page is wanted before the sidebar's
            thumbs: self.scrub.map(|p| (p, p + 1)).or(self.thumbs),
        }
    }

    // --- what we have ------------------------------------------------------------------------------

    /// Whether `k` needs no request now: it's here, on its way, given up on, or waiting out a
    /// failure's backoff
    fn have(&self, k: &Key, now: Instant) -> bool {
        if self.flying.contains_key(k) || self.failures.get(k).is_some_and(|f| f.given_up() || now < f.retry_at) {
            return true;
        }
        let rev = self.rev(k.page());
        let look = |p: &Pic| p.night == self.night && p.rev == rev;
        match *k {
            Key::Preview { page, .. } => self.previews.peek(&page).is_some_and(look),
            Key::Sharp { page, w, h } => self.sharp.peek(&page).is_some_and(|p| p.w == w && p.h == h && look(p)),
            Key::Tile { .. } => self.tiles.peek(k).is_some_and(look),
        }
    }

    fn any_picture(&self, page: usize) -> bool {
        self.previews.contains(&(page as u32)) || self.sharp.contains(&(page as u32))
    }

    /// Visible pages with nothing at all to show (should never happen once open)
    pub fn blank_pages(&self) -> usize {
        self.layout.visible(self.sy, self.sy + self.view_h).filter(|p| !self.any_picture(*p)).count()
    }

    /// Every visible page drawn at the current resolution
    pub fn all_sharp(&self) -> bool {
        if !self.opened {
            return false;
        }
        let planner = Planner::new(&self.layout, self.view_desc(Instant::now()), &self.cfg);
        planner.visible().all(|p| match planner.sharp(p) {
            Sharp::Full { w, h } => self.sharp.peek(&(p as u32)).is_some_and(|s| s.w == w && s.h == h && s.night == self.night && s.rev == self.rev(p as u32)),
            Sharp::Tiled { .. } => planner.tiles(p, 0.).iter().all(|k| self.tiles.peek(k).is_some_and(|t| t.night == self.night && t.rev == self.rev(p as u32)) || self.gave_up(k)),
        })
    }

    /// A request that failed too often to ask again (nothing more will come for it)
    fn gave_up(&self, k: &Key) -> bool {
        self.failures.get(k).is_some_and(|f| f.given_up())
    }

    fn failed(&mut self, k: Key) {
        let f = self.failures.entry(k).or_insert(Failure { count: 0, retry_at: Instant::now() });
        f.count = f.count.saturating_add(1);
        f.retry_at = Instant::now() + RETRY * 3u32.pow(u32::from(f.count.min(GIVE_UP)) - 1);
    }

    /// The topmost visible page is drawn at the current resolution (what "first page sharp"
    /// means in the open-time budgets)
    pub fn first_page_sharp(&self) -> bool {
        if !self.opened {
            return false;
        }
        let planner = Planner::new(&self.layout, self.view_desc(Instant::now()), &self.cfg);
        let Some(p) = planner.visible().next() else { return false };
        match planner.sharp(p) {
            Sharp::Full { w, h } => self.sharp.peek(&(p as u32)).is_some_and(|s| s.w == w && s.h == h && s.night == self.night && s.rev == self.rev(p as u32)),
            Sharp::Tiled { .. } => planner.tiles(p, 0.).iter().all(|k| self.tiles.peek(k).is_some_and(|t| t.night == self.night && t.rev == self.rev(p as u32)) || self.gave_up(k)),
        }
    }

    pub fn inflight(&self) -> usize {
        self.flights.len()
    }

    /// (count, MB, budget MB) per tier
    pub fn cache_stats(&self) -> [(usize, f64, f64); 3] {
        let mb = |b: usize| b as f64 / (1 << 20) as f64;
        [
            (self.previews.len(), mb(self.previews.bytes()), mb(self.previews.budget())),
            (self.sharp.len(), mb(self.sharp.bytes()), mb(self.sharp.budget())),
            (self.tiles.len(), mb(self.tiles.bytes()), mb(self.tiles.budget())),
        ]
    }

    // --- events -------------------------------------------------------------------------------------

    pub fn on_event(&mut self, ev: Event, engine: &mut Engine) {
        match ev {
            Event::Opened { worker, doc, pages, first, open_ms, title, editable } if doc == self.doc => {
                crate::trace(format_args!("worker {worker} opened ({open_ms:.1} ms in pdfium)"));
                self.editable = editable;
                if !title.is_empty() {
                    self.doc_title = Some(title.into());
                }
                if !self.opened {
                    self.open_with(pages as usize, first, engine);
                } else if self.sizes_sent && self.layout.known() < self.pages {
                    // A respawned worker: give it its share of the sizes again
                    if let Some(&(s, e)) = self.size_ranges.get(worker) {
                        engine.send(worker, &ToWorker::Sizes { doc, start: s, end: e });
                    }
                }
            }
            Event::OpenFailed { doc, error, message, .. } if doc == self.doc => {
                if !self.opened && self.error.is_none() {
                    self.error = Some((error, message));
                }
            }
            Event::Sizes { doc, start, sizes, .. } if doc == self.doc && self.opened => {
                let a = self.layout.anchor(self.sy);
                self.thumb_layout.set_sizes(start as usize, &sizes);
                if self.layout.set_sizes(start as usize, &sizes) {
                    if let Some(z) = self.fit_zoom() {
                        if self.mode == ZoomMode::FitWidth {
                            self.layout.zoom = z;
                        }
                    }
                    self.sy = self.layout.resolve(a);
                    self.clamp();
                }
            }
            Event::Rendered { id, bitmap, copy_ms, .. } => {
                let Some(f) = self.flights.remove(&id) else { return };
                self.flying.remove(&f.key);
                if self.hidden {
                    return;
                }
                let total = f.sent.elapsed().as_secs_f32() * 1000.;
                keep(&mut self.latency.copy, copy_ms);
                if f.rot != self.layout.rotation() {
                    return;
                }
                match Pic::new(bitmap, f.night).map(|p| Pic { rev: f.rev, ..p }) {
                    Some(pic) => {
                        self.failures.remove(&f.key);
                        self.insert(f.key, pic, total);
                    }
                    None => self.failed(f.key),
                }
            }
            Event::Failed { id, message, .. } => {
                if let Some(f) = self.flights.remove(&id) {
                    self.flying.remove(&f.key);
                    log::warn!("page {}: {message}", f.key.page() + 1);
                    self.failed(f.key);
                }
            }
            Event::Cancelled { id, .. } => {
                if let Some(f) = self.flights.remove(&id) {
                    self.flying.remove(&f.key);
                }
            }
            Event::Outline { doc, items, .. } if doc == self.doc => {
                self.outline = Some(Arc::new(items));
            }
            Event::Links { doc, page, links, .. } if doc == self.doc => {
                self.links.insert(page, Arc::new(links));
            }
            Event::Text { doc, page, text, .. } if doc == self.doc => {
                if text.clipped > 0 && !self.told_clipped {
                    self.told_clipped = true;
                    self.clipped = Some((page as usize, text.clipped));
                }
                self.index.put(page, Arc::from(text.text.as_str()));
                self.keep_text(page, text);
            }
            Event::PageString { doc, page, text, .. } if doc == self.doc => {
                self.index.put(page, text);
            }
            Event::Died { worker, .. } => {
                // Questions it hadn't answered are asked again
                self.outline_asked &= self.outline.is_some();
                let links = &self.links;
                self.links_asked.retain(|p| links.contains_key(p));
                let texts = &self.texts;
                self.text_asked.retain(|p| texts.contains_key(p));
                self.index.died(worker);
                // The request it was working on (the oldest still wanted) may be what killed it
                let mut mine: Vec<(ReqId, Instant, bool)> =
                    self.flights.iter().filter(|(_, f)| f.worker == worker).map(|(id, f)| (*id, f.sent, f.cancelled.is_some())).collect();
                mine.sort_by_key(|m| m.1);
                if let Some((id, _, false)) = mine.first() {
                    if let Some(k) = self.flights.get(id).map(|f| f.key) {
                        self.failed(k);
                    }
                }
                for (id, _, _) in mine {
                    if let Some(f) = self.flights.remove(&id) {
                        self.flying.remove(&f.key);
                    }
                }
            }
            _ => {}
        }
    }

    fn open_with(&mut self, pages: usize, first: (f32, f32), engine: &mut Engine) {
        log::info!("{}: {pages} pages", self.path.display());
        self.pages = pages;
        self.layout = Layout::new(pages, first);
        self.thumb_layout = Layout::new(pages, first);
        self.opened = true;
        self.times.opened_ms = Some(self.since_t0());
        self.layout.zoom = self.fit_zoom().unwrap_or(BASE_ZOOM);
        self.sx = 0.;
        self.sy = 0.;
        self.clamp();
        if let Some(r) = self.restore.take() {
            self.put_back(&r);
        }
        // The guessed first page is in flight as the sharp render the planner will want (if the
        // window came out as guessed; if not, pump cancels it like any unwanted request)
        if let Some(g) = self.guess.take() {
            let (w, h) = folio_engine::protocol::fit_first(first, g.view_w, self.layout.pad_x, g.scale);
            let key = Key::Sharp { page: 0, w, h };
            if (w as u64) * (h as u64) <= self.cfg.sharp_max_px && self.mode == ZoomMode::FitWidth {
                self.flights.insert(g.id, Flight { key, night: false, rot: 0, rev: 0, worker: g.worker, sent: Instant::now(), cancelled: None });
                self.flying.insert(key, g.id);
            } else {
                engine.cancel(g.worker, g.id);
            }
        }
        // Every worker sizes its share of the pages (page 0 is known), once the first renders
        // are on their way (see pump)
        let n = engine.workers() as u32;
        let total = pages as u32;
        self.size_ranges.clear();
        self.sizes_sent = false;
        if total > 1 {
            let per = (total - 1).div_ceil(n);
            for w in 0..n {
                let s = 1 + w * per;
                let e = (s + per).min(total);
                self.size_ranges.push((s.min(total), e));
            }
        }
    }

    fn send_sizes(&mut self, engine: &mut Engine) {
        self.sizes_sent = true;
        for (w, &(s, e)) in self.size_ranges.iter().enumerate() {
            if s < e {
                engine.send(w, &ToWorker::Sizes { doc: self.doc, start: s, end: e });
            }
        }
    }

    fn insert(&mut self, key: Key, pic: Pic, ms: f32) {
        let bytes = pic.bytes();
        let center = self.current_page() as f64;
        match key {
            Key::Preview { page, .. } => {
                crate::trace(format_args!("preview page {} arrived ({ms:.1} ms after asking)", page + 1));
                keep(&mut self.latency.preview, ms);
                if self.times.first_preview_ms.is_none() {
                    self.times.first_preview_ms = Some(self.since_t0());
                }
                if let Some(old) = self.previews.insert(page, pic, bytes) {
                    self.drops.push(old.img);
                }
                let thumbs = self.thumbs.map_or(0..0, |(s, e)| s as u32..e as u32);
                let gone = self.previews.evict(|p| if thumbs.contains(p) { 0. } else { (*p as f64 - center).abs() });
                self.drops.extend(gone.into_iter().map(|p| p.img));
            }
            Key::Sharp { page, .. } => {
                crate::trace(format_args!("sharp page {} arrived ({ms:.1} ms after asking)", page + 1));
                keep(&mut self.latency.sharp, ms);
                let mut pic = pic;
                // Over a preview on screen: fade in; over an older sharp picture: at once
                pic.fade = self.sharp.peek(&page).is_none() && self.previews.peek(&page).is_some();
                if let Some(old) = self.sharp.insert(page, pic, bytes) {
                    self.drops.push(old.img);
                }
                let gone = self.sharp.evict(|p| (*p as f64 - center).abs());
                self.drops.extend(gone.into_iter().map(|p| p.img));
            }
            Key::Tile { page, page_w, .. } => {
                keep(&mut self.latency.tile, ms);
                let mut pic = pic;
                pic.fade = true;
                self.tiles.insert(key, pic, bytes);
                let current = match sharp_for(&self.layout, page as usize, self.scale, &self.cfg) {
                    Sharp::Tiled { page: (w, _), .. } => w,
                    _ => 0,
                };
                // Tiles of another zoom go first, then the farthest pages
                let gone = self.tiles.evict(|k| {
                    let stale = if let Key::Tile { page_w, .. } = k { *page_w != current } else { true };
                    (k.page() as f64 - center).abs() + if stale { 1e6 } else { 0. }
                });
                self.drops.extend(gone.into_iter().map(|p| p.img));
                let _ = page_w;
            }
        }
    }

    /// When a request in flight is overdue: a cancelled one not back within the grace, or any
    /// one past the render limit
    fn deadline(f: &Flight) -> Instant {
        f.cancelled.map_or(f.sent + RENDER_LIMIT, |c| c + CANCEL_GRACE)
    }

    /// Kill the workers holding overdue requests (their deaths restart them, and the requests
    /// are asked for again). Runs on every pump, and from the app's wake timer while idle.
    pub fn watchdog(&mut self, now: Instant, engine: &mut Engine) -> usize {
        let mut stuck: Vec<usize> = Vec::new();
        for f in self.flights.values() {
            if now >= Self::deadline(f) && !stuck.contains(&f.worker) && engine.life(f.worker) > 0 {
                stuck.push(f.worker);
            }
        }
        for &w in &stuck {
            engine.kill(w);
            // So it isn't killed again before its death is reported
            for f in self.flights.values_mut().filter(|f| f.worker == w) {
                f.sent = now;
                f.cancelled = None;
            }
        }
        stuck.len()
    }

    /// The next moment the plan can change with no input and no worker event: a fling stops
    /// counting as one (sharp pages and tiles are due), a zoom gesture settles, a failed
    /// request's backoff ends, or a request in flight becomes overdue. The app pumps then.
    pub fn next_wake(&self, now: Instant) -> Option<Instant> {
        if !self.opened {
            return None;
        }
        if self.hidden {
            // Only what it had asked for, until it's back
            return self.flights.values().map(Self::deadline).min().map(|t| (t + Duration::from_millis(1)).max(now + Duration::from_millis(4)));
        }
        let tick = Duration::from_millis(1);
        let mut at: Option<Instant> = None;
        let mut soon = |t: Instant| at = Some(at.map_or(t, |a: Instant| a.min(t)));
        if self.velocity.get(self.secs(now)).abs() > FLING {
            if let Some(q) = self.velocity.quiet_at() {
                soon(self.epoch + Duration::from_secs_f64(q) + tick);
            }
        }
        if let Some(z) = self.zoom_at.map(|z| z + ZOOM_SETTLE).filter(|t| *t > now) {
            soon(z + tick);
        }
        for f in self.failures.values().filter(|f| !f.given_up() && f.retry_at > now) {
            soon(f.retry_at + tick);
        }
        for f in self.flights.values() {
            soon(Self::deadline(f) + tick);
        }
        // Never sooner than a few ms (a deadline already past is handled by this pump)
        at.map(|t| t.max(now + Duration::from_millis(4)))
    }

    /// Cancel what's no longer wanted, kill stuck workers, and send new requests
    pub fn pump(&mut self, engine: &mut Engine) {
        let now = Instant::now();
        if self.hidden {
            self.watchdog(now, engine);
            // (Ask reads the pages around a question even if its tab was left meanwhile)
            for p in std::mem::take(&mut self.text_wanted) {
                self.ask_text(p, engine);
            }
            return;
        }
        if !self.opened || !self.sized {
            return;
        }
        let planner = Planner::new(&self.layout, self.view_desc(now), &self.cfg);
        let rot = self.layout.rotation();
        for (id, f) in self.flights.iter_mut() {
            if f.cancelled.is_none() && (!planner.wants(&f.key) || f.rot != rot) {
                engine.cancel(f.worker, *id);
                f.cancelled = Some(now);
                self.cancels += 1;
            }
        }
        drop(planner);
        self.watchdog(now, engine);
        let planner = Planner::new(&self.layout, self.view_desc(now), &self.cfg);
        // Previews outside the window go when the reader has moved on
        let center = planner.center();
        if center.abs_diff(self.last_center) > 8 {
            self.last_center = center;
            let gone = self.previews.retain(|p| planner.keeps_preview(*p as usize));
            self.drops.extend(gone.into_iter().map(|p| p.img));
        }
        let cap = engine.capacity(self.doc);
        let plan = planner.plan(cap, |k| self.have(k, now), |p| self.any_picture(p));
        for key in plan {
            let Some(&w) = engine.free_workers(self.doc).first() else { break };
            let mut spec = key.spec(self.cfg.tile);
            spec.night = self.night;
            spec.rotation = self.layout.rotation();
            if let Some(id) = engine.render(w, self.doc, spec) {
                if self.requests < 6 {
                    crate::trace(format_args!("asked worker {w} for {key:?}"));
                }
                self.requests += 1;
                self.flights.insert(id, Flight { key, night: self.night, rot: self.layout.rotation(), rev: self.rev(key.page()), worker: w, sent: now, cancelled: None });
                self.flying.insert(key, id);
            }
        }
        if !self.sizes_sent {
            self.send_sizes(engine);
        }
        self.ask(now, engine);
    }

    /// The outline once, and the links of the pages in view (not during a fling: it would ask
    /// for hundreds of pages no one stops on)
    fn ask(&mut self, now: Instant, engine: &mut Engine) {
        // The first page comes first: neither waits long for it, and a long outline read
        // (seconds on a book with thousands of entries) mustn't hold a worker it could use
        if self.times.first_sharp_ms.is_none() && now.saturating_duration_since(self.t0) < ASK_AFTER {
            return;
        }
        let Some(w) = engine.any_open_worker(self.doc) else { return };
        if !self.outline_asked && engine.send(w, &ToWorker::Outline { doc: self.doc }) {
            self.outline_asked = true;
        }
        // The index keeps reading during a fling: a worker reads a page only when it has
        // nothing to render
        if self.index.is_started() && !self.index.is_complete() {
            for (wk, start, end) in self.index.next(&engine.open_workers(self.doc)) {
                engine.send(wk, &ToWorker::Index { doc: self.doc, start, end });
            }
        }
        for p in std::mem::take(&mut self.text_wanted) {
            self.ask_text(p, engine);
        }
        if self.fast(now) {
            return;
        }
        for p in self.layout.visible(self.sy, self.sy + self.view_h) {
            let p = p as u32;
            if !self.links_asked.contains(&p) && engine.send(w, &ToWorker::Links { doc: self.doc, page: p }) {
                self.links_asked.insert(p);
            }
            self.ask_text(p, engine);
        }
    }

    fn ask_text(&mut self, p: u32, engine: &mut Engine) {
        if (p as usize) < self.pages && !self.text_asked.contains(&p) {
            if let Some(w) = engine.any_open_worker(self.doc) {
                if engine.send(w, &ToWorker::Text { doc: self.doc, page: p }) {
                    self.text_asked.insert(p);
                }
            }
        }
    }

    /// Keep a page's text, letting go of the oldest not in view
    fn keep_text(&mut self, page: u32, text: Arc<PageText>) {
        if self.texts.insert(page, text).is_none() {
            self.text_order.push_back(page);
        }
        if self.texts.len() > TEXTS_KEPT {
            let visible = self.layout.visible(self.sy, self.sy + self.view_h);
            if let Some(pos) = self.text_order.iter().position(|p| !visible.contains(&(*p as usize))) {
                let old = self.text_order.remove(pos).unwrap();
                self.texts.remove(&old);
                self.text_asked.remove(&old);
            }
        }
    }

    /// A page's text with its characters' boxes, if it's here
    pub fn text(&self, page: usize) -> Option<&Arc<PageText>> {
        self.texts.get(&(page as u32))
    }

    /// Ask for a page's text (it may not be in view)
    pub fn want_text(&mut self, page: usize) {
        let p = page as u32;
        if !self.texts.contains_key(&p) && !self.text_asked.contains(&p) && !self.text_wanted.contains(&p) {
            self.text_wanted.push(p);
        }
    }

    /// Where a point of the canvas falls: the page under it (or nearest), and the point in that
    /// page's own points, clamped to the page
    pub fn point_on_page(&self, x: f64, y: f64) -> Option<(usize, f32, f32)> {
        if !self.opened || self.layout.is_empty() {
            return None;
        }
        let (cw, _) = self.content_size();
        let (cx, cy) = (x + self.sx, y + self.sy);
        let page = self.page_under(cx, cy);
        let r = self.layout.page_rect(page, cw);
        let (fx, fy) = (((cx - r.x) / r.w).clamp(0., 1.), ((cy - r.y) / r.h).clamp(-0.02, 1.02));
        let (fx, fy) = folio_core::layout::unturn(fx, fy, self.layout.rotation());
        let t = self.texts.get(&(page as u32));
        let (pw, ph) = t.map_or((1., 1.), |t| (t.w, t.h));
        Some((page, fx as f32 * pw, fy as f32 * ph))
    }

    /// The page under a point of the content (or nearest it, in the row holding it)
    fn page_under(&self, cx: f64, cy: f64) -> usize {
        let (cw, _) = self.content_size();
        let row = self.layout.row_pages(self.layout.row_of(self.layout.page_at(cy)));
        row.min_by(|&a, &b| {
            let d = |p: usize| {
                let r = self.layout.page_rect(p, cw);
                (r.x - cx).max(cx - r.right()).max(0.)
            };
            d(a).total_cmp(&d(b))
        })
        .unwrap_or(0)
    }

    /// A rect given as fractions of the page as the PDF has it, on the canvas (turned with the
    /// view)
    pub fn frac_on_canvas(&self, page: usize, f: [f32; 4]) -> Rect {
        let r = self.page_on_canvas(page);
        let t = folio_core::layout::turn(f, self.layout.rotation());
        Rect::new(r.x + f64::from(t[0]) * r.w, r.y + f64::from(t[1]) * r.h, f64::from(t[2] - t[0]) * r.w, f64::from(t[3] - t[1]) * r.h)
    }

    /// A page's rect on the canvas
    pub fn page_on_canvas(&self, page: usize) -> Rect {
        let (cw, _) = self.content_size();
        let r = self.layout.page_rect(page, cw);
        Rect { x: r.x - self.sx, y: r.y - self.sy, w: r.w, h: r.h }
    }

    /// Page `p`'s box on the canvas (logical px: x, y, w, h)
    pub fn page_box(&self, p: usize) -> (f64, f64, f64, f64) {
        let (cw, _) = self.content_size();
        let r = self.layout.page_rect(p, cw);
        (r.x - self.sx, r.y - self.sy, r.w, r.h)
    }

    /// Page `p`'s size in points with its own rotation, not the view's (what the edits are
    /// measured against)
    pub fn page_pt(&self, p: usize) -> (f32, f32) {
        let (w, h) = self.layout.size_pt(p);
        if self.layout.rotation() % 2 == 1 { (h as f32, w as f32) } else { (w as f32, h as f32) }
    }

    /// The pages in view
    pub fn visible_pages(&self) -> std::ops::Range<usize> {
        if self.paged {
            return self.layout.row_pages(self.row);
        }
        self.layout.visible(self.sy, self.sy + self.view_h)
    }

    /// Start reading every page's text for find
    pub fn start_index(&mut self) {
        if self.opened {
            self.index.start(self.pages, self.current_page());
        }
    }

    // --- navigation -------------------------------------------------------------------------------

    /// Where the reader is: the view's top, as a page and a fraction of it
    pub fn anchor(&self) -> Anchor {
        self.layout.anchor(self.sy)
    }

    /// What to remember of this document (`panel`: the side panel the app has open)
    pub fn state(&self, panel: Option<String>) -> DocState {
        let a = self.anchor();
        let mode = match self.mode {
            ZoomMode::FitWidth => "width",
            ZoomMode::FitPage => "page",
            ZoomMode::Free => "free",
        };
        DocState { page: a.page as u32, frac: a.frac, sx: self.sx, mode: mode.into(), zoom: self.layout.zoom, panel, view: self.view_name() }
    }

    /// The reading mode, as remembered (`DocState::view`)
    pub fn view_name(&self) -> String {
        if !self.paged && self.layout.spread() == Spread::Single && self.layout.rotation() == 0 {
            return String::new();
        }
        format!("{} {} {}", if self.paged { "paged" } else { "continuous" }, self.layout.spread().name(), self.layout.rotation())
    }

    /// Take up a remembered reading mode (before the place is put back)
    fn take_view(&mut self, view: &str) {
        let mut parts = view.split_whitespace();
        let paged = parts.next() == Some("paged");
        let spread = parts.next().and_then(Spread::parse).unwrap_or_default();
        let rotation = parts.next().and_then(|r| r.parse::<u8>().ok()).unwrap_or(0) % 4;
        self.layout.arrange(spread, rotation);
        self.thumb_layout.arrange(Spread::Single, rotation);
        self.paged = paged;
    }

    /// A page's edits changed (they're at revision `rev`): its pictures are asked for again,
    /// and shown until the new ones come
    pub fn set_rev(&mut self, page: u32, rev: u32, engine: &mut Engine) {
        if self.rev(page) != rev {
            self.revs.insert(page, rev);
            self.pump(engine);
        }
    }

    pub fn rev(&self, page: u32) -> u32 {
        self.revs.get(&page).copied().unwrap_or(0)
    }

    /// Whether what's drawn of a page shows its current edits (else the app draws what changed
    /// over it until it does)
    pub fn fresh(&self, page: usize) -> bool {
        let p = page as u32;
        let rev = self.rev(p);
        if rev == 0 {
            return true;
        }
        let base = match (self.sharp.peek(&p), self.previews.peek(&p)) {
            (Some(s), _) => s.rev == rev,
            (None, Some(pv)) => pv.rev == rev,
            (None, None) => true,
        };
        // The current zoom's tiles (older ones are under them, and never asked for again)
        let tiles = match sharp_for(&self.layout, page, self.scale, &self.cfg) {
            Sharp::Tiled { page: (tw, _), .. } => self.tiles.iter().all(|(k, t)| !matches!(k, Key::Tile { page: kp, page_w, .. } if *kp == p && *page_w == tw) || t.rev == rev),
            _ => true,
        };
        base && tiles
    }

    /// Night mode's look on or off: what's on screen stays until pictures in the new look come
    pub fn set_night(&mut self, on: bool, engine: &mut Engine) {
        if self.night != on {
            self.night = on;
            self.pump(engine);
        }
    }

    /// Lay the pages out as `spread`, turned `rotation` quarter turns, keeping the reader's
    /// place. A new turn throws the pictures away (they are the wrong shape): previews of the
    /// pages in view come back within a frame or two.
    pub fn arrange(&mut self, spread: Spread, rotation: u8, engine: &mut Engine) {
        let rotation = rotation % 4;
        if spread == self.layout.spread() && rotation == self.layout.rotation() {
            return;
        }
        let turned = rotation != self.layout.rotation();
        let page = self.current_page();
        let a = self.layout.anchor(self.sy);
        self.layout.arrange(spread, rotation);
        self.thumb_layout.arrange(Spread::Single, rotation);
        if turned {
            let mut gone: Vec<Pic> = Vec::new();
            gone.extend(self.previews.retain(|_| false));
            gone.extend(self.sharp.retain(|_| false));
            gone.extend(self.tiles.retain(|_| false));
            self.drops.extend(gone.into_iter().map(|p| p.img));
            self.last_center = usize::MAX / 2;
        }
        if let Some(z) = self.fit_zoom() {
            self.layout.zoom = z;
        }
        self.row = self.layout.row_of(page);
        self.sy = if self.paged {
            self.row_span().0
        } else if self.mode == ZoomMode::FitPage {
            self.page_y(page)
        } else {
            self.layout.resolve(a)
        };
        self.clamp();
        self.moved();
        self.pump(engine);
    }

    /// Put the reader back at a remembered place (the document has just opened), now or once
    /// the page sizes are known. The store answers on its own time, so a view the reader has
    /// already moved stays where it is. True if the place was (or will be) put back.
    pub fn restore_place(&mut self, r: DocState) -> bool {
        if !self.opened {
            self.restore = Some(r);
            return true;
        }
        let untouched = self.sy == 0. && self.sx == 0. && self.mode == ZoomMode::FitWidth && !self.history.can_go_back();
        if untouched {
            self.put_back(&r);
            self.moved_at = Instant::now();
        }
        untouched
    }

    pub(crate) fn put_back(&mut self, r: &DocState) {
        self.take_view(&r.view);
        let page = (r.page as usize).min(self.pages.saturating_sub(1));
        self.mode = match r.mode.as_str() {
            "page" => ZoomMode::FitPage,
            "free" => ZoomMode::Free,
            _ => ZoomMode::FitWidth,
        };
        self.layout.zoom = match self.mode {
            ZoomMode::FitWidth => self.layout.fit_width(self.view_w).min(FIT_WIDTH_CAP),
            ZoomMode::FitPage => self.layout.fit_page(page, self.view_w, self.view_h),
            ZoomMode::Free => r.zoom.clamp(MIN_ZOOM, MAX_ZOOM),
        };
        self.row = self.layout.row_of(page);
        if self.mode == ZoomMode::FitPage {
            self.sy = self.page_y(page);
        } else {
            self.sy = self.layout.resolve(Anchor { page, frac: r.frac.clamp(-1., 2.) });
            self.sx = r.sx;
        }
        self.clamp();
    }

    /// The top of the view for a destination: its point a little below the top, or the page
    pub fn dest_y(&self, d: Dest) -> f64 {
        let page = (d.page as usize).min(self.layout.len().saturating_sub(1));
        match d.y {
            Some(y) if self.mode != ZoomMode::FitPage => {
                let (_, h) = self.layout.size_pt(page);
                self.layout.page_top(page) + f64::from(y.clamp(0., 1.)) * h * self.layout.zoom - self.layout.gap
            }
            _ => self.page_y(page),
        }
    }

    /// Jump to `y`, remembering where the reader was (a link, an outline entry, a thumbnail)
    pub fn jump_remembering(&mut self, y: f64) {
        if self.layout.is_empty() {
            return;
        }
        let to = self.layout.anchor(y.clamp(0., self.max_y()));
        self.history.jump(self.anchor(), to);
        self.travel_to(y);
    }

    pub fn go_to_dest(&mut self, d: Dest) {
        let y = self.dest_y(d);
        self.jump_remembering(y);
    }

    pub fn go_to_page_remembering(&mut self, page: usize) {
        if self.layout.is_empty() {
            return;
        }
        let y = self.page_y(page.min(self.layout.len() - 1));
        self.jump_remembering(y);
    }

    /// ⌘[ (`back`) or ⌘]; false if there's nowhere to go
    pub fn go_back(&mut self, back: bool) -> bool {
        let here = self.anchor();
        let to = if back { self.history.back(here) } else { self.history.forward(here) };
        let Some(to) = to else { return false };
        let y = self.layout.resolve(to);
        self.travel_to(y);
        true
    }

    /// The link under a point of the canvas (logical px from its top-left), if any
    pub fn link_at(&self, x: f64, y: f64) -> Option<(usize, Link)> {
        if !self.opened || self.layout.is_empty() {
            return None;
        }
        let (cw, _) = self.content_size();
        let (cx, cy) = (x + self.sx, y + self.sy);
        let page = self.page_under(cx, cy);
        let r = self.layout.page_rect(page, cw);
        if cx < r.x || cx > r.x + r.w || cy < r.y || cy > r.y + r.h {
            return None;
        }
        let (fx, fy) = folio_core::layout::unturn((cx - r.x) / r.w, (cy - r.y) / r.h, self.layout.rotation());
        let (fx, fy) = (fx as f32, fy as f32);
        let links = self.links.get(&(page as u32))?;
        // The smallest link containing the point (links can nest)
        links
            .iter()
            .filter(|l| fx >= l.rect[0] && fx <= l.rect[2] && fy >= l.rect[1] && fy <= l.rect[3])
            .min_by(|a, b| {
                let area = |l: &Link| (l.rect[2] - l.rect[0]) * (l.rect[3] - l.rect[1]);
                area(a).total_cmp(&area(b))
            })
            .map(|l| (page, l.clone()))
    }

    /// The `n`th link among the pages in view and where its middle is on the canvas (dev steps)
    pub fn nth_visible_link(&self, n: usize) -> Option<(usize, Link, (f64, f64))> {
        let mut i = 0;
        for p in self.layout.visible(self.sy, self.sy + self.view_h) {
            for l in self.links.get(&(p as u32)).map(|l| l.as_slice()).unwrap_or(&[]) {
                let r = self.frac_on_canvas(p, l.rect);
                let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
                if (0. ..self.view_h).contains(&y) {
                    if i == n {
                        return Some((p, l.clone(), (x, y)));
                    }
                    i += 1;
                }
            }
        }
        None
    }

    /// The first link to a page among the pages in view (dev steps), and how many links they
    /// have in all
    pub fn visible_links(&self) -> (Option<Link>, usize) {
        let mut n = 0;
        let mut first = None;
        for p in self.layout.visible(self.sy, self.sy + self.view_h) {
            if let Some(ls) = self.links.get(&(p as u32)) {
                n += ls.len();
                if first.is_none() {
                    first = ls.iter().find(|l| matches!(l.target, folio_engine::LinkTarget::Page(_))).cloned();
                }
            }
        }
        (first, n)
    }

    /// The outline entry the reader is in: the one starting nearest above a third of the way down
    /// the view
    pub fn current_section(&self) -> Option<usize> {
        let items = self.outline.as_ref()?;
        let mid = self.layout.anchor(self.sy + self.view_h / 3.);
        let here = mid.page as f64 + mid.frac;
        // The latest start at or above (an outline needn't be in page order); of equal ones, the
        // deepest (it comes later)
        let mut best: Option<(usize, f64)> = None;
        for (i, it) in items.iter().enumerate() {
            let Some(d) = it.dest else { continue };
            let at = d.page as f64 + d.y.map_or(0., f64::from);
            if at <= here + 1e-6 && best.is_none_or(|(_, b)| at >= b) {
                best = Some((i, at));
            }
        }
        best.map(|(i, _)| i)
    }

    /// The preview of a page, if there is one (thumbnails)
    pub fn preview(&self, page: usize) -> Option<&Pic> {
        self.previews.peek(&(page as u32))
    }

    /// The sharp render of a page, if there is one
    pub fn sharp_pic(&self, page: usize) -> Option<&Pic> {
        self.sharp.peek(&(page as u32))
    }

    /// The scroll has settled and everything visible is sharp: how long that took
    pub fn note_settled(&mut self) {
        if self.settling && !self.animating() && self.all_sharp() {
            self.settling = false;
            let ms = self.moved_at.elapsed().as_secs_f32() * 1000.;
            if ms < 5000. {
                keep(&mut self.latency.settle, ms);
            }
        }
    }

    /// Everything goes (the document is closing): textures to release
    pub fn release_all(&mut self) {
        let mut all: Vec<Arc<RenderImage>> = Vec::new();
        all.extend(self.previews.drain().into_iter().map(|p| p.img));
        all.extend(self.sharp.drain().into_iter().map(|p| p.img));
        all.extend(self.tiles.drain().into_iter().map(|p| p.img));
        self.drops.extend(all);
    }

    // --- drawing ------------------------------------------------------------------------------------

    /// What to draw this frame, relative to the canvas's top-left
    pub fn draw_list(&self) -> Vec<PageDraw> {
        if !self.opened {
            return Vec::new();
        }
        let s = self.scale;
        let (cw, _) = self.content_size();
        let mut out = Vec::new();
        // A page turn slides the new page in from the side it came from
        let slide = self.turned.map_or(0., |(t, dir)| {
            let k = (t.elapsed().as_secs_f64() / TURN.as_secs_f64()).min(1.);
            (1. - k).powi(3) * 48. * f64::from(dir)
        });
        for p in self.visible_pages() {
            let r = self.layout.page_rect(p, cw);
            let (pw, ph) = self.layout.page_px(p, s);
            // Device-aligned origin, device-exact size: a sharp render maps 1:1 onto pixels
            let x = ((r.x - self.sx + slide) * s).round();
            let y = ((r.y - self.sy) * s).round();
            let dev = |x: f64, y: f64, w: f64, h: f64| -> Bounds<Pixels> {
                Bounds { origin: point(px((x / s) as f32), px((y / s) as f32)), size: size(px((w / s) as f32), px((h / s) as f32)) }
            };
            let rect = dev(x, y, pw as f64, ph as f64);
            let now = Instant::now();
            let sharp = self.sharp.peek(&(p as u32));
            let preview = self.previews.peek(&(p as u32));
            let (base, fade) = match (sharp, preview) {
                (Some(sp), Some(pv)) if sp.shown(now) < 1. => (Some(pv.img.clone()), Some((sp.img.clone(), sp.shown(now)))),
                (Some(sp), _) => (Some(sp.img.clone()), None),
                (None, pv) => (pv.map(|pic| pic.img.clone()), None),
            };
            let mut tiles = Vec::new();
            if let Sharp::Tiled { page: (tw, _), .. } = sharp_for(&self.layout, p, s, &self.cfg) {
                let t = self.cfg.tile as f64;
                // Older zooms' tiles first (stretched), the current zoom's on top
                let mut mine: Vec<(&Key, &Pic)> = self.tiles.iter().filter(|(k, _)| k.page() == p as u32).collect();
                mine.sort_by_key(|(k, _)| matches!(k, Key::Tile { page_w, .. } if *page_w == tw));
                for (k, pic) in mine {
                    let Key::Tile { page_w, col, row, .. } = *k else { continue };
                    let k = pw as f64 / page_w as f64;
                    let (tx, ty) = (x + col as f64 * t * k, y + row as f64 * t * k);
                    let b = if page_w == tw {
                        dev(tx, ty, pic.w as f64, pic.h as f64)
                    } else {
                        dev(tx, ty, pic.w as f64 * k, pic.h as f64 * k)
                    };
                    tiles.push((b, pic.img.clone(), pic.shown(now)));
                }
            }
            let broken = base.is_none()
                && self.failures.iter().any(|(k, f)| f.given_up() && k.page() == p as u32 && k.tier() == Tier::Preview);
            out.push(PageDraw { page: p, rect, base, fade, tiles, broken });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_viewer() -> Viewer {
        let mut v = Viewer::new(1, PathBuf::from("/x.pdf"), Instant::now());
        v.opened = true;
        v.pages = 50;
        v.layout = Layout::new(50, (612., 792.));
        v.set_viewport(960., 1000., 1.);
        v
    }

    /// Let zooms and glides run to their end
    fn settle(v: &mut Viewer) {
        let mut now = Instant::now();
        for _ in 0..2000 {
            if !v.animating() {
                return;
            }
            now += Duration::from_millis(16);
            v.step(now);
        }
        panic!("still moving");
    }

    #[test]
    fn a_fling_wakes_the_planner_when_it_stops_counting_as_one() {
        let mut v = open_viewer();
        let now = Instant::now();
        assert_eq!(v.next_wake(now), None, "nothing to wait for");
        // A fast scroll: 200 px per 5 ms
        for i in 0..10 {
            v.velocity.push(v.secs(now) - 0.05 + i as f64 * 0.005, i as f64 * 200.);
        }
        assert!(v.fast(now));
        let wake = v.next_wake(now).expect("a wake-up once the fling is over");
        assert!(wake > now && wake < now + Duration::from_millis(120), "{:?}", wake - now);
        assert!(!v.fast(wake), "at the wake-up the planner asks for sharp pages and tiles");
    }

    #[test]
    fn a_zoom_gesture_wakes_the_planner_when_it_settles() {
        let mut v = open_viewer();
        let now = Instant::now();
        v.zoom_by(1.5, 100., 100.);
        let wake = v.next_wake(now).expect("a wake-up when the gesture settles");
        assert!(wake >= now + ZOOM_SETTLE && wake < now + ZOOM_SETTLE + Duration::from_millis(20));
        assert!(!v.view_desc(wake).zooming);
        v.zoom_ended();
        assert_eq!(v.next_wake(now), None);
    }

    #[test]
    fn the_watchdog_is_due_when_a_request_is_overdue_with_nothing_else_happening() {
        let mut v = open_viewer();
        let now = Instant::now();
        let key = Key::Preview { page: 3, w: 192, h: 248 };
        v.flights.insert(7, Flight { key, night: false, rot: 0, rev: 0, worker: 0, sent: now, cancelled: None });
        let wake = v.next_wake(now).unwrap();
        assert!(wake >= now + RENDER_LIMIT, "a running render gets the render limit");
        // Cancelled and not back: due after the grace
        v.flights.get_mut(&7).unwrap().cancelled = Some(now);
        let wake = v.next_wake(now).unwrap();
        assert!(wake >= now + CANCEL_GRACE && wake < now + CANCEL_GRACE + Duration::from_millis(10));
        // Long overdue: as soon as can be
        v.flights.get_mut(&7).unwrap().cancelled = Some(now - Duration::from_secs(5));
        assert!(v.next_wake(now).unwrap() <= now + Duration::from_millis(5));
    }

    #[test]
    fn a_failed_request_is_retried_with_backoff_then_given_up() {
        let mut v = open_viewer();
        let key = Key::Tile { page: 0, page_w: 4096, page_h: 5300, col: 1, row: 2 };
        let t0 = Instant::now();
        assert!(!v.have(&key, t0));
        v.failed(key);
        assert!(v.have(&key, Instant::now()), "waits out the backoff");
        assert!(!v.have(&key, Instant::now() + RETRY + Duration::from_millis(5)), "then asks again");
        let wake = v.next_wake(Instant::now()).unwrap();
        assert!(wake <= Instant::now() + RETRY + Duration::from_millis(5), "and wakes up to do it");
        v.failed(key);
        assert!(v.have(&key, Instant::now() + RETRY * 2), "the second wait is longer");
        assert!(!v.have(&key, Instant::now() + RETRY * 3 + Duration::from_millis(5)));
        assert!(!v.gave_up(&key));
        v.failed(key);
        assert!(v.gave_up(&key));
        assert!(v.have(&key, Instant::now() + Duration::from_secs(3600)), "given up for good");
    }

    #[test]
    fn going_to_a_page_shows_none_of_the_page_before() {
        let mut v = open_viewer();
        v.layout.zoom = 1.;
        for p in [1, 7, 30] {
            v.go_to_page(p, false);
            let prev_bottom = v.layout.page_top(p - 1) + v.layout.size_pt(p - 1).1 * v.layout.zoom;
            assert!(v.sy >= prev_bottom, "page {p}: view top {} above the previous page's bottom {prev_bottom}", v.sy);
            assert!(v.sy < v.layout.page_top(p), "and the page's top edge shows");
        }
    }

    /// An animated zoom ends exactly where the jump would have: same zoom, same place
    #[test]
    fn an_animated_zoom_ends_where_the_jump_would() {
        let mut a = open_viewer();
        let mut b = open_viewer();
        for v in [&mut a, &mut b] {
            v.jump_to(v.layout.page_top(12) + 300.);
        }
        a.animate_zoom(2.4, 300., 420., ZoomMode::Free, |_| {});
        assert!(a.animating(), "it moves");
        settle(&mut a);
        b.zoom_to(2.4, 300., 420., ZoomMode::Free);
        assert!((a.layout.zoom - b.layout.zoom).abs() < 1e-9);
        assert!((a.sx - b.sx).abs() < 0.5 && (a.sy - b.sy).abs() < 0.5, "{:?} vs {:?}", (a.sx, a.sy), (b.sx, b.sy));
    }

    /// Single page: the view keeps to one page; reading on past its end turns to the next,
    /// landing on its top, and back lands on the previous page's end
    #[test]
    fn single_page_reading_turns_pages_at_their_ends() {
        let mut v = open_viewer();
        v.zoom_to(2.0, 0., 0., ZoomMode::Free);
        v.go_to_page(4, false);
        v.set_paged(true);
        assert_eq!(v.current_page(), 4);
        let (lo, hi) = v.row_span();
        assert!(hi > lo, "a page taller than the view scrolls within itself");
        // Scrolling within the page doesn't leave it
        v.glide_by(200.);
        settle(&mut v);
        assert_eq!(v.current_page(), 4);
        assert!(v.visible_pages().all(|p| p == 4), "no neighbour shows: {:?}", v.visible_pages());
        // At its end, one more step turns the page
        v.jump_to(hi);
        v.glide_by(80.);
        assert_eq!(v.current_page(), 5);
        assert!((v.sy - v.row_span().0).abs() < 0.5, "forward lands on the top");
        assert!(v.turn_page(-1));
        assert_eq!(v.current_page(), 4);
        assert!((v.sy - v.row_span().1).abs() < 0.5, "back lands on the end");
        // Not past either end of the document
        v.go_to_page(49, false);
        assert!(!v.turn_page(1));
        v.set_paged(false);
        assert_eq!(v.current_page(), 49, "the place survives going back to continuous");
    }

    #[test]
    fn fit_page_centres_the_page_and_hides_its_neighbours() {
        let mut v = open_viewer();
        v.set_mode(ZoomMode::FitPage);
        settle(&mut v);
        v.go_to_page(10, false);
        let top = v.layout.page_top(10) - v.sy;
        let h = v.layout.size_pt(10).1 * v.layout.zoom;
        let below = v.view_h - (top + h);
        assert!((top - below).abs() < 1., "centred: {top} above, {below} below");
        assert!(top <= v.layout.gap + 0.5, "no part of the page above shows");
        assert!(below <= v.layout.gap + 0.5, "nor of the page below");
    }

    #[test]
    fn a_remembered_place_comes_back_with_its_zoom() {
        let mut v = open_viewer();
        v.zoom_to(2.0, 0., 0., ZoomMode::Free);
        v.jump_to(v.layout.page_top(30) + 0.4 * 792. * 2.0);
        v.sx = 40.;
        let st = v.state(Some("outline".into()));
        assert_eq!((st.page, st.mode.as_str(), st.panel.as_deref()), (30, "free", Some("outline")));
        let mut w = open_viewer();
        w.put_back(&st);
        assert_eq!(w.mode, ZoomMode::Free);
        assert!((w.layout.zoom - 2.0).abs() < 1e-9);
        assert!((w.sy - v.sy).abs() < 0.5 && (w.sx - 40.).abs() < 0.5);
        // A fit mode is refitted to this window, and a page past the end is the last page
        let st = DocState { page: 400, frac: 0., sx: 0., mode: "page".into(), zoom: 9., panel: None, view: String::new() };
        let mut w = open_viewer();
        w.put_back(&st);
        assert_eq!(w.mode, ZoomMode::FitPage);
        assert_eq!(w.current_page(), 49);
    }

    #[test]
    fn back_and_forward_return_through_the_jumps() {
        let mut v = open_viewer();
        v.go_to_page(2, false);
        let start = v.anchor().page;
        v.go_to_page_remembering(40);
        settle(&mut v);
        assert_eq!(v.current_page(), 40);
        v.go_to_dest(Dest { page: 20, y: Some(0.5) });
        settle(&mut v);
        let at = v.anchor();
        assert_eq!(at.page, 20);
        // The destination's point is a gap below the view's top
        assert!((v.sy - (v.layout.page_top(20) + 0.5 * 792. * v.layout.zoom - v.layout.gap)).abs() < 0.5);
        assert!(v.go_back(true));
        settle(&mut v);
        assert_eq!(v.current_page(), 40);
        assert!(v.go_back(true));
        settle(&mut v);
        assert_eq!(v.anchor().page, start);
        assert!(!v.go_back(true));
        assert!(v.go_back(false));
        settle(&mut v);
        assert_eq!(v.current_page(), 40);
    }

    #[test]
    fn the_link_under_the_pointer_is_the_smallest_one_there() {
        let mut v = open_viewer();
        v.go_to_page(3, false);
        let (cw, _) = v.content_size();
        let r = v.layout.page_rect(3, cw);
        let big = Link { rect: [0., 0., 1., 0.5], target: folio_engine::LinkTarget::Uri("https://example.org".into()) };
        let small = Link { rect: [0.1, 0.1, 0.3, 0.2], target: folio_engine::LinkTarget::Page(Dest { page: 9, y: None }) };
        v.links.insert(3, Arc::new(vec![big.clone(), small.clone()]));
        let at = |fx: f64, fy: f64| (r.x + fx * r.w - v.sx, r.y + fy * r.h - v.sy);
        let (x, y) = at(0.2, 0.15);
        assert_eq!(v.link_at(x, y), Some((3, small)));
        let (x, y) = at(0.8, 0.3);
        assert_eq!(v.link_at(x, y), Some((3, big)));
        let (x, y) = at(0.8, 0.7);
        assert_eq!(v.link_at(x, y), None);
        // Beside the page
        assert_eq!(v.link_at(r.x - v.sx - 5., y), None);
    }

    #[test]
    fn the_current_section_is_the_one_started_last_above_the_view() {
        let mut v = open_viewer();
        let item = |level, title: &str, page, y: Option<f32>| OutlineItem { level, title: title.into(), dest: Some(Dest { page, y }) };
        v.outline = Some(Arc::new(vec![
            item(0, "One", 0, None),
            item(1, "One.a", 4, Some(0.5)),
            item(0, "Two", 10, None),
            item(1, "Two.a", 10, None),
            item(0, "Three", 30, None),
        ]));
        v.go_to_page(5, false);
        assert_eq!(v.current_section(), Some(1));
        v.go_to_page(12, false);
        assert_eq!(v.current_section(), Some(3), "of two entries starting together, the deeper");
        v.go_to_page(45, false);
        assert_eq!(v.current_section(), Some(4));
    }
}
