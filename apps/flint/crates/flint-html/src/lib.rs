//! Mail HTML rendering for the GPUI app, on Blitz (Stylo CSS, Taffy layout,
//! Parley text) painted to pixels with vello_cpu.
//!
//! The app shows the result as an image, so scrolling, clipping and every
//! overlay keep working as plain GPUI. A [`MailDocument`] stays alive after
//! painting so clicks can be hit-tested against the real layout.
//!
//! Safety: Blitz runs no scripts and fetches nothing on its own; every
//! resource request goes through [`MailNet`], which only answers `data:` URLs,
//! `cid:` URLs (the message's own inline parts) through the app, and remote
//! ones when remote images were allowed for this message, and counts what it
//! refused (tracking pixels, remote images, remote stylesheets and fonts).

pub mod audit;
mod boxes;
mod correspondence;
mod fonts;
pub mod quirks;
pub mod find;
pub mod picture;
pub mod select;
pub mod trackers;

use anyhow::Result;
use blitz_dom::{BaseDocument, DocumentConfig, LineHeightQuirk, NodeId, UserAgentStylesheet};
use blitz_html::HtmlDocument;
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
use blitz_traits::shell::{ColorScheme, Viewport};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::collections::HashSet;
use std::sync::Arc;

/// The reading look for mail that brings no styles of its own. Colors stay
/// off elements that commonly sit on a sender's own (light) background, and
/// text colors are written as [`app_color`] does.
pub const APP_STYLESHEET: &str = r#"
html, body { margin: 0; padding: 0; background: transparent; }
body {
  font-family: 'Helvetica Neue', Helvetica, Arial, sans-serif;
  font-size: 14px; line-height: 1.7; color: color(srgb 0.8 0.8 0.8);
  overflow-wrap: break-word;
}
p { margin: 0 0 10px; }
h1, h2 { margin: 14px 0 8px; font-size: 18px; font-weight: 600; }
h3 { margin: 12px 0 6px; font-size: 15px; font-weight: 600; }
ul, ol { margin: 0 0 10px; padding-left: 22px; }
blockquote { margin: 0 0 10px; border-left: 2px solid #6f9df0; padding-left: 12px; color: color(srgb 0.53333336 0.53333336 0.53333336); }
pre {
  margin: 0 0 10px; border: 1px solid #2a2a2a; border-radius: 8px; background: #151515;
  padding: 10px 12px; font-family: Menlo, monospace; font-size: 12.5px; white-space: pre-wrap;
}
code { font-family: Menlo, monospace; font-size: 12.5px; }
a, a[href] { color: color(srgb 0.43529412 0.6156863 0.9411765); text-decoration: none; }
img { max-width: 100%; height: auto; }
table { max-width: 100%; }
"#;

/// The app's reading ground behind mail (sRGB), which a transparent body shows through
pub const APP_GROUND: [u8; 3] = [0x15, 0x15, 0x15];

/// Fetches a resource for a render: a remote one when remote content is
/// allowed (http/https), or one of the message's own parts (`cid:`)
pub type Fetcher = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

/// What the reader's page under mail looks like (sRGB) when mail is shown
/// as its sender designed it
pub const PAPER_GROUND: [u8; 3] = [0xff, 0xff, 0xff];

/// Colors the app stylesheet gives text in the body, and in quotes
const BODY_TEXT: [u8; 3] = [0xcc; 3];
const QUOTE_TEXT: [u8; 3] = [0x88; 3];

/// Characters of hard-to-read text the app look may cause before it gives up on it
const LOW_CONTRAST_TOLERANCE: usize = 3;

/// Share of a mail's area one light box must cover for it to count as
/// designed for a white page
const LIGHT_PAGE_SHARE: f32 = 0.5;

/// Contrast the app gives colored text it lightens (WCAG AA for body text)
const RECOLOR_CONTRAST: f32 = 4.5;

/// Largest difference between a color's channels that still reads as black or grey
const NEUTRAL_CHROMA: u8 = 28;

/// How light a mail's greys are shown on the dark ground, by how light the
/// sender made them (both 0–1). Up to the first they are its ordinary text;
/// past that, the closer to the sender's white page, the fainter. Even the
/// last reads ([`RECOLOR_CONTRAST`]).
const GREY_RAMP: [(f32, f32); 3] = [(0.25, 0.8), (0.5, 0.56), (1.0, 0.51)];

/// Text at least this light (0–1) can't have been meant for a white page
const LIGHT_TEXT_LIGHTNESS: f32 = 0.8;

/// How mail is shown
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    /// The app: mail in the dark reading look on [`APP_GROUND`] when it reads
    /// well there, otherwise as its sender designed it on [`PAPER_GROUND`]
    Adaptive,
    /// Always the dark reading look, however it reads
    Dark,
    /// Always as the sender designed it: browser defaults, light scheme, on paper
    Original,
}

pub struct RenderOptions {
    /// Layout width in CSS pixels (the message column)
    pub width: f32,
    /// Device pixels per CSS pixel (screen scale × interface zoom)
    pub scale: f32,
    /// When set, remote images and stylesheets are fetched with it
    pub fetch: Option<Fetcher>,
    /// When set, `cid:` URLs (images sent inside the message) are answered
    /// with it, whether or not remote content is allowed
    pub parts: Option<Fetcher>,
    pub appearance: Appearance,
}

pub struct Painted {
    pub picture: picture::Picture,
    /// Content height in CSS pixels
    pub height: f32,
    /// Painted width in CSS pixels: the column, or more for mail that overflows it
    pub content_width: f32,
    /// Remote resources refused (0 when remote content was allowed)
    pub blocked: usize,
    /// Tracking pixels dropped (never fetched, whether or not remote content was allowed)
    pub trackers: usize,
    /// Shown as designed: put [`PAPER_GROUND`] behind it, not the app's ground
    pub paper: bool,
    /// Every line of visible text (CSS px), for telling text from blank space
    pub lines: Vec<select::Rect>,
}

/// Base URL of every message. Mail has no address of its own, and Blitz
/// panics resolving a relative URL against none, so relative URLs resolve
/// here instead and are never fetched (`.invalid` is reserved and never
/// resolves). Scheme-relative URLs (`//host/x.png`) become https, as in a
/// browser.
const BASE_URL: &str = "https://flint.invalid/";
const BASE_HOST: &str = "flint.invalid";

/// Answers `data:` URLs itself, `cid:` through the parts fetcher, the web
/// only through the remote fetcher
struct MailNet {
    fetch: Option<Fetcher>,
    parts: Option<Fetcher>,
    blocked: AtomicUsize,
    /// Tracking pixels in this message (normalized URLs), never fetched
    trackers: HashSet<String>,
    /// Requests for tracking pixels dropped
    dropped: AtomicUsize,
}

