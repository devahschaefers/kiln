//! Formulas in answers, typeset. The Markdown view hands each `$…$` and `$$…$$` here;
//! folio-math draws it as an SVG off the main thread, and the picture is kept (one per formula
//! and kind) and served to GPUI as an asset under `math/`. GPUI draws an SVG as a mask in the
//! element's text colour at its on-screen size, so a formula matches its sentence in every look
//! and stays crisp at every zoom. Until a formula is ready it shows as plain text; one that
//! can't be read shows its source.

use gpui_kit::component::text::{markdown_ast::Node, InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use gpui_kit::*;
use std::borrow::Cow;
use std::collections::HashMap;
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

/// How many formulas are drawn, couldn't be, and are being drawn (for the dev steps)
pub fn stats() -> (usize, usize, usize) {
    let Ok(c) = cache().lock() else { return (0, 0, 0) };
    let n = |f: fn(&Slot) -> bool| c.slots.values().filter(|s| f(s)).count();
    (n(|s| matches!(s, Slot::Ready { .. })), n(|s| matches!(s, Slot::Failed)), n(|s| matches!(s, Slot::Drawing)))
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
            Slot::Ready { path, width, height, depth } => Some(
                InlineElement::new(
                    svg().flex_none().path(path).w(px(width * size)).h(px((height + depth) * size)).text_color(ctx.text_style().color),
                )
                .with_baseline(px(height * size)),
            ),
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
        let body = match slot {
            Some(Slot::Ready { path, width, height, depth }) => {
                svg().flex_none().path(path).w(px(width * size)).h(px((height + depth) * size)).text_color(color).into_any_element()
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
        div()
            .id(id)
            .w_full()
            .overflow_x_scroll()
            .py(px(size * 0.35))
            .flex()
            .child(div().mx_auto().flex_none().child(body))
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
