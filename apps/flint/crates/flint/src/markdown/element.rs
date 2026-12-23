//! Draws the message body: code blocks, quote bars and rules, the selection,
//! the text of the lines in view, and the caret.

use super::editor::BodyEditor;
use super::layout::{LineLook, Look, CODE_PAD};
use super::parse;
use crate::theme::*;
use gpui_kit::*;
use std::ops::Range;

pub struct EditorElement {
    editor: Entity<BodyEditor>,
}

impl EditorElement {
    pub fn new(editor: Entity<BodyEditor>) -> Self {
        EditorElement { editor }
    }
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = Look;
    type PrepaintState = Option<ShapedLine>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Look) {
        let style = window.text_style();
        let look = Look {
            font: style.font(),
            size: style.font_size.to_pixels(window.rem_size()),
            line_height: window.line_height(),
            color: style.color,
        };
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if self.editor.read(cx).fills() {
            style.size.height = relative(1.).into();
            return (window.request_layout(style, [], cx), look);
        }
        let (editor, measured) = (self.editor.clone(), look.clone());
        let id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => w,
                _ => px(0.),
            });
            let height = editor.update(cx, |e, _| e.lay_out(&measured, width, window));
            size(width, height)
        });
        (id, look)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        look: &mut Look,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<ShapedLine> {
        let hint = self.editor.update(cx, |e, cx| {
            e.lay_out(look, bounds.size.width, window);
            e.settle_scroll(bounds, window, cx);
            e.hint()
        })?;
        let run = TextRun {
            len: hint.len(),
            font: look.font.clone(),
            color: c(DIM).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        Some(window.text_system().shape_line(hint, look.size, &[run], None))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        look: &mut Look,
        hint: &mut Option<ShapedLine>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.editor.read(cx).focus_ref().clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        self.listen_for_drags(window);

        // Room at the sides for a caret or a highlight at the text's edge
        let mask = Bounds::from_corners(bounds.origin - point(px(3.), px(0.)), bounds.bottom_right() + point(px(3.), px(0.)));
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            if let Some(hint) = hint {
                hint.paint(bounds.origin, look.line_height, TextAlign::Left, None, window, cx).ok();
            }
            let editor = self.editor.read(cx);
            let layout = editor.layout();
            let origin = bounds.origin + point(px(0.), editor.scroll_y());
            let visible = layout.visible(-editor.scroll_y(), bounds.size.height - editor.scroll_y());
            let em = look.size;

            paint_code_blocks(editor, visible.clone(), origin, em, window);
            for placed in &layout.lines[visible.clone()] {
                let s = &placed.shaped;
                let top = origin.y + placed.y;
                for q in 0..s.quotes() {
                    let bar = Bounds::new(point(origin.x + em * q as f32, top), size(px(2.), s.height));
                    window.paint_quad(fill(bar, ca(ACCENT, 0.8)));
                }
                if s.draws_rule() {
                    let y = top + s.height / 2.;
                    let line = Bounds::from_corners(point(origin.x + s.x, y), point(bounds.right(), y + px(1.)));
                    window.paint_quad(fill(line, c(RULE_HOVER)));
                }
                for code in s.runs_of(parse::CODE) {
                    for r in s.rects(code) {
                        let inset = r.size.height * 0.12;
                        let r = Bounds::from_corners(r.origin + point(-px(2.), inset), r.bottom_right() + point(px(2.), -inset));
                        window.paint_quad(fill(r + point(origin.x, top), c(EDGE)).corner_radii(px(4.)));
                    }
                }
            }

            let selection = editor.selected_range();
            if !selection.is_empty() {
                for r in layout.rects(editor.doc(), &selection, visible.clone()) {
                    window.paint_quad(fill(r + origin, ca(ACCENT, 0.3)));
                }
            }
            if let Some(marked) = editor.marked() {
                for r in layout.rects(editor.doc(), &marked, visible.clone()) {
                    let line = Bounds::new(r.bottom_left() - point(px(0.), px(3.)), size(r.size.width, px(1.)));
                    window.paint_quad(fill(line + origin, c(STRONG)));
                }
            }

            let caret = editor.shows_caret(window).then(|| layout.caret(editor.doc(), editor.head()) + origin);
            // (Painting text needs the app itself, so the lines are held by count)
            let lines: Vec<_> = layout.lines[visible].iter().map(|l| (l.shaped.clone(), l.y)).collect();
            for (s, y) in lines {
                let top = origin.y + y + s.gap_above;
                if let Some(prefix) = &s.prefix {
                    let at = point(origin.x + s.prefix_x, top);
                    prefix.paint(at, s.row_height, TextAlign::Left, None, window, cx).ok();
                }
                if let Some(text) = &s.text {
                    text.paint(point(origin.x + s.x, top), s.row_height, TextAlign::Left, None, window, cx).ok();
                }
            }
            if let Some(at) = caret {
                let height = at.size.height * 0.8;
                let top = at.top() + (at.size.height - height) / 2.;
                window.paint_quad(fill(Bounds::new(point(at.left() - px(0.5), top), size(px(1.5), height)), c(INK)));
            }
        });
    }
}

impl EditorElement {
    /// A selection goes on being dragged wherever the pointer goes. Always
    /// listening: a quick click is over before the next frame.
    fn listen_for_drags(&self, window: &mut Window) {
        let editor = self.editor.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && editor.read(cx).dragging() {
                editor.update(cx, |e, cx| match ev.pressed_button {
                    Some(MouseButton::Left) => e.mouse_drag(ev.position, cx),
                    // Let go outside the window
                    _ => e.mouse_up(cx),
                });
            }
        });
        let editor = self.editor.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && ev.button == MouseButton::Left && editor.read(cx).dragging() {
                editor.update(cx, |e, cx| e.mouse_up(cx));
            }
        });
    }
}

/// One panel behind each run of code lines, rounded where the block really ends
fn paint_code_blocks(editor: &BodyEditor, visible: Range<usize>, origin: Point<Pixels>, em: Pixels, window: &mut Window) {
    let (doc, layout) = (editor.doc(), editor.layout());
    let block = |ix: usize| match &doc.lines.get(ix)?.kind {
        parse::Kind::Code { block } | parse::Kind::Fence { block, .. } => Some(block.clone()),
        _ => None,
    };
    let mut ix = visible.start;
    while ix < visible.end {
        let Some(this) = block(ix) else {
            ix += 1;
            continue;
        };
        // Back to its first line (the panel's corners are there) and on to its last in view
        let mut first = ix;
        while first > 0 && block(first - 1).as_ref() == Some(&this) {
            first -= 1;
        }
        while ix < visible.end && block(ix).as_ref() == Some(&this) {
            ix += 1;
        }
        let mut last = ix - 1;
        while block(last + 1).as_ref() == Some(&this) {
            last += 1;
        }
        let (top, bottom) = (&layout.lines[first], &layout.lines[last]);
        // One with no fences has no padding of its own
        let pad = if top.shaped.look() == LineLook::Fence { px(0.) } else { em * 0.2 };
        let panel = Bounds::from_corners(
            point(origin.x + top.shaped.x - em * CODE_PAD, origin.y + top.y - pad),
            point(origin.x + layout.width, origin.y + bottom.y + bottom.shaped.height + pad),
        );
        window.paint_quad(quad(panel, px(8.), c(BG), px(1.), c(LINE_STRONG), BorderStyle::Solid));
    }
}