impl MailNet {
    fn new(fetch: Option<Fetcher>, parts: Option<Fetcher>, html: &str) -> MailNet {
        // Both as written and as the URL parser normalizes it, which is what
        // a request carries
        let trackers = trackers::tracking_images(html)
            .into_iter()
            .flat_map(|src| {
                let normalized = url::Url::parse(&src).ok().map(|u| u.to_string());
                std::iter::once(src).chain(normalized)
            })
            .collect();
        MailNet { fetch, parts, blocked: AtomicUsize::new(0), trackers, dropped: AtomicUsize::new(0) }
    }

    fn is_tracker(&self, url: &str) -> bool {
        self.trackers.contains(url) || trackers::is_tracking_url(url)
    }
}

impl NetProvider for MailNet {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.as_str().to_string();
        let bytes = match request.url.scheme() {
            "data" => decode_data_url(&url),
            "cid" => self.parts.as_ref().and_then(|parts| parts(&url)),
            "http" | "https" if request.url.host_str() == Some(BASE_HOST) => None,
            "http" | "https" if self.is_tracker(&url) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                None
            }
            "http" | "https" => match &self.fetch {
                Some(fetch) => fetch(&url),
                None => {
                    self.blocked.fetch_add(1, Ordering::Relaxed);
                    None
                }
            },
            _ => None,
        };
        // Answer every request, refused or failed ones with nothing: Blitz
        // holds layout until each head stylesheet is answered
        handler.bytes(url, Bytes::from(bytes.unwrap_or_default()));
    }
}

