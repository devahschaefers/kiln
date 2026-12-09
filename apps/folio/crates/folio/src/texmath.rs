//! Formulas in answers, typeset. The Markdown view hands each `$…$` and `$$…$$` here;
//! folio-math draws it as an SVG off the main thread, and the picture is kept (one per formula
//! and kind) and served to GPUI as an asset under `math/`. GPUI draws an SVG as a mask in the
//! element's text colour at its on-screen size, so a formula matches its sentence in every look
//! and stays crisp at every zoom. Until a formula is ready it shows as plain text; one that
//! can't be read shows its source, as written (`readable`, asked before the Markdown is made).
//!
//! An inline formula is painted by hand, not by an `svg()` element: GPUI rounds an SVG's box to
//! the device grid on its own, so each formula landed up to a device pixel above or below the
//! line (VERIFY-CLEAN2 B-1). [`inline_svg`] pads the picture so its baseline falls on a whole
//! device pixel, and the paint puts that pixel on the row the text's glyphs use.
//!
//! What is actually painted is recorded too (`stats`, `boxes`): a picture the view measured but
//! then drew as text instead (VERIFY-CLEAN B-1) shows up as drawn but not painted.

use gpui_kit::component::text::{markdown_ast::Node, InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use gpui_kit::*;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// One formula's state
#[derive(Clone)]
enum Slot {
    Drawing,
    Ready { path: SharedString, width: f32, height: f32, depth: f32 },
    Failed,
}

#[derive(Default)]
struct Cache {
    slots: HashMap<(String, bool), Slot>,
    svgs: HashMap<String, Arc<[u8]>>,
    /// Formulas painted as pictures, at least once
    painted: HashSet<(String, bool)>,
    /// Where each inline formula was last painted, in device pixels
    boxes: HashMap<String, Placed>,
    /// Whether a formula can be typeset (asked as answers stream, so kept)
    readable: HashMap<(String, bool), bool>,
}

fn cache() -> &'static Mutex<Cache> {
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// The asset at `path` (`math/<n>.svg`), for Folio's asset source
pub fn asset(path: &str) -> Option<Cow<'static, [u8]>> {
    let c = cache().lock().ok()?;
    c.svgs.get(path).map(|b| Cow::Owned(b.to_vec()))
}

/// What the dev steps report about formulas
pub struct Stats {
    /// Pictures made
    pub drawn: usize,
    /// Read, but no picture could be made (their source shows)
    pub failed: usize,
    pub drawing: usize,
    /// Pictures painted on screen
    pub painted: usize,
    /// Pictures made but never painted (shown some other way): their TeX
    pub unpainted: Vec<String>,
    /// Formulas that can't be read, shown as their source
    pub source: usize,
}

pub fn stats() -> Stats {
    let Ok(c) = cache().lock() else { return Stats { drawn: 0, failed: 0, drawing: 0, painted: 0, unpainted: Vec::new(), source: 0 } };
    let n = |f: fn(&Slot) -> bool| c.slots.values().filter(|s| f(s)).count();
    let ready = c.slots.iter().filter(|(_, s)| matches!(s, Slot::Ready { .. }));
    let mut unpainted: Vec<String> = ready.filter(|(k, _)| !c.painted.contains(*k)).map(|(k, _)| k.0.clone()).collect();
    unpainted.sort();
    Stats {
        drawn: n(|s| matches!(s, Slot::Ready { .. })),
        failed: n(|s| matches!(s, Slot::Failed)),
        drawing: n(|s| matches!(s, Slot::Drawing)),
        painted: c.painted.len(),
        unpainted,
        source: c.readable.values().filter(|ok| !**ok).count(),
    }
}

/// Whether `tex` can be typeset (folio-math reads and lays it out); remembered
pub fn readable(tex: &str, display: bool) -> bool {
    let key = (tex.to_string(), display);
    if let Some(ok) = cache().lock().ok().and_then(|c| c.readable.get(&key).copied()) {
        return ok;
    }
    let ok = folio_math::readable(tex, display);
    if let Ok(mut c) = cache().lock() {
        c.readable.insert(key, ok);
    }
    ok
}

fn painted(key: (String, bool)) {
    if let Ok(mut c) = cache().lock() {
        c.painted.insert(key);
    }
}

