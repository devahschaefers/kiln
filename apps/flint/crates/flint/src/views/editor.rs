//! The compose editor shared by the reply composer and New Message: a text
//! area holding Markdown, the glyph toolbar above it, and the `/` insert
//! menu. The toolbar writes Markdown (`# `, `- `, `1. `, `> `, fences, `**bold**`), which the text area
//! shows formatted (`crate::markdown`) and sending converts to the text/html part (see util::mailhtml).

use crate::markdown::BodyEditor;
use crate::theme::*;
use gpui_kit::*;
use crate::zoom::px;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOp {
    Paragraph,
    Heading,
    Subheading,
    Bold,
    Italic,
    Underline,
    Bullets,
    Numbers,
    Quote,
    Code,
    Link,
    Image,
}

const LINE_PREFIXES: [&str; 8] = ["### ", "## ", "# ", "- ", "* ", "+ ", "> ", "#### "];

/// The line without any block marker ("## ", "- ", "3. ", "> ")
fn strip_block_prefix(line: &str) -> &str {
    let line = line.trim_start_matches(' ');
    for p in LINE_PREFIXES {
        if let Some(rest) = line.strip_prefix(p) {
            return rest;
        }
    }
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        if let Some(rest) = line[digits..].strip_prefix(". ") {
            return rest;
        }
    }
    line
}

fn current_line(text: &str, cursor: usize) -> (usize, usize) {
    let cursor = cursor.min(text.len());
    let start = text[..cursor].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = text[cursor..].find('\n').map(|i| cursor + i).unwrap_or(text.len());
    (start, end)
}

/// Is the caret's line exactly "/" (the insert menu's trigger)?
pub fn slash_active(state: &BodyEditor) -> bool {
    let text = state.value();
    let (s, e) = current_line(&text, state.cursor());
    &text[s..e] == "/"
}

/// The lines a selection touches with `prefix` on each (numbered on, for a
/// numbered list), or without it when they all have it. Blank lines between
/// others are left alone.
fn with_line_prefix(lines: &str, prefix: &str) -> String {
    let numbered = prefix == "1. ";
    let has = |line: &str| {
        let stripped = strip_block_prefix(line);
        let marker = line[..line.len() - stripped.len()].trim_start_matches(' ');
        !marker.is_empty() && if numbered { marker.starts_with(|c: char| c.is_ascii_digit()) } else { marker == prefix }
    };
    let several = lines.contains('\n');
    let skip = |line: &str| several && line.trim().is_empty();
    let off = !prefix.is_empty() && lines.split('\n').filter(|l| !skip(l)).all(has);
    let mut n = 0;
    let done: Vec<String> = lines
        .split('\n')
        .map(|line| {
            let stripped = strip_block_prefix(line);
            if skip(line) {
                line.to_string()
            } else if off {
                stripped.to_string()
            } else if numbered {
                n += 1;
                format!("{n}. {stripped}")
            } else {
                format!("{prefix}{stripped}")
            }
        })
        .collect();
    done.join("\n")
}

fn set_line_prefix(state: &mut BodyEditor, prefix: &str, cx: &mut Context<BodyEditor>) {
    let text = state.value();
    let selection = state.selected_range();
    let start = current_line(&text, selection.start).0;
    let end = current_line(&text, selection.end).1;
    let new = with_line_prefix(&text[start..end], prefix);
    let after = start + new.len();
    // One line: the caret keeps its place in the text. Several stay selected.
    let select = if text[start..end].contains('\n') {
        start..after
    } else {
        let caret = after - (end - state.cursor()).min(strip_block_prefix(&new).len());
        caret..caret
    };
    state.replace_range(start..end, new, select, cx);
}

pub fn apply(state: &Entity<BodyEditor>, op: EditOp, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| {
        match op {
            EditOp::Paragraph => set_line_prefix(s, "", cx),
            EditOp::Heading => set_line_prefix(s, "# ", cx),
            EditOp::Subheading => set_line_prefix(s, "## ", cx),
            EditOp::Bullets => set_line_prefix(s, "- ", cx),
            EditOp::Numbers => set_line_prefix(s, "1. ", cx),
            EditOp::Quote => set_line_prefix(s, "> ", cx),
            EditOp::Bold => s.wrap("**", "**", cx),
            EditOp::Italic => s.wrap("*", "*", cx),
            EditOp::Underline => s.wrap("<u>", "</u>", cx),
            EditOp::Code => {
                // Fences sit on lines of their own; the caret goes between them
                let range = s.selected_range();
                let text = s.value();
                let selected = &text[range.clone()];
                let before = if text[..range.start].is_empty() || text[..range.start].ends_with('\n') { "```\n" } else { "\n```\n" };
                let after = if text[range.end..].starts_with('\n') { "\n```" } else { "\n```\n" };
                let start = range.start + before.len();
                let select = start..start + selected.len();
                s.replace_range(range.clone(), format!("{before}{selected}{after}"), select, cx);
            }
            EditOp::Link => {
                let range = s.selected_range();
                let text = s.value();
                let selected = &text[range.clone()];
                let label = if selected.is_empty() { "link" } else { selected };
                // Ready for the address to be typed after `https://`
                let at = range.start + label.len() + "[](https://".len();
                s.replace_range(range.clone(), format!("[{label}](https://)"), at..at, cx);
            }
            EditOp::Image => s.insert("\n[image]\n", window, cx),
        }
        s.focus(window, cx);
    });
}