/// `data:[<mime>][;base64],<payload>`
fn decode_data_url(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if meta.ends_with(";base64") {
        base64_decode(payload)
    } else {
        Some(percent_decode(payload))
    }
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

/// Widest body painted, in CSS pixels, so a hostile width can't exhaust memory
const MAX_CONTENT_WIDTH: f32 = 4000.0;

/// A laid-out message body
pub struct MailDocument {
    doc: HtmlDocument,
    /// Its text flows for selection, gathered on first use
    flows: std::cell::RefCell<Option<std::rc::Rc<select::Flows>>>,
    net: Arc<MailNet>,
    width: f32,
    scale: f32,
    paper: bool,
    /// Its greys were chosen for a dark page, so they are right as they are
    written_for_dark: bool,
}

/// Whether the dark reading look works for a laid-out document
enum DarkVerdict {
    Fine,
    /// The only text that reads badly is the mail's own colour on the app's
    /// ground, and it paints no backgrounds: those elements need lighter text
    Recolor(Vec<(NodeId, [u8; 3])>),
    /// Text reads badly: compare with the mail as designed
    Compare,
    /// Designed for a white page
    Paper,
}

impl MailDocument {
    pub fn new(html: &str, opts: &RenderOptions) -> Result<MailDocument> {
        let html = as_html(html);
        match opts.appearance {
            Appearance::Original => Ok(Self::build(&html, opts, true)),
            Appearance::Dark => Ok(Self::build(&html, opts, false)),
            Appearance::Adaptive => {
                let mut doc = Self::build(&html, opts, false);
                doc.written_for_dark = html.contains("prefers-color-scheme") || has_only_light_text(&doc.audit(APP_GROUND));
                match doc.dark_verdict() {
                    DarkVerdict::Fine => return Ok(doc.in_reading_look()),
                    DarkVerdict::Recolor(elements) => {
                        doc.recolor(&elements);
                        if matches!(doc.dark_verdict(), DarkVerdict::Fine) {
                            return Ok(doc.in_reading_look());
                        }
                    }
                    DarkVerdict::Compare => {}
                    DarkVerdict::Paper => return Ok(Self::build(&html, opts, true)),
                }
                // Some text reads badly in the dark look: show the mail as
                // designed unless that reads no better (text a sender hides on
                // purpose, the same colour as its background, is low in both)
                let paper = Self::build(&html, opts, true);
                let dark_low = doc.audit(APP_GROUND).low_contrast_chars;
                let paper_low = paper.audit(PAPER_GROUND).low_contrast_chars;
                Ok(if paper_low < dark_low { paper } else { doc.in_reading_look() })
            }
        }
    }

    /// Parse and lay out in one look: dark (app stylesheet, dark scheme) or
    /// paper (browser defaults, light scheme)
    fn build(html: &str, opts: &RenderOptions, paper: bool) -> MailDocument {
        let net = Arc::new(MailNet::new(opts.fetch.clone(), opts.parts.clone(), html));
        let mode = quirks::mode(html.strip_prefix(HTML_PREFIX).unwrap_or(html));
        let mut ua_stylesheets = vec![UserAgentStylesheet::default_sheet()];
        if !paper {
            ua_stylesheets.push(UserAgentStylesheet::parse(APP_STYLESHEET));
        } else if mode == quirks::Mode::Quirks {
            // Shown as designed: as a browser shows it, quirks included. The
            // dark look sets its own text styles and spacing instead.
            ua_stylesheets.push(UserAgentStylesheet::parse(quirks::QUIRKS_STYLESHEET));
        }
        let config = DocumentConfig {
            font_ctx: Some(fonts::context()),
            viewport: Some(viewport(opts.width, 1.0, opts.scale, !paper)),
            ua_stylesheets,
            net_provider: Some(net.clone() as Arc<dyn NetProvider>),
            base_url: Some(BASE_URL.to_string()),
            ..Default::default()
        };
        let mut doc = HtmlDocument::from_html(html, config);
        let base: &mut BaseDocument = &mut doc;
        base.set_line_height_quirk(match mode {
            quirks::Mode::NoQuirks => LineHeightQuirk::Off,
            quirks::Mode::LimitedQuirks => LineHeightQuirk::ReplacedOnly,
            quirks::Mode::Quirks => LineHeightQuirk::NoDirectText,
        });
        base.handle_messages();
        base.resolve(0.0);
        if boxes::promote_inline_boxes(base) {
            base.resolve(0.0);
        }
        let mut this = MailDocument { doc, net, flows: Default::default(), width: opts.width, scale: opts.scale, paper, written_for_dark: false };
        // Lay out against the content height so nothing is clipped
        let h = this.height();
        this.set_viewport_height(h);
        this
    }

    fn dark_verdict(&self) -> DarkVerdict {
        let audit = self.audit(APP_GROUND);
        // Mail that paints most of itself light was designed for a white page:
        // in the dark look it's a white sheet in a dark frame with its margins
        // gone. Shown as designed instead.
        let area = self.content_width() * self.height();
        if area > 0.0 && audit.largest_light_box >= LIGHT_PAGE_SHARE * area {
            return DarkVerdict::Paper;
        }
        if audit.low_contrast_chars < LOW_CONTRAST_TOLERANCE {
            return DarkVerdict::Fine;
        }
        // Plain mail whose client set a dark text colour: the mail's colour on
        // the app's ground, nothing of its own behind it, no backgrounds at all
        let only_dark_text = audit.backgrounds == 0
            && audit.low_runs.iter().all(|r| r.on_ground && !r.app_color);
        if !only_dark_text {
            return DarkVerdict::Compare;
        }
        DarkVerdict::Recolor(self.lightened(audit.low_runs.iter()))
    }

    /// The elements of text runs in the mail's colors, each with the one to show it in
    fn lightened<'a>(&self, runs: impl Iterator<Item = &'a audit::TextRun>) -> Vec<(NodeId, [u8; 3])> {
        let mut seen = HashSet::new();
        runs.filter(|r| seen.insert(r.element)).map(|r| (r.element, reading_color(r.color, self.default_text_color(r.element)))).collect()
    }

    /// The color the app stylesheet gives an element's text: a quote's or the body's
    fn default_text_color(&self, id: NodeId) -> [u8; 3] {
        let mut node = self.doc.get_node(id);
        while let Some(n) = node {
            if n.element_data().is_some_and(|el| &*el.name.local == "blockquote") {
                return QUOTE_TEXT;
            }
            node = n.parent.and_then(|p| self.doc.get_node(p));
        }
        BODY_TEXT
    }

    /// The dark look's last touches: the mail's own text colors fitted to it, and plain
    /// correspondence set in the app's reading font
    fn in_reading_look(self) -> MailDocument {
        let mut this = self.fit_text_colors();
        if correspondence::is_plain(&this.audit(APP_GROUND)) && correspondence::set_for_reading(this.base()) {
            this.lay_out_again();
        }
        this
    }

    /// Brighten the mail's own text colors that read only dimly on the dark
    /// ground, and put its greys in their order there (nothing of the mail's
    /// is behind them, so recoloring is safe)
    fn fit_text_colors(mut self) -> MailDocument {
        let audit = self.audit(APP_GROUND);
        let unfit = |r: &&audit::TextRun| {
            !r.app_color && (r.contrast.ratio < audit::COMFORTABLE_CONTRAST || (is_grey(r.color) && !self.written_for_dark))
        };
        let elements = self.lightened(audit.ground_runs.iter().filter(unfit));
        if !elements.is_empty() {
            self.recolor(&elements);
        }
        self
    }

    /// Give elements new text colors and lay out again
    fn recolor(&mut self, elements: &[(NodeId, [u8; 3])]) {
        let base = self.base();
        for (id, color) in elements {
            base.set_style_property(*id, "color", &app_color(*color));
        }
        self.lay_out_again();
    }

    /// Lay out after a style change
    fn lay_out_again(&mut self) {
        self.base().resolve(0.0);
        let h = self.height();
        self.set_viewport_height(h);
    }

    fn base(&mut self) -> &mut BaseDocument {
        &mut self.doc
    }

    fn set_viewport_height(&mut self, height: f32) {
        let vp = viewport(self.width, height.max(1.0), self.scale, !self.paper);
        let base = self.base();
        base.set_viewport(vp);
        base.resolve(0.0);
    }

    /// Content height in CSS pixels: the document's scroll height, the
    /// lowest edge of any box that isn't clipped away. The root box alone
    /// isn't enough: mail that sets `html, body { height: 100% }` sizes it to
    /// the (1px) first-pass viewport and overflows it, and floated content
    /// (`<table align=left>`) doesn't extend its parent at all.
    pub fn height(&self) -> f32 {
        let base: &BaseDocument = &self.doc;
        let root = base.root_element();
        let layout = root.final_layout();
        let box_bottom = layout.size.height + layout.margin.top + layout.margin.bottom;
        let overflow_bottom = layout.location.y + layout.scrollable_overflow_rect.bottom();
        let boxes_bottom = lowest_box_edge(base, root.id, 0.0);
        box_bottom.max(overflow_bottom).max(boxes_bottom).max(1.0).ceil()
    }

    /// Width to paint in CSS pixels. Layout stays at the column width so mail
    /// that can reflow does; fixed-width mail that overflows gets the rest.
    pub fn content_width(&self) -> f32 {
        let base: &BaseDocument = &self.doc;
        let layout = base.root_element().final_layout();
        let right = layout.size.width.max(layout.scrollable_overflow_rect.right());
        if right <= self.width + 1.0 {
            self.width
        } else {
            right.ceil().min(MAX_CONTENT_WIDTH)
        }
    }

    /// Text and contrast checks against the ground the body is shown on
    pub fn audit(&self, ground: [u8; 3]) -> audit::Audit {
        audit::audit(&self.doc, ground)
    }

    /// The element tree with each box's layout (no text), for debugging
    pub fn outline(&self, max_depth: usize) -> String {
        audit::outline(&self.doc, max_depth)
    }

    pub fn blocked(&self) -> usize {
        self.net.blocked.load(Ordering::Relaxed)
    }

    /// Tracking pixels dropped
    pub fn trackers(&self) -> usize {
        self.net.dropped.load(Ordering::Relaxed)
    }

    /// Fails only for mail too large to paint
    pub fn paint(&mut self) -> Result<Painted> {
        let height = self.height();
        let content_width = self.content_width();
        let pixels = |css: f32| (css * self.scale).ceil().max(1.0) as u32;
        let (width_px, height_px, scale) = (pixels(content_width), pixels(height), self.scale as f64);
        let picture = picture::Picture::of(self.base(), scale, width_px, height_px)?;
        let lines = self.text_lines();
        Ok(Painted { picture, height, content_width, blocked: self.blocked(), trackers: self.trackers(), paper: self.paper, lines })
    }

    /// Shown as designed, on [`PAPER_GROUND`]
    pub fn paper(&self) -> bool {
        self.paper
    }

    /// The link under a point (CSS pixels from the body's top-left), if any
    pub fn link_at(&self, x: f32, y: f32) -> Option<String> {
        let base: &BaseDocument = &self.doc;
        let hit = base.hit(x, y)?;
        let mut node = base.get_node(hit.node_id);
        while let Some(n) = node {
            if let Some(el) = n.element_data() {
                if &*el.name.local == "a" {
                    if let Some(href) = el.attrs().iter().find(|a| &*a.name.local == "href") {
                        return Some(href.value.to_string());
                    }
                }
            }
            node = n.parent.and_then(|p| base.get_node(p));
        }
        None
    }
}

/// The lowest bottom edge of a box and its laid-out descendants, in
/// document coordinates (`top` is the box's parent's top). Clipping boxes
/// count with their own size only, so hidden overflow adds nothing.
fn lowest_box_edge(doc: &BaseDocument, id: NodeId, top: f32) -> f32 {
    let Some(node) = doc.get_node(id) else { return top };
    let layout = node.final_layout();
    let y = top + layout.location.y;
    let mut bottom = y + layout.size.height;
    let clips = node.primary_styles().is_some_and(|s| {
        use blitz_dom::CopyStyleGetters;
        s.clone_overflow_x() != style::values::computed::Overflow::Visible
            || s.clone_overflow_y() != style::values::computed::Overflow::Visible
    });
    if clips {
        return bottom;
    }
    if let Some(children) = node.layout_children.borrow().as_ref() {
        for child in children.iter() {
            // Absolutely positioned boxes are placed against their containing
            // block, not this parent: measure them from where they really are
            let Some(child_node) = doc.get_node(*child) else { continue };
            let positioned = child_node.primary_styles().is_some_and(|s| {
                use blitz_dom::CopyStyleGetters;
                s.clone_position().is_absolutely_positioned()
            });
            if positioned {
                let top = child_node.absolute_position(0.0, 0.0).y - child_node.final_layout().location.y;
                bottom = bottom.max(lowest_box_edge(doc, *child, top));
            } else {
                bottom = bottom.max(lowest_box_edge(doc, *child, y));
            }
        }
    }
    bottom
}