/// An inline formula as painted, in device pixels from the window's top left: its picture's
/// box, and the row its baseline sits on (the text's baseline row)
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}

/// Where each inline formula was last painted, by its TeX (for `script/check-baseline`)
pub fn boxes() -> Vec<(String, Placed)> {
    let Ok(c) = cache().lock() else { return Vec::new() };
    let mut v: Vec<_> = c.boxes.iter().map(|(k, p)| (k.clone(), *p)).collect();
    v.sort_by(|a, b| (a.1.top, a.1.left).partial_cmp(&(b.1.top, b.1.left)).unwrap_or(std::cmp::Ordering::Equal));
    v
}

/// GPUI's rounding of a position to the device grid (a glyph's baseline goes to this row)
fn device_round(v: f32) -> f32 {
    (v.abs() - 0.5).ceil().copysign(v)
}

/// A formula's metrics on the device grid at `em` device pixels per em: its picture's width,
/// the rows above its baseline and the rows below (each whole, so the baseline is a row edge)
fn grid(width: f32, height: f32, depth: f32, em: f32) -> (f32, f32, f32) {
    ((width * em).ceil().max(1.), (height * em).ceil().max(0.), (depth * em).ceil().max(0.))
}

/// `svg` (folio-math's: a viewBox of `width` × (`height` + `depth`) em at 64 units an em, the
/// baseline `height` em down) on a canvas of whole device pixels at `em` device pixels per em,
/// with its baseline on a pixel edge: padded above to the next whole row, below and to the right
/// likewise. GPUI then draws it pixel for pixel (its rasteriser keeps the aspect from the width,
/// and centres the picture in its box; a quarter pixel more height keeps the truncated height
/// whole without moving anything).
pub fn inline_svg(svg: &str, width: f32, height: f32, depth: f32, em: f32) -> Option<String> {
    let (w, above, below) = grid(width, height, depth, em);
    let body = &svg[svg.find('>')? + 1..];
    let unit = 64. / em;
    let h = above + below + 0.25;
    let mut out = String::with_capacity(svg.len() + 32);
    let _ = write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 {} {} {}" width="{w}" height="{h}">"#,
        -(above - height * em) * unit,
        w * unit,
        h * unit,
    );
    out.push_str(body);
    Some(out)
}

/// The picture of `base` (a cached formula's path) padded for `em` device pixels an em: made
/// once, then served like the rest
fn grid_variant(base: &str, width: f32, height: f32, depth: f32, em: f32) -> Option<SharedString> {
    let path = format!("{}@{:08x}.svg", base.trim_end_matches(".svg"), em.to_bits());
    let mut c = cache().lock().ok()?;
    if !c.svgs.contains_key(&path) {
        let svg = std::str::from_utf8(c.svgs.get(base)?).ok()?;
        let padded = inline_svg(svg, width, height, depth, em)?;
        c.svgs.insert(path.clone(), Arc::from(padded.into_bytes()));
    }
    Some(path.into())
}