/// Replace the "/" line with the chosen block
pub fn apply_slash(state: &Entity<BodyEditor>, op: EditOp, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| {
        let (start, end) = current_line(&s.value(), s.cursor());
        let replacement = match op {
            EditOp::Heading => "# ",
            EditOp::Bullets => "- ",
            EditOp::Quote => "> ",
            EditOp::Code => "```\n\n```",
            EditOp::Image => "[image]\n",
            _ => "",
        };
        let at = start + if op == EditOp::Code { 4 } else { replacement.len() };
        s.replace_range(start..end, replacement.to_string(), at..at, cx);
        s.focus(window, cx);
    });
}

fn chip(id: impl Into<ElementId>, label: impl IntoElement, state: Entity<BodyEditor>, op: EditOp) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(30.))
        .min_w(px(30.))
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|s| s.bg(ca(INK, 0.1)).text_color(c(INK)))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.prevent_default();
            apply(&state, op, window, cx);
        })
        .child(label)
}

fn divider() -> Div {
    div().mx(px(5.)).h(px(16.)).w(px(1.)).bg(c(EDGE))
}

/// Persistent formatting toolbar: glyphs, not icons
pub fn toolbar(prefix: &'static str, state: &Entity<BodyEditor>) -> Div {
    let bold = |s: &'static str| div().font_weight(FontWeight::BOLD).child(s);
    let s = || state.clone();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.))
        .text_size(px(13.))
        .text_color(c(DIM))
        .child(chip((prefix, 0usize), "¶", s(), EditOp::Paragraph))
        .child(chip((prefix, 1usize), bold("H1"), s(), EditOp::Heading))
        .child(chip((prefix, 2usize), bold("H2"), s(), EditOp::Subheading))
        .child(divider())
        .child(chip((prefix, 3usize), bold("B"), s(), EditOp::Bold))
        .child(chip((prefix, 4usize), div().italic().font_family("Georgia").child("I"), s(), EditOp::Italic))
        .child(chip((prefix, 5usize), div().underline().child("U"), s(), EditOp::Underline))
        .child(divider())
        .child(chip((prefix, 6usize), "≡", s(), EditOp::Bullets))
        .child(chip((prefix, 7usize), "1.", s(), EditOp::Numbers))
        .child(divider())
        .child(chip((prefix, 8usize), "❝", s(), EditOp::Quote))
        .child(chip((prefix, 9usize), "</>", s(), EditOp::Code))
        .child(divider())
        .child(chip((prefix, 10usize), div().underline().child("a"), s(), EditOp::Link))
        .child(chip((prefix, 11usize), "▣", s(), EditOp::Image))
}

/// The `/` menu, under the line it was typed on and over everything else:
/// shown while the caret's line is exactly "/"
pub fn slash_menu(prefix: &'static str, state: &Entity<BodyEditor>) -> Div {
    let panel = slash_panel(prefix, state).into_any_element();
    div().absolute().top_0().left_0().child(deferred(AtCaret { editor: state.clone(), panel }).with_priority(3))
}

/// A panel under the caret, or above it when there is no room below
struct AtCaret {
    editor: Entity<BodyEditor>,
    panel: AnyElement,
}

/// Where a panel goes for a caret, all in the window's coordinates
fn beside(caret: Bounds<Pixels>, panel: Size<Pixels>, window: Size<Pixels>, gap: Pixels) -> Point<Pixels> {
    let zero = gpui_kit::px(0.);
    let below = caret.bottom() + gap;
    let above = caret.top() - gap - panel.height;
    let last = window.height - gap - panel.height;
    let y = if below <= last {
        below
    } else if above >= gap {
        above
    } else {
        last.max(zero)
    };
    point(caret.left().min(window.width - gap - panel.width).max(zero), y)
}