/// A text color as the app writes it: in a syntax mail doesn't use, so the
/// audit can tell the app's colors from the sender's
fn app_color(color: [u8; 3]) -> String {
    let [r, g, b] = color.map(|v| v as f32 / 255.0);
    format!("color(srgb {r} {g} {b})")
}

fn is_grey([r, g, b]: [u8; 3]) -> bool {
    r.max(g).max(b) - r.min(g).min(b) <= NEUTRAL_CHROMA
}

/// Lightness (0–1) of a color, as HSL has it
fn lightness([r, g, b]: [u8; 3]) -> f32 {
    (r.max(g).max(b) as f32 + r.min(g).min(b) as f32) / 2.0 / 255.0
}

/// Whether what text colors a mail sets are light ones, at least one of them
/// too light for a white page: written, or copied, in a dark window
fn has_only_light_text(audit: &audit::Audit) -> bool {
    let mut own = audit.low_runs.iter().chain(&audit.ground_runs).filter(|r| !r.app_color).map(|r| lightness(r.color)).peekable();
    own.peek().is_some() && {
        let (least, most) = own.fold((1.0f32, 0.0f32), |(least, most), l| (least.min(l), most.max(l)));
        least > 0.5 && most >= LIGHT_TEXT_LIGHTNESS
    }
}

/// What a mail's text color becomes on the app's ground. Black and near-black
/// are no choice of color but the ordinary one, so they take the app's own,
/// `default`. A lighter grey was chosen to stand back, and does so here by as
/// much ([`GREY_RAMP`]). Colors keep their hue and are lightened until they read.
fn reading_color(color: [u8; 3], default: [u8; 3]) -> [u8; 3] {
    if !is_grey(color) {
        return readable_on(color, APP_GROUND);
    }
    let sent = lightness(color).max(GREY_RAMP[0].0);
    let shown = GREY_RAMP
        .windows(2)
        .find(|span| sent <= span[1].0)
        .map_or(GREY_RAMP[2].1, |span| {
            let ((from, bright), (to, faint)) = (span[0], span[1]);
            bright + (faint - bright) * (sent - from) / (to - from)
        });
    [((shown * 255.0).round() as u8).min(default[0]); 3]
}

/// The color nearest `color` (same hue and saturation, lighter or darker)
/// that reads at [`RECOLOR_CONTRAST`] against `ground`
fn readable_on(color: [u8; 3], ground: [u8; 3]) -> [u8; 3] {
    let f = |c: [u8; 3]| c.map(|v| v as f32 / 255.0);
    let (h, s, l) = rgb_to_hsl(f(color));
    let ground_dark = audit::contrast_ratio(f(ground), [0.0; 3]) < audit::contrast_ratio(f(ground), [1.0; 3]);
    let mut l = l;
    for _ in 0..100 {
        let c = hsl_to_rgb(h, s, l);
        if audit::contrast_ratio(c, f(ground)) >= RECOLOR_CONTRAST {
            return c.map(|v| (v * 255.0).round() as u8);
        }
        l = if ground_dark { (l + 0.01).min(1.0) } else { (l - 0.01).max(0.0) };
    }
    if ground_dark { [0xcc; 3] } else { [0x22; 3] }
}

fn rgb_to_hsl([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s == 0.0 {
        return [l; 3];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0)]
}

/// Mail is text/html, but `HtmlDocument::from_html` sniffs XHTML (an XML
/// declaration, an XHTML doctype line, or an XHTML namespace on a leading
/// `<html>`) and parses that as XML, where an unclosed `<img>` or `<br>`
/// swallows the rest of the mail. The sniff only looks at how the text
/// starts, so a leading empty comment sends everything through html5ever.
const HTML_PREFIX: &str = "<!---->";

fn as_html(html: &str) -> String {
    let html = html.trim_start_matches('\u{feff}');
    let mut out = String::with_capacity(html.len() + 7);
    out.push_str(HTML_PREFIX);
    out.push_str(html);
    out
}

fn viewport(width: f32, height: f32, scale: f32, dark: bool) -> Viewport {
    Viewport::new(
        (width * scale).ceil() as u32,
        (height * scale).ceil() as u32,
        scale,
        if dark { ColorScheme::Dark } else { ColorScheme::Light },
    )
}

// ---------- worker ----------

/// Documents are not `Send` (Blitz holds thread-local pieces), so they live
/// on one renderer thread. The UI asks it to render and hit-test by id and
/// drops documents it no longer shows.
#[derive(Clone)]
pub struct HtmlWorker {
    tx: std::sync::mpsc::Sender<Job>,
}

enum Job {
    Render { id: u64, html: Arc<str>, opts: RenderOptions, reply: std::sync::mpsc::Sender<Result<Painted>> },
    LinkAt { id: u64, x: f32, y: f32, reply: std::sync::mpsc::Sender<Option<String>> },
    Hover { id: u64, x: f32, y: f32, reply: std::sync::mpsc::Sender<Option<select::Hover>> },
    Select { id: u64, from: select::Edge, to: select::Edge, reply: std::sync::mpsc::Sender<Option<select::Selected>> },
    Find { id: u64, needle: String, reply: std::sync::mpsc::Sender<Option<Vec<Vec<select::Rect>>>> },
    SelectUnit { id: u64, x: f32, y: f32, unit: select::Unit, reply: std::sync::mpsc::Sender<Option<select::Selected>> },
    Drop { id: u64 },
}

impl Job {
    /// Pointer jobs a newer one for the same document makes pointless: a
    /// drag or a hover sends one per mouse move
    fn superseded_by(&self, next: &Job) -> bool {
        match (self, next) {
            (Job::Hover { id, .. }, Job::Hover { id: next, .. }) => id == next,
            (Job::Select { id, .. }, Job::Select { id: next, .. }) => id == next,
            (Job::Find { id, .. }, Job::Find { id: next, .. }) => id == next,
            _ => false,
        }
    }

    /// Answer a superseded pointer job with nothing
    fn skip(self) {
        match self {
            Job::Hover { reply, .. } => drop(reply.send(None)),
            Job::Select { reply, .. } => drop(reply.send(None)),
            Job::Find { reply, .. } => drop(reply.send(None)),
            _ => {}
        }
    }
}

fn panic_message(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown".into())
}