/// An inline formula's picture, filling its parent, whose top is `baseline` px above the
/// line's baseline: painted with its baseline on the device row the text's glyphs use
#[allow(clippy::too_many_arguments)]
fn inline_picture(tex: &str, path: SharedString, width: f32, height: f32, depth: f32, size: f32, baseline: f32, color: Hsla) -> impl IntoElement {
    let tex = tex.to_string();
    canvas(
        |_, _, _| {},
        move |b, _, window, cx| {
            let s = window.scale_factor();
            let em = size * s;
            let (w, above, below) = grid(width, height, depth, em);
            let row = device_round((f32::from(b.top()) + baseline) * s);
            let (left, top) = (device_round(f32::from(b.left()) * s), row - above);
            let Some(p) = grid_variant(&path, width, height, depth, em) else { return };
            let at = Bounds::new(point(px(left / s), px(top / s)), gpui_kit::size(px(w / s), px((above + below).max(1.) / s)));
            if let Err(e) = window.paint_svg(at, p, None, TransformationMatrix::unit(), color, cx) {
                log::debug!("formula not painted ({e}): {tex}");
                return;
            }
            if let Ok(mut c) = cache().lock() {
                c.painted.insert((tex.clone(), false));
                c.boxes.insert(tex, Placed { left, top, width: w, height: above + below, baseline: row });
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// An empty element filling its parent that notes, when painted, that `tex` was painted as
/// a picture
fn paint_mark(tex: &str, display: bool) -> impl IntoElement {
    let key = (tex.to_string(), display);
    canvas(|_, _, _| {}, move |_, _, _, _| painted(key)).absolute().top_0().left_0().size_full()
}

/// A drag over the answers: where it was pressed, where the pointer is now (window px), and
/// whether the button is still down
type Drag = (Point<Pixels>, Point<Pixels>, bool);

thread_local! {
    /// The displays as last painted: where (window px) and their TeX
    static DISPLAYS: std::cell::RefCell<Vec<(Bounds<Pixels>, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The drag over the answers, if any
    static DRAG: std::cell::Cell<Option<Drag>> = const { std::cell::Cell::new(None) };
}

/// The answers are being drawn again: the displays painted from now on are the ones on screen
pub fn forget_displays() {
    DISPLAYS.with_borrow_mut(Vec::clear);
}

/// The pointer went down over the answers (a new drag, or a click)
pub fn drag_press(at: Point<Pixels>) {
    DRAG.set(Some((at, at, true)));
}

/// The pointer moved (`down`: with the button held) or came up
pub fn drag_to(at: Point<Pixels>, down: bool) {
    if let Some((from, _, true)) = DRAG.get() {
        DRAG.set(Some((from, at, down)));
    }
}

/// The rows the drag swept over (window px, top and bottom), once it has moved enough to be one
fn drag_span() -> Option<(Pixels, Pixels)> {
    let (a, b, _) = DRAG.get()?;
    let moved = (f32::from(a.x - b.x)).hypot(f32::from(a.y - b.y)) > 3.;
    moved.then(|| (a.y.min(b.y), a.y.max(b.y)))
}

/// Whether a display painted at `b` lies in the drag
fn swept(b: Bounds<Pixels>) -> bool {
    drag_span().is_some_and(|(top, bottom)| b.bottom() > top && b.top() < bottom)
}

/// The displays the last drag swept over, top to bottom, as their TeX, and whether each holds the
/// drag's top end (the selection starts in it) (VERIFY-CLEAN5 L-4: the view's own copy leaves out
/// a display the selection starts or ends in, and a drag over a display alone copies nothing)
pub fn swept_displays() -> Vec<(String, bool)> {
    let Some((top, _)) = drag_span() else { return Vec::new() };
    let mut out: Vec<(Pixels, String, bool)> =
        DISPLAYS.with_borrow(|d| d.iter().filter(|(b, _)| swept(*b)).map(|(b, t)| (b.top(), t.clone(), b.top() <= top)).collect());
    out.sort_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)));
    out.dedup_by(|a, b| a.1 == b.1);
    out.into_iter().map(|(_, t, first)| (t, first)).collect()
}

/// The displays as last painted (window px) and their TeX, for the dev steps
pub fn displays_painted() -> Vec<(Bounds<Pixels>, String)> {
    DISPLAYS.with_borrow(Clone::clone)
}

/// A display's own canvas: notes where it is painted and, when a drag sweeps over it, tints it
/// as selected text is tinted (the view draws no selection over a picture)
fn display_selection(tex: &str) -> impl IntoElement {
    let tex = tex.to_string();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            DISPLAYS.with_borrow_mut(|d| d.push((bounds, tex.clone())));
            let live = DRAG.get().is_some_and(|d| d.2) || gpui_kit::base::TextSelection::has_selection(window, cx);
            if live && swept(bounds) {
                window.paint_quad(fill(bounds, crate::theme::alpha(crate::theme::accent(), 0.22)));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// How wide the answers' column is now (px), so a display can fit itself to it
static COLUMN: AtomicU32 = AtomicU32::new(0);

pub fn set_column(w: Pixels) {
    COLUMN.store(f32::from(w).to_bits(), Ordering::Relaxed);
}

fn column() -> Option<f32> {
    let w = f32::from_bits(COLUMN.load(Ordering::Relaxed));
    (w > 1.).then_some(w)
}

/// The least a formula wider than its column shrinks to: about the text's own size (a display is
/// drawn at 1.2 em, an inline one at 1.15). Smaller, a formula is hard to read, and its cut edge
/// with a fade reads well enough (VERIFY-CLEAN5 N-4: GAN's minimax and PPO's L^CLIP came out at
/// 70% and were hard to read)
const LEAST_FIT: f32 = 0.87;

/// A formula `natural` px wide in a column `column` px wide: the scale it is drawn at (it
/// shrinks to fit, down to [`LEAST_FIT`]), and whether it still overflows (then it scrolls,
/// with a fade)
pub fn display_fit(natural: f32, column: Option<f32>) -> (f32, bool) {
    let Some(col) = column.filter(|c| natural > *c) else { return (1., false) };
    let k = (col / natural).max(LEAST_FIT);
    (k, natural * k > col + 0.5)
}

/// The formula's picture, or None while it's drawn (started now if it wasn't) or if it can't be
fn lookup(tex: &str, display: bool, cx: &mut App) -> Option<Slot> {
    let key = (tex.to_string(), display);
    {
        let mut c = cache().lock().ok()?;
        if let Some(s) = c.slots.get(&key) {
            return Some(s.clone());
        }
        c.slots.insert(key.clone(), Slot::Drawing);
    }
    let job = cx.background_executor().spawn(async move {
        let drawn = folio_math::render(&key.0, key.1);
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        let slot = match drawn {
            Ok(f) => {
                let path = format!("math/{}.svg", c.svgs.len());
                c.svgs.insert(path.clone(), Arc::from(f.svg.into_bytes()));
                Slot::Ready { path: path.into(), width: f.width, height: f.height, depth: f.depth }
            }
            Err(e) => {
                log::debug!("formula not drawn ({e}): {}", key.0);
                Slot::Failed
            }
        };
        c.slots.insert(key, slot);
    });
    cx.spawn(async move |cx| {
        job.await;
        cx.update(|cx| cx.refresh_windows());
    })
    .detach();
    Some(Slot::Drawing)
}

/// The view's text colour and size, as the Markdown view sets them for its blocks
fn surrounding(window: &Window) -> (Hsla, Pixels) {
    let t = window.text_style();
    (t.color, t.font_size.to_pixels(window.rem_size()))
}

/// What a node carries: the TeX, and whether it's a display
struct Formula {
    tex: String,
    display: bool,
}

fn node(name: &'static str, tex: &str, display: bool, cx: &MarkdownParseContext<'_>, n: &Node) -> MarkdownNode {
    let source = cx.node_source(n).map(str::to_string).unwrap_or_else(|| if display { format!("$${tex}$$") } else { format!("${tex}$") });
    MarkdownNode::new(name, Formula { tex: tex.to_string(), display })
        .text(folio_core::ai::math::tex(tex))
        .markdown(source)
        .accessibility_label(folio_core::ai::math::tex(tex))
}

/// `$…$`: a picture in the line, on the text's baseline
pub struct InlineMath;

impl MarkdownPlugin for InlineMath {
    fn name(&self) -> &str {
        "folio-math"
    }

    fn parse(&self, n: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineMath(m) = n else { return None };
        Some(node("folio-math", &m.value, false, cx, n))
    }

    fn render_inline(&self, n: &MarkdownNode, ctx: &InlineRenderContext, window: &mut Window, cx: &mut App) -> Option<InlineElement> {
        let f = n.data::<Formula>()?;
        // Computer Modern sits small beside Inter (its x-height is lower); KaTeX scales by 1.21 for the same reason
        let font = f32::from(ctx.font_size());
        let size = font * 1.15;
        let color = ctx.text_style().color;
        match lookup(&f.tex, f.display, cx)? {
            Slot::Ready { path, width, height, depth } => {
                // Wider than the column (less a space, so the words after it don't start the
                // next line with one): shrink, down to about the text's size; past that, a column-wide strip that
                // scrolls sideways, its cut edge fading (VERIFY-CLEAN2 M-4)
                let col = column().map(|c| c - font * 0.3);
                let (k, over) = display_fit(width * size, col);
                let size = size * k;
                // The box runs a pixel past the picture's bottom: the view takes an inline
                // picture only if its baseline is within its box, and a formula with no depth
                // ($x$, $\sigma$, $x^2$) has its baseline exactly at the bottom, which layout's
                // rounding could put a hair below (it then fell back to plain text: B-1)
                // The baseline is a whole number of device pixels down the box: layout puts the
                // box's top on the device grid, so the baseline lands on the line's own row
                // whatever the formula's height (VERIFY-CLEAN2 B-1)
                let s = window.scale_factor();
                let (w, h, base) = (width * size, (height + depth) * size, (height * size * s).round() / s);
                let picture = div()
                    .relative()
                    .flex_none()
                    .w(px(w))
                    .h(px(h.ceil() + 1.))
                    .child(inline_picture(&f.tex, path, width, height, depth, size, base, color));
                let element = match col.filter(|_| over) {
                    Some(col) => {
                        let bg = crate::theme::sidebar_bg();
                        div()
                            .relative()
                            .flex_none()
                            .w(px(col))
                            .h(px(h.ceil() + 1.))
                            .child(div().id(SharedString::from(format!("imath-{:x}", fxhash(&f.tex)))).size_full().overflow_x_scroll().child(picture))
                            .child(fade(bg))
                            .into_any_element()
                    }
                    None => picture.into_any_element(),
                };
                Some(InlineElement::new(element).with_baseline(px(base)))
            }
            // Plain text until it's drawn
            Slot::Drawing => None,
            Slot::Failed => Some(InlineElement::new(div().text_color(ctx.text_style().color).child(n.as_markdown().to_string()))),
        }
    }
}

/// `$$…$$`: a picture on lines of its own, centred, scrolling sideways when wider than the panel
pub struct DisplayMath;

impl MarkdownPlugin for DisplayMath {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "folio-math-display"
    }

    fn parse(&self, n: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Math(m) = n else { return None };
        Some(node("folio-math-display", &m.value, true, cx, n))
    }

    fn render(&self, n: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (color, size) = surrounding(window);
        let size = f32::from(size) * 1.2;
        let Some(f) = n.data::<Formula>() else { return div().into_any_element() };
        let slot = lookup(&f.tex, f.display, cx);
        let mut overflow = false;
        let body = match slot {
            Some(Slot::Ready { path, width, height, depth }) => {
                // Wider than the column: shrink to fit (down to about the text's size), then scroll
                let (k, over) = display_fit(width * size, column());
                overflow = over;
                let size = size * k;
                div()
                    .relative()
                    .flex_none()
                    .child(display_selection(&f.tex))
                    .child(svg().flex_none().path(path).w(px(width * size)).h(px((height + depth) * size)).text_color(color))
                    .child(paint_mark(&f.tex, true))
                    .into_any_element()
            }
            Some(Slot::Failed) => div()
                .font_family(crate::theme::MONO)
                .text_size(px(size * 0.86))
                .text_color(color)
                .child(n.as_markdown().to_string())
                .into_any_element(),
            // Drawing: the plain reading, for the moment it takes
            _ => div().text_color(color).child(n.as_text().to_string()).into_any_element(),
        };
        let id = SharedString::from(format!("math-{:x}", fxhash(&f.tex)));
        let row = div().id(id).w_full().overflow_x_scroll().py(px(size * 0.35)).flex().child(div().mx_auto().flex_none().child(body));
        if !overflow {
            return row.into_any_element();
        }
        // Still too wide: it scrolls, and its cut edge fades so the cut reads as more to come
        div().relative().w_full().child(row).child(fade(crate::theme::sidebar_bg())).into_any_element()
    }
}

/// The right edge of a formula cut by its column, fading into `bg`
fn fade(bg: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(px(28.))
        .bg(linear_gradient(90., linear_color_stop(crate::theme::alpha(bg, 0.), 0.), linear_color_stop(bg, 1.)))
}

fn fxhash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_drawn_formula_is_served_as_an_asset() {
        let f = folio_math::render(r"\frac{a}{b}", false).unwrap();
        let mut c = super::cache().lock().unwrap();
        c.svgs.insert("math/test.svg".into(), std::sync::Arc::from(f.svg.into_bytes()));
        drop(c);
        let got = super::asset("math/test.svg").unwrap();
        assert!(std::str::from_utf8(&got).unwrap().contains("<path"));
        assert!(super::asset("math/missing.svg").is_none());
    }

    /// The padded picture's baseline falls on a whole device pixel, at 1x, 2x and in between,
    /// with the formula's ink inside the canvas (VERIFY-CLEAN2 B-1)
    #[test]
    fn an_inline_picture_has_its_baseline_on_a_device_pixel() {
        for tex in ["x", r"\sigma", "n", "H", r"\mathbb{R}", "1", r"\hat{x}", "x^2", r"\alpha", r"\infty", r"\frac{a}{b}"] {
            let f = folio_math::render(tex, false).unwrap();
            for scale in [1., 1.25, 1.5, 2.] {
                let em = 13.5 * 1.15 * scale;
                let svg = super::inline_svg(&f.svg, f.width, f.height, f.depth, em).unwrap();
                let vb: Vec<f32> = svg.split("viewBox=\"").nth(1).unwrap().split('"').next().unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
                let attr = |name: &str| -> f32 { svg.split(&format!(" {name}=\"")).nth(1).unwrap().split('"').next().unwrap().parse().unwrap() };
                let (w, h) = (attr("width"), attr("height"));
                // Whole pixels across, and a quarter pixel over whole pixels down
                assert_eq!(w, w.round(), "{tex} at {scale}x: width {w}");
                assert!((h - h.floor() - 0.25).abs() < 1e-4, "{tex} at {scale}x: height {h}");
                // The same units per pixel both ways, so nothing is stretched
                assert!((vb[2] / w - vb[3] / h).abs() < 1e-4, "{tex} at {scale}x: aspect");
                let per_px = vb[2] / w;
                // The baseline (64 units an em, f.height em down) is on a pixel edge
                let baseline = (f.height * 64. - vb[1]) / per_px;
                assert!((baseline - baseline.round()).abs() < 1e-3, "{tex} at {scale}x: baseline at {baseline} px");
                // and the ink is all on the canvas
                assert!(vb[1] <= 1e-4 && vb[1] + vb[3] >= (f.height + f.depth) * 64. - 1e-3, "{tex} at {scale}x: cut");
                assert!(vb[2] >= f.width * 64. - 1e-3, "{tex} at {scale}x: cut on the right");
            }
        }
    }

    /// VERIFY-CLEAN4 M-1: every formula in the corpus (ML, physics, statistics; words for
    /// variables) typesets with RaTeX and comes out of an answer as a display, never as its source
    #[test]
    fn the_formula_corpus_typesets() {
        use folio_core::ai::math;
        let corpus = include_str!("../../folio-core/src/ai/corpus/formulas.tex");
        let mut n = 0;
        for f in corpus.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('%')) {
            assert!(folio_math::readable(f, true), "RaTeX can't read {f:?}");
            assert!(folio_math::render(f, true).is_ok_and(|d| d.svg.contains("<path")), "{f:?} isn't drawn");
            for md in [format!("$$\n{f}\n$$"), format!("The loss \\[ {f} \\] is minimised."), format!("$$ {f} $$")] {
                let out = math::render_checked(&md, false, &folio_math::readable);
                assert!(out.contains(&format!("$$\n{f}\n$$")) && !out.contains('`'), "{md:?} became {out:?}");
            }
            n += 1;
        }
        assert!(n >= 30, "{n} formulas");
    }

    /// VERIFY-CLEAN5: the verifier's own corpus (displays from papers, inline formulas, italic
    /// products, worded formulas) typesets whole: nothing shown as source, every formula drawn
    #[test]
    fn the_verifiers_corpus_typesets() {
        use folio_core::ai::{math, md};
        let answer = include_str!("../../folio-core/src/ai/corpus/verify5.md");
        let out = math::render_checked(answer, false, &folio_math::readable);
        assert!(!out.contains('`'), "something shows as source: {out}");
        let (mut displays, mut inline) = (0, 0);
        let root = md::parse(&out).unwrap();
        md::walk(&root, &mut |n| {
            let (tex, display) = match n {
                md::mdast::Node::Math(m) => (m.value.clone(), true),
                md::mdast::Node::InlineMath(m) => (m.value.clone(), false),
                _ => return,
            };
            assert!(folio_math::render(&tex, display).is_ok_and(|f| f.svg.contains("<path")), "{tex:?} isn't drawn");
            if display {
                displays += 1;
            } else {
                inline += 1;
            }
        });
        assert_eq!((displays, inline), (22, 19));
    }

    #[test]
    fn device_rounding_matches_gpui() {
        assert_eq!(super::device_round(2.5), 2.);
        assert_eq!(super::device_round(2.51), 3.);
        assert_eq!(super::device_round(-2.5), -2.);
        assert_eq!(super::device_round(7.), 7.);
    }
}