impl IntoElement for AtCaret {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for AtCaret {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, LayoutId) {
        let panel = self.panel.request_layout(window, cx);
        let style = Style { position: Position::Absolute, ..Style::default() };
        (window.request_layout(style, [panel], cx), panel)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        panel: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Deferred, so the editor has its place in this frame already
        let caret = self.editor.read(cx).caret_in_window();
        let at = beside(caret, window.layout_bounds(*panel).size, window.viewport_size(), px(4.));
        let offset = at - bounds.origin;
        window.with_element_offset(point(offset.x.round(), offset.y.round()), |window| self.panel.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.panel.paint(window, cx);
    }
}

fn slash_panel(prefix: &'static str, state: &Entity<BodyEditor>) -> kiln_ui::PopoverPanel {
    let items: [(&str, &str, EditOp); 5] = [
        ("Heading", "H1", EditOp::Heading),
        ("Bulleted list", "≡", EditOp::Bullets),
        ("Quote", "❝", EditOp::Quote),
        ("Code block", "</>", EditOp::Code),
        ("Image", "▣", EditOp::Image),
    ];
    let mut panel = crate::views::widgets::popover_panel(200.).child(
        crate::views::widgets::popover_label("Insert"),
    );
    for (i, (label, glyph, op)) in items.into_iter().enumerate() {
        let state = state.clone();
        panel = panel.child(
            div()
                .id((prefix, 100 + i))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(16.))
                .py(px(6.))
                .cursor_pointer()
                .text_size(px(13.5))
                .text_color(c(BODY))
                .hover(|s| s.bg(c(HOVER_STRONG)).text_color(c(INK)))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    window.prevent_default();
                    apply_slash(&state, op, window, cx);
                })
                .child(div().w(px(24.)).flex_shrink_0().text_size(px(12.)).text_color(c(QUIET)).child(glyph))
                .child(label),
        );
    }
    panel
}

/// The text area itself, styled like the `.rt-editor` surface
pub fn editor_surface(state: &Entity<BodyEditor>) -> Div {
    div()
        .px(px(16.))
        .pt(px(8.))
        .pb(px(14.))
        .text_size(px(14.5))
        .line_height(px(24.))
        .text_color(c(BODY))
        .child(BodyEditor::area(state, false))
}

/// `editor_surface` for a fixed area: the text fills its parent and scrolls itself
pub fn editor_surface_fill(state: &Entity<BodyEditor>) -> Div {
    div()
        .size_full()
        .px(px(16.))
        .pt(px(8.))
        .pb(px(14.))
        .text_size(px(14.5))
        .line_height(px(24.))
        .text_color(c(BODY))
        .child(BodyEditor::area(state, true))
}

pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

pub fn hint(word_count: Option<usize>) -> String {
    let words = match word_count {
        Some(n) if n > 0 => format!("{n} {} · ", if n == 1 { "word" } else { "words" }),
        _ => String::new(),
    };
    format!("{words}# heading · / commands · ⌘↵ send")
}

#[cfg(test)]
mod tests {
    use super::{beside, current_line, strip_block_prefix, with_line_prefix};
    use gpui_kit::{point, px, size, Bounds};

    #[test]
    fn the_menu_stays_in_the_window_and_off_the_line() {
        let window = size(px(800.), px(600.));
        let panel = size(px(200.), px(180.));
        let at = |x: f32, y: f32| beside(Bounds::new(point(px(x), px(y)), size(px(0.), px(24.))), panel, window, px(4.));
        assert_eq!(at(50., 100.), point(px(50.), px(128.)));
        assert_eq!(at(50., 500.), point(px(50.), px(316.)), "no room below: above");
        assert_eq!(at(700., 100.).x, px(596.));
        // Room on neither side: as much of it as fits
        let low = beside(Bounds::new(point(px(50.), px(90.)), size(px(0.), px(24.))), panel, size(px(800.), px(190.)), px(4.));
        assert_eq!(low.y, px(6.));
    }

    #[test]
    fn prefixes() {
        assert_eq!(strip_block_prefix("## Title"), "Title");
        assert_eq!(strip_block_prefix("12. item"), "item");
        assert_eq!(strip_block_prefix("plain"), "plain");
        assert_eq!(current_line("a\nbc\nd", 3), (2, 4));
        assert_eq!(current_line("abc", 3), (0, 3));
    }
    #[test]
    fn line_prefixes_go_on_every_line_and_off_again() {
        assert_eq!(with_line_prefix("a", "- "), "- a");
        assert_eq!(with_line_prefix("- a", "- "), "a");
        assert_eq!(with_line_prefix("- a", "1. "), "1. a");
        assert_eq!(with_line_prefix("## a", "# "), "# a");
        assert_eq!(with_line_prefix("", "> "), "> ");
        assert_eq!(with_line_prefix("a\n\nb", "1. "), "1. a\n\n2. b");
        assert_eq!(with_line_prefix("1. a\n2. b", "1. "), "a\nb");
        assert_eq!(with_line_prefix("- a\nb", "- "), "- a\n- b");
        assert_eq!(with_line_prefix("- a", ""), "a");
    }
}