impl HtmlWorker {
    pub fn spawn() -> HtmlWorker {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("mail-html".into())
            .spawn(move || {
                let mut docs: std::collections::HashMap<u64, MailDocument> = std::collections::HashMap::new();
                let mut next: Option<Job> = None;
                loop {
                    let Some(mut job) = next.take().or_else(|| rx.recv().ok()) else { break };
                    // Only the latest of a burst of pointer jobs is worth answering
                    while let Ok(newer) = rx.try_recv() {
                        if job.superseded_by(&newer) {
                            std::mem::replace(&mut job, newer).skip();
                        } else {
                            next = Some(newer);
                            break;
                        }
                    }
                    match job {
                        Job::Render { id, html, opts, reply } => {
                            docs.remove(&id);
                            // A panic in Blitz costs this message, not the worker
                            let result = catch_unwind(AssertUnwindSafe(|| {
                                let mut doc = MailDocument::new(&html, &opts)?;
                                Ok((doc.paint()?, doc))
                            }));
                            let result = match result {
                                Ok(Ok((painted, doc))) => {
                                    docs.insert(id, doc);
                                    Ok(painted)
                                }
                                Ok(Err(e)) => Err(e),
                                Err(panic) => Err(anyhow::anyhow!("renderer panicked: {}", panic_message(&panic))),
                            };
                            let _ = reply.send(result);
                        }
                        Job::LinkAt { id, x, y, reply } => {
                            let hit = catch_unwind(AssertUnwindSafe(|| docs.get(&id).and_then(|d| d.link_at(x, y))));
                            let _ = reply.send(hit.ok().flatten());
                        }
                        Job::Hover { id, x, y, reply } => {
                            let hover = catch_unwind(AssertUnwindSafe(|| docs.get(&id).map(|d| d.hover(x, y))));
                            let _ = reply.send(hover.ok().flatten());
                        }
                        Job::Select { id, from, to, reply } => {
                            let selected = catch_unwind(AssertUnwindSafe(|| docs.get_mut(&id).map(|d| d.select(from, to))));
                            let _ = reply.send(selected.ok().flatten());
                        }
                        Job::Find { id, needle, reply } => {
                            let found = catch_unwind(AssertUnwindSafe(|| docs.get(&id).map(|d| d.find(&needle))));
                            let _ = reply.send(found.ok().flatten());
                        }
                        Job::SelectUnit { id, x, y, unit, reply } => {
                            let selected = catch_unwind(AssertUnwindSafe(|| docs.get_mut(&id).map(|d| d.select_unit(x, y, unit))));
                            let _ = reply.send(selected.ok().flatten());
                        }
                        Job::Drop { id } => {
                            docs.remove(&id);
                        }
                    }
                }
            })
            .expect("spawn mail-html thread");
        HtmlWorker { tx }
    }

