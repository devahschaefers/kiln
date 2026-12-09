//! Formulas in answers, typeset. The Markdown view hands each `$…$` and `$$…$$` here;
//! folio-math draws it as an SVG off the main thread, and the picture is kept (one per formula
//! and kind) and served to GPUI as an asset under `math/`. GPUI draws an SVG as a mask in the
//! element's text colour at its on-screen size, so a formula matches its sentence in every look
//! and stays crisp at every zoom. Until a formula is ready it shows as plain text; one that
//! can't be read shows its source, as written (`readable`, asked before the Markdown is made).
//!
//! What is actually painted is recorded too (`stats`): a picture the view measured but then
//! drew as text instead (VERIFY-CLEAN B-1) shows up as drawn but not painted.

use gpui_kit::component::text::{markdown_ast::Node, InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use gpui_kit::*;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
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
        if !c.painted.contains(&key) {
            c.painted.insert(key);
        }
    }
}

/// An empty element filling its parent that notes, when painted, that `tex` was painted as
/// a picture
fn paint_mark(tex: &str, display: bool) -> impl IntoElement {
    let key = (tex.to_string(), display);
    canvas(|_, _, _| {}, move |_, _, _, _| painted(key)).absolute().top_0().left_0().size_full()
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

/// A display `natural` px wide in a column `column` px wide: the scale it is drawn at (it
/// shrinks to fit, down to 70%), and whether it still overflows (then it scrolls, with a fade)
pub fn display_fit(natural: f32, column: Option<f32>) -> (f32, bool) {
    let Some(col) = column.filter(|c| natural > *c) else { return (1., false) };
    let k = (col / natural).max(0.7);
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

    fn render_inline(&self, n: &MarkdownNode, ctx: &InlineRenderContext, _window: &mut Window, cx: &mut App) -> Option<InlineElement> {
        let f = n.data::<Formula>()?;
        // Computer Modern sits small beside Inter (its x-height is lower); KaTeX scales by 1.21 for the same reason
        let size = f32::from(ctx.font_size()) * 1.15;
        match lookup(&f.tex, f.display, cx)? {
            Slot::Ready { path, width, height, depth } => {
                // The box runs a pixel past the picture's bottom: the view takes an inline
                // picture only if its baseline is within its box, and a formula with no depth
                // ($x$, $\sigma$, $x^2$) has its baseline exactly at the bottom, which layout's
                // rounding could put a hair below (it then fell back to plain text: B-1)
                let (w, h) = (width * size, (height + depth) * size);
                Some(
                    InlineElement::new(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(w))
                            .h(px(h.ceil() + 1.))
                            .child(svg().flex_none().path(path).w(px(w)).h(px(h)).text_color(ctx.text_style().color))
                            .child(paint_mark(&f.tex, false)),
                    )
                    .with_baseline(px(height * size)),
                )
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
                // Wider than the column: shrink to fit (down to 70%), then scroll
                let (k, over) = display_fit(width * size, column());
                overflow = over;
                let size = size * k;
                div()
                    .relative()
                    .flex_none()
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
        let bg = crate::theme::sidebar_bg();
        div()
            .relative()
            .w_full()
            .child(row)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(28.))
                    .bg(linear_gradient(90., linear_color_stop(crate::theme::alpha(bg, 0.), 0.), linear_color_stop(bg, 1.))),
            )
            .into_any_element()
    }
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
}