    /// Lay out and paint; blocks until done. Replaces any document under `id`.
    pub fn render(&self, id: u64, html: Arc<str>, opts: RenderOptions) -> Result<Painted> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx.send(Job::Render { id, html, opts, reply }).map_err(|_| anyhow::anyhow!("html worker gone"))?;
        rx.recv().map_err(|_| anyhow::anyhow!("html worker gone"))?
    }

    /// The link under a point of a rendered document (CSS pixels); blocks
    pub fn link_at(&self, id: u64, x: f32, y: f32) -> Option<String> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx.send(Job::LinkAt { id, x, y, reply }).ok()?;
        rx.recv().ok().flatten()
    }

    /// The link and text under a point (CSS pixels); blocks. `None` when a
    /// newer hover for the same document replaced it, or it's gone.
    pub fn hover(&self, id: u64, x: f32, y: f32) -> Option<select::Hover> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx.send(Job::Hover { id, x, y, reply }).ok()?;
        rx.recv().ok().flatten()
    }

    /// Select between two edges; blocks. `None` when a newer selection for
    /// the same document replaced it, or it's gone.
    pub fn select(&self, id: u64, from: select::Edge, to: select::Edge) -> Option<select::Selected> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx.send(Job::Select { id, from, to, reply }).ok()?;
        rx.recv().ok().flatten()
    }

    /// Every place `needle` is in the document, as the rectangles over it;
    /// blocks. `None` when a newer search of it replaced this one, or it's gone.
    pub fn find(&self, id: u64, needle: &str) -> Option<Vec<Vec<select::Rect>>> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx.send(Job::Find { id, needle: needle.to_string(), reply }).ok()?;
        rx.recv().ok().flatten()
    }

    /// Select the word or paragraph at a point; blocks
    pub fn select_unit(&self, id: u64, x: f32, y: f32, unit: select::Unit) -> Option<select::Selected> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx.send(Job::SelectUnit { id, x, y, unit, reply }).ok()?;
        rx.recv().ok().flatten()
    }

    pub fn drop_document(&self, id: u64) {
        let _ = self.tx.send(Job::Drop { id });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> RenderOptions {
        RenderOptions { width: 400.0, scale: 1.0, fetch: None, parts: None, appearance: Appearance::Adaptive }
    }

    #[test]
    fn renders_and_hits_links() {
        let worker = HtmlWorker::spawn();
        let painted = worker
            .render(1, "<p style='margin:0'><a href='https://x.example/a' style='font-size:20px'>link</a></p><p>after</p>".into(), opts())
            .unwrap();
        assert!(painted.height > 20.0 && painted.picture.width == 400);
        assert_eq!(worker.link_at(1, 10.0, 10.0).as_deref(), Some("https://x.example/a"));
        assert_eq!(worker.link_at(1, 300.0, 10.0), None);
        worker.drop_document(1);
        assert_eq!(worker.link_at(1, 10.0, 10.0), None);
    }

    #[test]
    fn blocks_remote_images_without_a_fetcher() {
        let worker = HtmlWorker::spawn();
        let painted = worker
            .render(2, "<img src='https://t.example/a.png' width=100 height=40><img src='https://t.example/p.gif' width=1 height=1><p>hi</p>".into(), opts())
            .unwrap();
        assert_eq!(painted.blocked, 1, "the image");
        assert_eq!(painted.trackers, 1, "the pixel is dropped, not just blocked");
    }

    #[test]
    fn paints_fixed_width_mail_past_the_column() {
        let worker = HtmlWorker::spawn();
        let html = "<body style='margin:0'><div style='width:1800px;height:20px;background:#ff0000'></div></body>";
        let painted = worker.render(3, html.into(), opts()).unwrap();
        assert_eq!(painted.content_width, 1800.0);
        assert_eq!(painted.picture.width, 1800);
        assert_eq!(painted.picture.whole().unwrap()[1700 * 4], 255, "the part past the column is painted");
    }

    #[test]
    fn relative_urls_resolve_without_panicking_or_fetching() {
        let fetched = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = fetched.clone();
        let fetch: Fetcher = Arc::new(move |url: &str| {
            log.lock().unwrap().push(url.to_string());
            None
        });
        // Body stylesheets don't block rendering (head ones do; see below)
        let html = "<body style='background:url(img/bg.png)'><link rel=stylesheet href='/static/site.css'>\
            <link rel=stylesheet href='//fonts.example.com/css?family=X'><img src='logo.png'><p>hello</p></body>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(4, html.into(), RenderOptions { fetch: Some(fetch), ..opts() }).unwrap();
        assert!(painted.height > 10.0);
        // Only the scheme-relative URL leaves the message, as https
        let fetched = fetched.lock().unwrap().clone();
        assert_eq!(fetched, vec!["https://fonts.example.com/css?family=X".to_string()]);
        // and without a fetcher none of it is fetched
        let painted = worker.render(5, html.into(), opts()).unwrap();
        assert!(painted.height > 10.0);
    }

    #[test]
    fn refused_and_failed_head_stylesheets_do_not_block_layout() {
        let html = "<html><head><link rel=stylesheet href='https://fonts.example.com/css?family=X'></head>\
            <body><p>one</p><p>two</p><p>three</p></body></html>";
        let worker = HtmlWorker::spawn();
        // Refused: no fetcher
        let painted = worker.render(6, html.into(), opts()).unwrap();
        assert!(painted.height > 40.0, "laid out, not held at 1px: {}", painted.height);
        assert_eq!(painted.blocked, 1);
        // Failed: the fetcher gives up
        let fetch: Fetcher = Arc::new(|_| None);
        let painted = worker.render(7, html.into(), RenderOptions { fetch: Some(fetch), ..opts() }).unwrap();
        assert!(painted.height > 40.0, "laid out, not held at 1px: {}", painted.height);
    }

    #[test]
    fn xhtml_mail_parses_as_html() {
        // In XML the unclosed <img> would own the paragraph, hidden with it
        let body = "<body style='margin:0'><img src='https://t.example/p.gif' width='1' height='1' style='display:none'>\
            <p style='margin:0;height:30px'>visible</p></body></html>";
        let doctype = "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\" \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd\">\n";
        let worker = HtmlWorker::spawn();
        for (n, html) in [
            format!("{doctype}<html xmlns=\"http://www.w3.org/1999/xhtml\"><head></head>{body}"),
            format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html><head></head>{body}"),
            format!("<html xmlns=\"http://www.w3.org/1999/xhtml\"><head></head>{body}"),
            format!("\u{feff}<html xmlns='http://www.w3.org/1999/xhtml'><head></head>{body}"),
        ]
        .into_iter()
        .enumerate()
        {
            let painted = worker.render(10 + n as u64, html.into(), opts()).unwrap();
            assert!(painted.height >= 30.0, "case {n}: {}", painted.height);
        }
    }

    #[test]
    fn measures_content_past_a_full_height_body() {
        let html = "<html><head><style>html, body { height: 100%; margin: 0 }</style></head>\
            <body><div style='height:300px'>tall</div><p style='margin:0;height:50px'>after</p></body></html>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(20, html.into(), opts()).unwrap();
        assert_eq!(painted.height, 350.0);
    }

    /// The straight (un-premultiplied) color of the brightest pixel in a painted area
    fn brightest(p: &Painted, x0: u32, y0: u32, x1: u32, y1: u32) -> [u8; 3] {
        let mut best = [0u8; 4];
        let pixels = p.picture.whole().unwrap();
        for y in y0..y1.min(p.picture.height) {
            for x in x0..x1.min(p.picture.width) {
                let i = ((y * p.picture.width + x) * 4) as usize;
                let px = &pixels[i..i + 4];
                if px[3] > 0 && px[..3].iter().map(|v| *v as u32).sum::<u32>() > best[..3].iter().map(|v| *v as u32).sum::<u32>() {
                    best.copy_from_slice(px);
                }
            }
        }
        [best[0], best[1], best[2]]
    }

    #[test]
    fn unstyled_mail_keeps_the_dark_look() {
        let worker = HtmlWorker::spawn();
        let painted = worker.render(30, "<p>Hi,</p><p>See you <b>Tuesday</b>.</p>".into(), opts()).unwrap();
        assert!(!painted.paper);
    }

    #[test]
    fn light_boxes_without_a_text_color_are_shown_on_paper() {
        // The app's light body text would sit on the sender's near-white box
        let html = "<div style='background:#f9f9f9;padding:10px'><p>Some news for you today.</p></div><p>Footer text</p>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(31, html.into(), opts()).unwrap();
        assert!(painted.paper);
    }

    #[test]
    fn dark_text_on_a_bare_page_is_lightened_and_stays_dark() {
        // A plain message whose client set a near-black text color
        let html = "<div style='color:#222222;font-size:20px'>Thanks for the update, see you soon.</div>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(32, html.into(), opts()).unwrap();
        assert!(!painted.paper);
        let ground = APP_GROUND.map(|v| v as f32 / 255.0);
        let text = brightest(&painted, 0, 0, 400, 30).map(|v| v as f32 / 255.0);
        assert!(audit::contrast_ratio(text, ground) >= 10.0, "text {text:?} is as bright as the app's own");
    }

    #[test]
    fn mail_designed_dark_stays_dark() {
        let html = "<body style='background:#101820;margin:0'><div style='color:#e0e0e0;padding:10px'>Dark newsletter text here.</div></body>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(33, html.into(), opts()).unwrap();
        assert!(!painted.paper);
    }

    #[test]
    fn dark_text_with_backgrounds_of_its_own_is_shown_on_paper() {
        // Designed for a white page: dark text, a colored button
        let html = "<p style='color:#333'>Your order has shipped and is on its way.</p>\
            <a style='background:#1a73e8;color:#fff;padding:8px'>Track</a>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(34, html.into(), opts()).unwrap();
        assert!(painted.paper);
    }

    #[test]
    fn a_dark_mode_of_the_senders_that_reads_badly_is_shown_on_paper() {
        let html = "<style>@media (prefers-color-scheme: dark) { .x { color: #333333; background: #111111 } }</style>\
            <div class=x>Some text in the sender's own dark mode.</div>";
        let worker = HtmlWorker::spawn();
        assert!(worker.render(35, html.into(), opts()).unwrap().paper);
    }

    #[test]
    fn text_hidden_on_purpose_does_not_force_paper() {
        // White on white in the sender's design reads no better on paper
        let html = "<p>Hello there, a plain note.</p><div style='background:#ffffff;color:#ffffff'>hidden preview text</div>";
        let worker = HtmlWorker::spawn();
        assert!(!worker.render(36, html.into(), opts()).unwrap().paper);
    }

    #[test]
    fn mail_on_a_white_page_of_its_own_is_shown_on_paper() {
        let html = "<body style='background:#ffffff'><table width='100%' bgcolor='#ffffff'><tr><td>\
            <p style='color:#222222'>A newsletter laid out on its own white page.</p></td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        assert!(worker.render(37, html.into(), opts()).unwrap().paper);
    }

    #[test]
    fn dim_text_colors_are_brightened_in_the_dark_look() {
        // #707070 on the app ground passes 3:1 but reads dim
        let html = "<div style='color:#707070;font-size:20px'>A quoted line from a reply.</div>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(38, html.into(), opts()).unwrap();
        assert!(!painted.paper);
        let ground = APP_GROUND.map(|v| v as f32 / 255.0);
        let text = brightest(&painted, 0, 0, 400, 30).map(|v| v as f32 / 255.0);
        assert!(audit::contrast_ratio(text, ground) >= 4.4, "{text:?}");
    }

    #[test]
    fn readable_on_keeps_hue_and_reaches_contrast() {
        let ground = APP_GROUND.map(|v| v as f32 / 255.0);
        for c in [[0x22, 0x22, 0x22], [0x00, 0x00, 0x80], [0x80, 0x00, 0x00]] {
            let r = readable_on(c, APP_GROUND).map(|v| v as f32 / 255.0);
            assert!(audit::contrast_ratio(r, ground) >= RECOLOR_CONTRAST - 0.01, "{c:?} -> {r:?}");
        }
        let navy = readable_on([0x00, 0x00, 0x80], APP_GROUND);
        assert!(navy[2] > navy[0] && navy[2] > navy[1], "stays blue: {navy:?}");
    }

    #[test]
    fn block_boxes_inside_table_rows_are_laid_out() {
        // A classic mail template: the content cell is made a centered block
        let html = "<style>td.c { display: block; max-width: 300px; margin: 0 auto }</style>\
            <table width='100%'><tr><td></td><td class='c'><div style='height:300px'>content</div></td><td></td></tr></table>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(40, html.into(), opts()).unwrap();
        assert!(painted.height >= 300.0, "{}", painted.height);
    }

    #[test]
    fn a_table_height_is_a_minimum() {
        let html = "<style>html, body { height: 100%; margin: 0 }</style>\
            <table height='100%' width='100%'><tr><td><div style='height:400px'>tall</div></td></tr></table>\
            <table style='height:50px'><tr><td><div style='height:120px'>taller than its table</div></td></tr></table>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(41, html.into(), opts()).unwrap();
        assert!(painted.height >= 520.0, "{}", painted.height);
    }

    #[test]
    fn floated_content_counts_toward_the_height() {
        // <table align=left> floats the whole mail
        let html = "<body style='margin:0'><table align='left' width='100%'><tr><td><div style='height:500px'>x</div></td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(42, html.into(), opts()).unwrap();
        assert!(painted.height >= 500.0, "{}", painted.height);
    }

    #[test]
    fn nested_full_height_tables_do_not_stack_up() {
        let inner = "<table height='100%' width='100%'><tr><td><div style='height:100px'>x</div></td></tr></table>";
        let html = format!("<table width='100%'><tr><td><div style='height:600px'>tall</div></td><td>{inner}{inner}{inner}</td></tr></table>");
        let worker = HtmlWorker::spawn();
        let painted = worker.render(43, html.into(), opts()).unwrap();
        assert!(painted.height < 700.0, "{}", painted.height);
    }

    const GIF: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==";

    fn original() -> RenderOptions {
        RenderOptions { appearance: Appearance::Original, ..opts() }
    }

    #[test]
    fn images_alone_in_cells_leave_no_gap_outside_standards_mode() {
        let cells = format!("<table cellpadding=0 cellspacing=0><tr><td><img src='{GIF}' width=100 height=50></td></tr><tr><td><img src='{GIF}' width=100 height=50></td></tr></table>");
        let limited = format!("<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\" \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd\"><body style='margin:0'>{cells}");
        let standards = format!("<!DOCTYPE html><body style='margin:0'>{cells}");
        let worker = HtmlWorker::spawn();
        assert_eq!(worker.render(50, limited.into(), original()).unwrap().height, 100.0);
        assert!(worker.render(51, standards.into(), original()).unwrap().height > 100.0, "standards mode keeps the strut");
    }

    #[test]
    fn quirks_mode_keeps_lines_of_nbsp_and_br() {
        let body = |lines: &str| format!("<body style='margin:0'>{lines}</body>");
        let html = body("<div>one</div><div>&nbsp;</div><div>two</div><div><br></div><div>three</div>");
        let worker = HtmlWorker::spawn();
        let five_lines = worker.render(52, html.into(), original()).unwrap().height;
        let three = worker.render(53, body("<div>one</div><div>two</div><div>three</div>").into(), original()).unwrap().height;
        assert!(five_lines > three * 1.5, "{five_lines} vs {three}");
    }

    #[test]
    fn quirks_mode_drops_default_margins_at_the_top_of_body() {
        let worker = HtmlWorker::spawn();
        let quirks = worker.render(54, "<p style='height:20px'>x</p>".into(), original()).unwrap().height;
        let standards = worker.render(55, "<!DOCTYPE html><p style='height:20px'>x</p>".into(), original()).unwrap().height;
        assert_eq!(standards - quirks, 8.0, "the p's 16px top margin gives way to body's 8px");
    }

    /// The straight color of the painted pixel at (x, y) CSS px (scale 1)
    fn pixel(p: &Painted, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.picture.width + x) * 4) as usize;
        let pixels = p.picture.whole().unwrap();
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    }

    #[test]
    fn legacy_colors_parse_as_browsers_do() {
        let html = "<body style='margin:0'><table cellpadding=0 cellspacing=0 width=400>\
            <tr><td bgcolor='#fff' height=20></td></tr><tr><td bgcolor='0046be' height=20></td></tr>\
            <tr><td bgcolor='red' height=20></td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        let p = worker.render(60, html.into(), original()).unwrap();
        assert_eq!(pixel(&p, 10, 10), [255, 255, 255, 255]);
        assert_eq!(pixel(&p, 10, 30), [0x00, 0x46, 0xbe, 255]);
        assert_eq!(pixel(&p, 10, 50), [255, 0, 0, 255]);
    }

    #[test]
    fn centered_tables_are_centered() {
        let html = "<body style='margin:0'><table align=center width=200 bgcolor=#000000><tr><td height=20></td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        let p = worker.render(61, html.into(), original()).unwrap();
        assert_eq!(pixel(&p, 5, 10)[3], 0, "left of the table is empty");
        assert_eq!(pixel(&p, 200, 10), [0, 0, 0, 255], "the middle is the table");
    }

    #[test]
    fn a_cell_height_is_a_minimum() {
        let html = "<body style='margin:0'><table cellpadding=0 cellspacing=0><tr><td height=24><div style='height:100px'>x</div></td></tr>\
            <tr><td style='height:24px'>next</td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        assert!(worker.render(62, html.into(), original()).unwrap().height >= 124.0);
    }

    #[test]
    fn image_attributes_give_an_aspect_ratio() {
        // Not loaded (no fetcher): the attributes' shape; loaded: the image's own
        let html = format!("<body style='margin:0'><div style='width:300px'>\
            <img src='https://x.example/a.png' width=600 height=200 style='display:block;width:100%;height:auto'>\
            <img src='{GIF}' width=600 height=200 style='display:block;width:100%;height:auto'></div></body>");
        let worker = HtmlWorker::spawn();
        assert_eq!(worker.render(63, html.into(), original()).unwrap().height, 100.0 + 300.0);
    }

    #[test]
    fn collapsed_tables_keep_single_side_cell_borders() {
        let html = "<body style='margin:0'><table style='border-collapse:collapse' cellpadding=0 width=200>\
            <tr><td style='border-bottom:4px solid #0000ff;height:20px'></td></tr><tr><td style='height:20px'></td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        let p = worker.render(64, html.into(), original()).unwrap();
        assert_eq!(pixel(&p, 50, 22), [0, 0, 255, 255]);
    }

    #[test]
    fn overfull_percentage_columns_share_the_table() {
        // Two-up columns that each ask for 100% (and a max-width cells ignore)
        let html = "<body style='margin:0'><table width=600 cellpadding=0 cellspacing=0 style='table-layout:fixed'><tr>\
            <td style='width:100%;max-width:100px'><div style='height:10px;background:#ff0000'></div></td>\
            <td style='width:100%'><div style='height:10px;background:#00ff00'></div></td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        let p = worker.render(65, html.into(), original()).unwrap();
        assert_eq!(pixel(&p, 250, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(&p, 350, 5), [0, 255, 0, 255]);
    }

    /// A `side`×`side` PNG of one colour
    fn png(side: u32, rgb: [u8; 3]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(side, side, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn cid_images_come_from_the_message_parts_even_without_remote_content() {
        let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let red = png(4, [255, 0, 0]);
        let parts: Fetcher = Arc::new(move |url: &str| {
            log.lock().unwrap().push(url.to_string());
            (url == "cid:chart@x").then(|| red.clone())
        });
        let html = "<body style='margin:0'><img src='cid:chart@x' width=40 height=40 style='display:block'>\
            <img src='cid:missing' width=40 height=40 style='display:block'></body>";
        let worker = HtmlWorker::spawn();
        let p = worker.render(90, html.into(), RenderOptions { parts: Some(parts), ..original() }).unwrap();
        let mut asked = asked.lock().unwrap().clone();
        asked.sort();
        assert_eq!(asked, vec!["cid:chart@x".to_string(), "cid:missing".to_string()]);
        // Remote content was not allowed and nothing remote was asked for
        assert_eq!(p.blocked, 0);
        assert_eq!(&pixel(&p, 20, 20)[..3], &[255, 0, 0]);
        assert_ne!(&pixel(&p, 20, 60)[..3], &[255, 0, 0]);
        // Without a parts fetcher a cid: image is simply missing
        let p = worker.render(91, html.into(), original()).unwrap();
        assert_ne!(&pixel(&p, 20, 20)[..3], &[255, 0, 0]);
    }

    #[test]
    fn tracking_pixels_are_never_fetched() {
        let fetched = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = fetched.clone();
        let fetch: Fetcher = Arc::new(move |url: &str| {
            log.lock().unwrap().push(url.to_string());
            None
        });
        let html = "<img src='https://img.example/logo.png' width=100 height=40>\
            <img src='https://img.example/o.png?u=1&amp;m=2' width=1 height=1>\
            <img src='https://news.example/track/open?id=9' style='display:block'>";
        let worker = HtmlWorker::spawn();
        let painted = worker.render(70, html.into(), RenderOptions { fetch: Some(fetch), ..opts() }).unwrap();
        assert_eq!(fetched.lock().unwrap().clone(), vec!["https://img.example/logo.png".to_string()]);
        assert_eq!(painted.trackers, 2);
    }

    #[test]
    fn a_specified_image_size_is_clamped_on_its_own_axis() {
        let html = format!("<body style='margin:0'><img src='{GIF}' style='display:block;min-width:300px;height:0'>\
            <img src='{GIF}' style='display:block;width:300px;max-height:50px'></body>");
        let worker = HtmlWorker::spawn();
        assert_eq!(worker.render(80, html.into(), original()).unwrap().height, 50.0);
    }

    #[test]
    fn auto_table_columns_share_and_shrink_as_in_browsers() {
        // A lone 100px column in a 300px table takes the whole table (the text
        // stays on one line); a 50% split is honoured
        let worker = HtmlWorker::spawn();
        let lone = "<body style='margin:0'><table width=300 cellpadding=0 cellspacing=0><tr><td width=100>aaa bbb ccc ddd</td></tr></table></body>";
        let one_line = worker.render(81, lone.into(), original()).unwrap().height;
        let narrow = "<body style='margin:0'><div style='width:100px'>aaa bbb ccc ddd</div></body>";
        assert!(one_line < worker.render(82, narrow.into(), original()).unwrap().height);
        // (the line is as tall as the block: cells centre, so a taller font would move it)
        let split = "<body style='margin:0'><table width=400 cellpadding=0 cellspacing=0><tr>\
            <td width='50%'><div style='height:10px;background:#ff0000'></div></td><td width='50%' style='line-height:10px'>x</td></tr></table></body>";
        let p = worker.render(83, split.into(), original()).unwrap();
        assert_eq!(pixel(&p, 190, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(&p, 210, 5)[0..3], [0, 0, 0], "second column starts at 200");
    }

    #[test]
    fn mobile_stacked_cells_stack() {
        let html = "<style>td.s { display: block }</style><body style='margin:0'><table width=300 cellpadding=0 cellspacing=0><tr>\
            <td class=s><div style='height:40px'>a</div></td><td class=s><div style='height:40px'>b</div></td></tr></table></body>";
        let worker = HtmlWorker::spawn();
        assert_eq!(worker.render(84, html.into(), original()).unwrap().height, 80.0);
    }

    #[test]
    fn inline_buttons_get_their_padding_without_changing_the_line() {
        // An inline link styled as a button: browsers paint its padding around
        // the text (overhanging the line) while the line stays 40px tall
        let html = "<body style='margin:0'><div style='line-height:40px'>\
            <a style='background:#000000;color:#ffffff;padding:10px 30px'>Go</a></div></body>";
        let worker = HtmlWorker::spawn();
        let p = worker.render(85, html.into(), original()).unwrap();
        assert_eq!(p.height, 40.0);
        assert_eq!(pixel(&p, 5, 20), [0, 0, 0, 255], "the left padding is painted");
        // Whatever line height the font itself asks for
        for (n, font) in ["Arial", "Helvetica", "Times New Roman", "Georgia", "Courier New", "Verdana"].iter().enumerate() {
            let html = html.replace("line-height:40px", &format!("line-height:40px;font-family:{font}"));
            assert_eq!(worker.render(850 + n as u64, html.into(), original()).unwrap().height, 40.0, "{font}");
        }
    }

    #[test]
    fn bigger_text_in_an_inline_button_gets_its_own_line_height() {
        let html = "<body style='margin:0'><a style='font-size:0;padding:10px;background:#000'><span style='font-size:20px'>Go</span></a></body>";
        assert_eq!(HtmlWorker::spawn().render(86, html.into(), original()).unwrap().height, 33.0);
    }

    #[test]
    fn data_urls() {
        assert_eq!(decode_data_url("data:text/plain;base64,aGk=").unwrap(), b"hi");
        assert_eq!(decode_data_url("data:,a%20b").unwrap(), b"a b");
    }
}

