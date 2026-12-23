//! Marking up, M2 (docs/EDITING.md): marks on words (highlight, underline, strike-out) from a
//! text selection, the pen and shapes, notes, and the strip's three groups for them with their
//! small menus. The M1 parts (the toggle, text boxes, signatures, selecting and moving, undo) are
//! in `markup.rs`, which calls in here.

use crate::app::FolioApp;
use crate::markup::{PageGeom, Tool};
use crate::theme::{self, alpha};
use folio_core::markup::{self as m, Body, Item, MarkKind, ShapeKind};
use folio_core::marks as mk;
use gpui_kit::base::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::px as zpx;
use std::time::{Duration, Instant};

/// What the Draw group draws
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawKind {
    Pen,
    Shape(ShapeKind),
}

impl DrawKind {
    pub const ALL: [DrawKind; 5] = [DrawKind::Pen, DrawKind::Shape(ShapeKind::Rect), DrawKind::Shape(ShapeKind::Oval), DrawKind::Shape(ShapeKind::Line), DrawKind::Shape(ShapeKind::Arrow)];

    pub fn icon(self) -> &'static str {
        match self {
            DrawKind::Pen => "icons/folio/pencil.svg",
            DrawKind::Shape(ShapeKind::Rect) => "icons/folio/square.svg",
            DrawKind::Shape(ShapeKind::Oval) => "icons/folio/circle.svg",
            DrawKind::Shape(ShapeKind::Line) => "icons/folio/line.svg",
            DrawKind::Shape(ShapeKind::Arrow) => "icons/folio/arrow-up-right.svg",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DrawKind::Pen => "Pen",
            DrawKind::Shape(ShapeKind::Rect) => "Rectangle",
            DrawKind::Shape(ShapeKind::Oval) => "Oval",
            DrawKind::Shape(ShapeKind::Line) => "Line",
            DrawKind::Shape(ShapeKind::Arrow) => "Arrow",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            DrawKind::Pen => "P",
            DrawKind::Shape(ShapeKind::Rect) => "R",
            DrawKind::Shape(ShapeKind::Oval) => "O",
            DrawKind::Shape(ShapeKind::Line) => "L",
            DrawKind::Shape(ShapeKind::Arrow) => "A",
        }
    }
}

pub fn mark_icon(k: MarkKind) -> &'static str {
    match k {
        MarkKind::Highlight => "icons/folio/highlighter.svg",
        MarkKind::Underline => "icons/folio/underline.svg",
        MarkKind::Strike => "icons/folio/strikethrough.svg",
    }
}

pub fn mark_label(k: MarkKind) -> &'static str {
    match k {
        MarkKind::Highlight => "Highlight",
        MarkKind::Underline => "Underline",
        MarkKind::Strike => "Strike Through",
    }
}

pub fn mark_key(k: MarkKind) -> &'static str {
    match k {
        MarkKind::Highlight => "H",
        MarkKind::Underline => "U",
        MarkKind::Strike => "S",
    }
}

/// The strip's two small menus
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Mark,
    Draw,
}

/// What the reader last chose for each tool (kept across documents while Folio runs)
#[derive(Clone, Debug)]
pub struct Prefs {
    pub mark: MarkKind,
    /// Each mark kind's colour, in `MarkKind::ALL`'s order
    pub mark_colors: [u32; 3],
    pub draw: DrawKind,
    pub draw_color: u32,
    pub width: f32,
    pub fill: bool,
    pub note_color: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            mark: MarkKind::Highlight,
            mark_colors: [mk::MARK_COLORS[0], mk::MARK_COLORS[4], mk::MARK_COLORS[4]],
            draw: DrawKind::Pen,
            draw_color: m::COLORS[2],
            width: mk::DEFAULT_WIDTH,
            fill: false,
            note_color: mk::NOTE_COLORS[0],
        }
    }
}

impl Prefs {
    pub fn mark_color(&self, k: MarkKind) -> u32 {
        self.mark_colors[MarkKind::ALL.iter().position(|x| *x == k).unwrap_or(0)]
    }

    fn set_mark_color(&mut self, k: MarkKind, c: u32) {
        let i = MarkKind::ALL.iter().position(|x| *x == k).unwrap_or(0);
        self.mark_colors[i] = c;
    }
}

/// Something being drawn with the pointer down
#[derive(Clone, Debug)]
pub enum Drawing {
    /// A pen stroke: its points in page points
    Stroke { page: u32, pts: Vec<(f32, f32)> },
    /// A shape from `a` to `b` (fractions of the page)
    Shape { page: u32, kind: ShapeKind, a: (f32, f32), b: (f32, f32), from: (f64, f64) },
}

/// A note open in its popup: its words being typed (another app's note is only shown)
pub struct NoteEdit {
    pub nm: String,
    pub page: u32,
    /// The note as it is (a new one isn't in the document until it's closed with words in it)
    pub item: Item,
    pub new: bool,
    pub input: Option<Entity<TextareaState>>,
    _sub: Option<Subscription>,
}

impl NoteEdit {
    /// Whether its words differ from the note's (a new one: whether it has any)
    pub fn changed(&self, cx: &App) -> bool {
        let Some(input) = self.input.as_ref() else { return false };
        let typed = input.read(cx).value();
        let typed = typed.trim_end();
        match &self.item.body {
            Body::Note { text, .. } if !self.new => typed != text.as_str(),
            _ => !typed.trim().is_empty(),
        }
    }
}

/// Strokes drawn within this of the last one (and on its page) go into the same ink
const INK_JOIN: Duration = Duration::from_millis(1500);

/// A colour swatch for the menus and popovers
pub fn swatch(id: impl Into<ElementId>, c: u32, on: bool, tip: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(zpx(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(|d| d.bg(theme::hover_bg()))
        .tooltip(kiln_ui::tooltip(tip))
        .child(
            div()
                .size(zpx(14.))
                .rounded_full()
                .bg(crate::markup::hsla_of(c | 0xFF, false))
                .when(!on, |d| d.border_1().border_color(theme::hairline()))
                .when(on, |d| d.border_2().border_color(theme::toolbar_bg()).shadow(vec![BoxShadow { color: theme::accent(), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.5), inset: false }])),
        )
}

/// An icon choice in a menu or popover (tinted while chosen)
pub fn choice(id: impl Into<ElementId>, icon: &'static str, on: bool, tip: String) -> kiln_ui::Button {
    kiln_ui::Button::bare(id)
        .variant(kiln_ui::ButtonVariant::Ghost)
        .icon(icon)
        .icon_size(15.)
        .w(zpx(30.))
        .h(zpx(26.))
        .p_0()
        .justify_center()
        .rounded(zpx(6.))
        .when(on, |b| b.bg(alpha(theme::accent(), 0.12)).icon_color(theme::accent()))
        .tooltip(kiln_ui::tooltip(tip))
}

/// A line-width choice: a short bar that thick
pub fn width_choice(id: impl Into<ElementId>, w: f32, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(26.))
        .w(zpx(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(zpx(6.))
        .cursor_pointer()
        .hover(|d| d.bg(theme::hover_bg()))
        .when(on, |d| d.bg(alpha(theme::accent(), 0.12)))
        .tooltip(kiln_ui::tooltip(format!("{w:.0} pt")))
        .child(div().w(zpx(16.)).h(zpx(w.max(1.) * 1.2)).rounded(zpx(2.)).bg(if on { theme::accent() } else { theme::ink_muted() }))
}

pub fn divider() -> Div {
    div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mx(zpx(4.))
}

/// A card of choices (the strip's menus, the popovers)
pub fn card(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .p(zpx(4.))
        .flex()
        .items_center()
        .gap(zpx(2.))
        .rounded(zpx(9.))
        .bg(theme::toolbar_bg())
        .border_1()
        .border_color(theme::hairline())
        .shadow(theme::popover_shadows().to_vec())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// How a selected M2 item is restyled from its popover
#[derive(Clone, Copy, Debug)]
pub enum Restyle {
    Color(u32),
    Width(f32),
    Fill,
    Mark(MarkKind),
}

impl FolioApp {
    // --- tools ----------------------------------------------------------------------------------

    /// A tool chosen (from the strip, a menu or a key)
    pub fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let mk = &mut self.doc.markup;
        mk.tool = tool;
        mk.armed = None;
        mk.sign_menu = false;
        mk.drawing = None;
        match tool {
            Tool::Mark(k) => mk.prefs.mark = k,
            Tool::Draw(d) => mk.prefs.draw = d,
            _ => {}
        }
        cx.notify();
    }

    /// A key chose a tool
    pub fn key_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.doc.markup.on || self.doc.markup.editing.is_some() || self.doc.markup.note.is_some() {
            return;
        }
        // A mark key with words selected marks them
        if let Tool::Mark(k) = tool {
            if self.doc.text.sel.is_some_and(|s| !s.is_empty()) {
                self.mark_selection(k, None, cx);
                return;
            }
        }
        self.doc.markup.menu = None;
        self.set_tool(if self.doc.markup.tool == tool && tool != Tool::Select { Tool::Select } else { tool }, cx);
        self.focus.focus(window, cx);
    }

    /// The Highlight group's button: with words selected, marks them; else its tool and menu
    pub fn mark_button(&mut self, cx: &mut Context<Self>) {
        let k = self.doc.markup.prefs.mark;
        if self.doc.text.sel.is_some_and(|s| !s.is_empty()) && !matches!(self.doc.markup.tool, Tool::Mark(_)) {
            self.mark_selection(k, None, cx);
            return;
        }
        if matches!(self.doc.markup.tool, Tool::Mark(_)) {
            self.doc.markup.menu = if self.doc.markup.menu == Some(Menu::Mark) { None } else { Some(Menu::Mark) };
            cx.notify();
        } else {
            self.set_tool(Tool::Mark(k), cx);
            self.doc.markup.menu = Some(Menu::Mark);
        }
    }

    pub fn draw_button(&mut self, cx: &mut Context<Self>) {
        if matches!(self.doc.markup.tool, Tool::Draw(_)) {
            self.doc.markup.menu = if self.doc.markup.menu == Some(Menu::Draw) { None } else { Some(Menu::Draw) };
            cx.notify();
        } else {
            let d = self.doc.markup.prefs.draw;
            self.set_tool(Tool::Draw(d), cx);
            self.doc.markup.menu = Some(Menu::Draw);
        }
    }

    // --- marks on words -------------------------------------------------------------------------

    /// Mark the selected words (`color`: the kind's last colour if None); the selection goes and
    /// the new mark is selected (its popover offers the colours)
    pub fn mark_selection(&mut self, kind: MarkKind, color: Option<u32>, cx: &mut Context<Self>) {
        let Some(sel) = self.doc.text.sel.filter(|s| !s.is_empty()) else { return };
        let color = color.unwrap_or_else(|| self.doc.markup.prefs.mark_color(kind));
        self.doc.markup.prefs.mark = kind;
        let Some(v) = self.doc.viewer.as_ref() else { return };
        let (a, b) = sel.range();
        let mut made = Vec::new();
        for p in a.page as usize..=b.page as usize {
            let Some(t) = v.text(p) else { continue };
            let Some((s, e)) = sel.on_page(p, t.chars.len()) else { continue };
            let quads: Vec<[f32; 4]> = t.line_boxes(s, e).into_iter().map(|r| [r[0] / t.w, r[1] / t.h, r[2] / t.w, r[3] / t.h]).collect();
            if let Some(it) = Item::mark(p as u32, kind, color, quads, t.copy(s, e)) {
                made.push(it);
            }
        }
        let mut last = None;
        for it in made {
            let page = it.page;
            if !self.page_editable(page, cx) {
                continue;
            }
            last = Some(it.nm.clone());
            self.doc.markup.edits.add(it);
            self.push_page(page, None);
        }
        if last.is_some() {
            self.doc.text.sel = None;
            self.doc.markup.selected = last;
        }
        cx.notify();
    }

    /// The button came up after a press with a mark tool: the words dragged across are marked
    pub fn markup_marked(&mut self, cx: &mut Context<Self>) {
        // Words selected from a press on a mark: the words' bar shows, not the mark's popover
        if self.doc.text.sel.is_some_and(|s| !s.is_empty()) && self.doc.markup.selected.as_ref().and_then(|nm| self.doc.markup.edits.get(nm)).is_some_and(Item::is_fixed) {
            self.doc.markup.selected = None;
            cx.notify();
        }
        if !std::mem::take(&mut self.doc.markup.marking) {
            return;
        }
        if let Tool::Mark(k) = self.doc.markup.tool {
            self.mark_selection(k, None, cx);
        }
    }

    /// The selected mark's bar under a fresh selection (Markup on, Select tool): where it goes,
    /// canvas px (under the selection's last line in view)
    fn mark_bar_at(&self) -> Option<(f32, f32)> {
        if !self.doc.markup.on || self.doc.markup.tool != Tool::Select || self.doc.text.drag.is_some() || self.doc.markup.drag.is_some() {
            return None;
        }
        let sel = self.doc.text.sel.filter(|s| !s.is_empty())?;
        let v = self.doc.viewer.as_ref()?;
        let mut best: Option<(f32, f32)> = None;
        for p in v.visible_pages() {
            let Some(t) = v.text(p) else { continue };
            let Some((s, e)) = sel.on_page(p, t.chars.len()) else { continue };
            let g = PageGeom::of(v, p);
            if let Some(r) = t.line_boxes(s, e).last() {
                let b = g.rect([r[0] / t.w, r[1] / t.h, r[2] / t.w, r[3] / t.h]);
                best = Some((f32::from(b.origin.x), f32::from(b.origin.y + b.size.height)));
            }
        }
        best
    }

    pub fn mark_bar_shown(&self) -> bool {
        self.mark_bar_at().is_some()
    }

    /// Highlight, Underline, Strike Through under a selection made with Markup on
    pub fn mark_bar_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (x, y) = self.mark_bar_at()?;
        let mut bar = card("mark-bar");
        for (i, k) in MarkKind::ALL.into_iter().enumerate() {
            let c = self.doc.markup.prefs.mark_color(k);
            bar = bar.child(
                choice(("mark-bar-kind", i), mark_icon(k), false, format!("{}  {}", mark_label(k), mark_key(k)))
                    .icon_color(crate::markup::hsla_of(c | 0xFF, false))
                    .on_click(cx.listener(move |this, _, _, cx| this.mark_selection(k, None, cx))),
            );
        }
        Some(div().absolute().left(px(x)).top(px(y + 8.)).child(bar).into_any_element())
    }

    // --- the pen and shapes ---------------------------------------------------------------------

    /// A press with the pen or a shape tool on a page
    pub fn start_drawing(&mut self, g: &PageGeom, x: f64, y: f64, kind: crate::marking::DrawKind, cx: &mut Context<Self>) {
        let page = g.page as u32;
        if !self.page_editable(page, cx) {
            return;
        }
        let (fx, fy) = g.frac(x, y);
        self.doc.markup.selected = None;
        self.doc.markup.drawing = Some(match kind {
            DrawKind::Pen => Drawing::Stroke { page, pts: vec![(fx * g.pt.0, fy * g.pt.1)] },
            DrawKind::Shape(kind) => Drawing::Shape { page, kind, a: (fx, fy), b: (fx, fy), from: (x, y) },
        });
        cx.notify();
    }

    pub fn drawing_move(&mut self, x: f64, y: f64, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.doc.viewer.as_ref() else { return false };
        let Some(d) = self.doc.markup.drawing.as_mut() else { return false };
        let page = match d {
            Drawing::Stroke { page, .. } | Drawing::Shape { page, .. } => *page,
        };
        let g = PageGeom::of(v, page as usize);
        let (fx, fy) = g.frac(x, y);
        let (fx, fy) = (fx.clamp(0., 1.), fy.clamp(0., 1.));
        match d {
            Drawing::Stroke { pts, .. } => pts.push((fx * g.pt.0, fy * g.pt.1)),
            Drawing::Shape { b, .. } => *b = (fx, fy),
        }
        cx.notify();
        true
    }

    /// The button came up while drawing: the stroke or shape becomes an edit
    pub fn finish_drawing(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.doc.markup.drawing.take() else { return false };
        let Some(v) = self.doc.viewer.as_ref() else { return true };
        let p = self.doc.markup.prefs.clone();
        match d {
            Drawing::Stroke { page, pts } => {
                let pt = v.page_pt(page as usize);
                let pts = m::filter_stroke(&pts, PageGeom::of(v, page as usize).k());
                // Strokes in quick succession are one drawing (a word written, a mark and its dot)
                let join = self.doc
                    .markup
                    .last_ink
                    .as_ref()
                    .filter(|(nm, t)| t.elapsed() < INK_JOIN && self.doc.markup.edits.get(nm).is_some_and(|i| i.page == page))
                    .and_then(|(nm, _)| self.doc.markup.edits.get(nm).cloned());
                let it = match &join {
                    Some(prev) => prev.with_stroke(&pts, pt),
                    None => Item::ink(page, &[pts], p.draw_color, p.width, pt),
                };
                if let Some(it) = it {
                    self.doc.markup.last_ink = Some((it.nm.clone(), Instant::now()));
                    if join.is_some() {
                        self.doc.markup.edits.change(it);
                    } else {
                        self.doc.markup.edits.add(it);
                    }
                    self.push_page(page, None);
                }
            }
            Drawing::Shape { page, kind, a, mut b, from } => {
                let pt = v.page_pt(page as usize);
                // A click without a drag: a shape of a usual size there
                if (b.0 - a.0).abs() * pt.0 < 4. && (b.1 - a.1).abs() * pt.1 < 4. {
                    let _ = from;
                    b = if kind.is_line() { (a.0 + 96. / pt.0, a.1) } else { (a.0 + 96. / pt.0, a.1 + 64. / pt.1) };
                }
                let it = Item::shape(page, kind, a, b, p.draw_color, p.width, p.fill, pt);
                self.doc.markup.selected = Some(it.nm.clone());
                self.doc.markup.edits.add(it);
                self.push_page(page, None);
                self.doc.markup.tool = Tool::Select;
            }
        }
        cx.notify();
        true
    }

    /// What's being drawn, as the app draws it meanwhile
    pub fn drawing_ink(&self) -> Option<crate::markup::Ink> {
        let d = self.doc.markup.drawing.as_ref()?;
        let v = self.doc.viewer.as_ref()?;
        let p = &self.doc.markup.prefs;
        match d {
            Drawing::Stroke { page, pts } => {
                let g = PageGeom::of(v, *page as usize);
                let stroke = m::filter_stroke(pts, g.k());
                let it = Item::ink(*page, &[stroke], p.draw_color, p.width, g.pt)?;
                let r = g.rect(it.rect);
                Some(crate::markup::Ink { origin: r.origin, k: g.k(), rect: r, paths: it.stamp(g.pt).paths, image: None })
            }
            Drawing::Shape { page, kind, a, b, .. } => {
                let g = PageGeom::of(v, *page as usize);
                let it = Item::shape(*page, *kind, *a, *b, p.draw_color, p.width, p.fill, g.pt);
                let r = g.rect(it.rect);
                Some(crate::markup::Ink { origin: r.origin, k: g.k(), rect: r, paths: it.stamp(g.pt).paths, image: None })
            }
        }
    }

    // --- notes ----------------------------------------------------------------------------------

    /// A note placed with the Note tool: its popup opens to type in
    pub fn place_note(&mut self, g: &PageGeom, fx: f32, fy: f32, window: &mut Window, cx: &mut Context<Self>) {
        let page = g.page as u32;
        if !self.page_editable(page, cx) {
            return;
        }
        let s = mk::NOTE_SIZE;
        let it = Item::note(page, (fx - s / 2. / g.pt.0, fy - s / 2. / g.pt.1), "", self.doc.markup.prefs.note_color, g.pt);
        self.doc.markup.tool = Tool::Select;
        self.open_note(it, true, window, cx);
    }

    /// Open a note's popup (a Folio note to type in; another app's to read)
    pub fn open_note(&mut self, it: Item, new: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_note(cx);
        let (input, sub) = match &it.body {
            Body::Note { text, .. } => {
                let input = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(true).auto_grow(3, 12).placeholder("Note").default_value(text.clone()));
                let sub = cx.subscribe_in(&input, window, |_: &mut FolioApp, _, ev: &InputEvent, _, cx| {
                    if let InputEvent::Change = ev {
                        cx.notify();
                    }
                });
                input.update(cx, |s, cx| s.focus(window, cx));
                (Some(input), Some(sub))
            }
            _ => (None, None),
        };
        self.doc.markup.selected = (!new).then(|| it.nm.clone());
        self.doc.markup.note = Some(NoteEdit { nm: it.nm.clone(), page: it.page, item: it, new, input, _sub: sub });
        cx.notify();
    }

    /// The open note's words kept (a new note with none goes away)
    pub fn commit_note(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.doc.markup.note.take() else { return };
        let Some(input) = n.input else { return };
        let text = input.read(cx).value().trim_end().to_string();
        let Body::Note { color, .. } = n.item.body else { return };
        let it = Item { body: Body::Note { text: text.clone(), color }, ..n.item.clone() };
        match (n.new, text.trim().is_empty()) {
            (true, true) => {}
            (true, false) => {
                self.doc.markup.selected = Some(it.nm.clone());
                self.doc.markup.edits.add(it);
                self.push_page(n.page, None);
            }
            (false, true) => {
                // Emptied: it goes, as an emptied text box does
                self.doc.markup.edits.remove(&n.nm);
                self.doc.markup.selected = None;
                self.push_page(n.page, None);
            }
            (false, false) => {
                if it != n.item {
                    self.doc.markup.edits.change(it);
                    self.push_page(n.page, None);
                }
            }
        }
        cx.notify();
    }

    pub fn end_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.markup.note.is_some() {
            self.commit_note(cx);
            self.focus.focus(window, cx);
        }
    }

    /// The open note's popup, under its icon
    pub fn note_el(&self) -> Option<AnyElement> {
        let n = self.doc.markup.note.as_ref()?;
        let v = self.doc.viewer.as_ref()?;
        let g = PageGeom::of(v, n.page as usize);
        let r = g.rect(n.item.rect);
        let body = match (&n.input, &n.item.body) {
            (Some(input), _) => div().text_size(zpx(13.)).line_height(zpx(18.)).text_color(theme::ink()).child(Textarea::new(input)).into_any_element(),
            (None, Body::Theirs(t)) => div()
                .flex()
                .flex_col()
                .gap(zpx(4.))
                .child(div().text_size(zpx(11.)).text_color(theme::ink_muted()).child("From another app"))
                .child(div().text_size(zpx(13.)).line_height(zpx(18.)).text_color(theme::ink()).child(if t.contents.trim().is_empty() { "(No words)".to_string() } else { t.contents.clone() }))
                .into_any_element(),
            _ => return None,
        };
        Some(
            div()
                .absolute()
                .left(r.origin.x)
                .top(r.origin.y + r.size.height + px(6.))
                .child(
                    div()
                        .id("note-popup")
                        .occlude()
                        .w(zpx(240.))
                        .p(zpx(8.))
                        .rounded(zpx(8.))
                        .bg(theme::toolbar_bg())
                        .border_1()
                        .border_color(theme::hairline())
                        .shadow(theme::popover_shadows().to_vec())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(body),
                )
                .into_any_element(),
        )
    }

    // --- restyling ------------------------------------------------------------------------------

    /// A choice in the selected item's popover; remembered for the next of its kind too
    pub fn restyle(&mut self, r: Restyle, cx: &mut Context<Self>) {
        let Some(it) = self.doc.markup.selected.as_ref().and_then(|nm| self.doc.markup.edits.get(nm)).cloned() else {
            // A note being typed in: its colour
            if let (Restyle::Color(c), Some(n)) = (r, self.doc.markup.note.as_mut()) {
                if let Body::Note { color, .. } = &mut n.item.body {
                    *color = c;
                    self.doc.markup.prefs.note_color = c;
                }
                cx.notify();
            }
            return;
        };
        if !self.page_editable(it.page, cx) {
            return;
        }
        let Some(pt) = self.doc.viewer.as_ref().map(|v| v.page_pt(it.page as usize)) else { return };
        let p = &mut self.doc.markup.prefs;
        let mut n = it.clone();
        match (&mut n.body, r) {
            (Body::Mark { kind, color, .. }, Restyle::Color(c)) => {
                *color = c;
                p.set_mark_color(*kind, c);
            }
            (Body::Mark { kind, color, .. }, Restyle::Mark(k)) => {
                *kind = k;
                *color = p.mark_color(k);
                p.mark = k;
            }
            (Body::Ink(a), Restyle::Color(c)) => {
                a.color = c;
                p.draw_color = c;
            }
            (Body::Ink(a), Restyle::Width(w)) => {
                // The width as shown: the ink may have been scaled since it was drawn
                let k = (n.rect[2] - n.rect[0]) * pt.0 / a.w.max(1e-3);
                a.width = w / k.max(1e-3);
                p.width = w;
            }
            (Body::Shape { color, .. }, Restyle::Color(c)) => {
                *color = c;
                p.draw_color = c;
            }
            (Body::Shape { width, .. }, Restyle::Width(w)) => {
                *width = w;
                p.width = w;
            }
            (Body::Shape { fill, kind, .. }, Restyle::Fill) if !kind.is_line() => {
                *fill = !*fill;
                p.fill = *fill;
            }
            (Body::Note { color, .. }, Restyle::Color(c)) => {
                *color = c;
                p.note_color = c;
            }
            _ => return,
        }
        n.fit(pt);
        if let Some(note) = self.doc.markup.note.as_mut().filter(|x| x.nm == n.nm) {
            note.item.body = match (&note.item.body, &n.body) {
                (Body::Note { text, .. }, Body::Note { color, .. }) => Body::Note { text: text.clone(), color: *color },
                (b, _) => b.clone(),
            };
        }
        let page = n.page;
        self.doc.markup.edits.change(n);
        self.push_page(page, None);
        cx.notify();
    }

    /// The selected M2 item's choices (the popover's middle): colours, widths, fill, kind
    pub fn m2_style_children(&self, it: &Item, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        let colors = |out: &mut Vec<AnyElement>, list: &[u32], names: &[&'static str], cur: u32, cx: &mut Context<Self>| {
            for (i, c) in list.iter().copied().enumerate() {
                out.push(swatch(("m2-color", i), c, (c | 0xFF) == (cur | 0xFF), names[i]).on_click(cx.listener(move |this, _, _, cx| this.restyle(Restyle::Color(c), cx))).into_any_element());
            }
        };
        let widths = |out: &mut Vec<AnyElement>, cur: f32, cx: &mut Context<Self>| {
            for (i, w) in mk::WIDTHS.iter().copied().enumerate() {
                out.push(width_choice(("m2-width", i), w, (w - cur).abs() < 0.3).on_click(cx.listener(move |this, _, _, cx| this.restyle(Restyle::Width(w), cx))).into_any_element());
            }
        };
        let pen_names = ["Black", "Blue", "Red", "Green", "Grey"];
        match &it.body {
            Body::Mark { kind, color, .. } => {
                for (i, k) in MarkKind::ALL.into_iter().enumerate() {
                    out.push(choice(("m2-kind", i), mark_icon(k), k == *kind, mark_label(k).to_string()).on_click(cx.listener(move |this, _, _, cx| this.restyle(Restyle::Mark(k), cx))).into_any_element());
                }
                out.push(divider().into_any_element());
                colors(&mut out, &mk::MARK_COLORS, &mk::MARK_COLOR_NAMES, *color, cx);
            }
            Body::Ink(a) => {
                let pt = self.doc.viewer.as_ref().map_or((612., 792.), |v| v.page_pt(it.page as usize));
                let k = (it.rect[2] - it.rect[0]) * pt.0 / a.w.max(1e-3);
                colors(&mut out, &m::COLORS, &pen_names, a.color, cx);
                out.push(divider().into_any_element());
                widths(&mut out, a.width * k, cx);
            }
            Body::Shape { kind, color, width, fill, .. } => {
                colors(&mut out, &m::COLORS, &pen_names, *color, cx);
                out.push(divider().into_any_element());
                widths(&mut out, *width, cx);
                if !kind.is_line() {
                    out.push(choice("m2-fill", "icons/folio/paint-bucket.svg", *fill, "Fill".into()).on_click(cx.listener(|this, _, _, cx| this.restyle(Restyle::Fill, cx))).into_any_element());
                }
            }
            Body::Note { color, .. } => colors(&mut out, &mk::NOTE_COLORS, &mk::MARK_COLOR_NAMES, *color, cx),
            _ => {}
        }
        if !out.is_empty() {
            out.push(divider().into_any_element());
        }
        out
    }

    // --- the strip ------------------------------------------------------------------------------

    /// The strip's M2 group: Highlight ▾, Draw ▾, Note
    pub fn strip_m2_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tool = self.doc.markup.tool;
        let p = &self.doc.markup.prefs;
        let button = |id: &'static str, icon: &'static str, on: bool| {
            kiln_ui::Button::bare(id)
                .variant(kiln_ui::ButtonVariant::Ghost)
                .icon(icon)
                .icon_size(16.)
                .w(zpx(32.))
                .h(zpx(28.))
                .p_0()
                .justify_center()
                .rounded(zpx(7.))
                .active(|s| s.bg(theme::pressed_bg()))
                .when(on, |b| b.bg(alpha(theme::accent(), 0.12)).icon_color(theme::accent()))
        };
        let chevron = || svg().path("icons/folio/chevron-down.svg").size(zpx(10.)).text_color(theme::ink_muted());
        let mark_on = matches!(tool, Tool::Mark(_)) || self.doc.markup.menu == Some(Menu::Mark);
        let draw_on = matches!(tool, Tool::Draw(_)) || self.doc.markup.menu == Some(Menu::Draw);
        vec![
            button("markup-mark", mark_icon(p.mark), mark_on)
                .w(zpx(44.))
                .child(chevron())
                .tooltip(kiln_ui::tooltip(format!("{}  {}", mark_label(p.mark), mark_key(p.mark))))
                .on_click(cx.listener(|this, _, _, cx| this.mark_button(cx)))
                .into_any_element(),
            button("markup-draw", p.draw.icon(), draw_on)
                .w(zpx(44.))
                .child(chevron())
                .tooltip(kiln_ui::tooltip(format!("{}  {}", p.draw.label(), p.draw.key())))
                .on_click(cx.listener(|this, _, _, cx| this.draw_button(cx)))
                .into_any_element(),
            button("markup-note", "icons/folio/sticky-note.svg", tool == Tool::Note)
                .tooltip(kiln_ui::tooltip("Note  N"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.doc.markup.menu = None;
                    let t = if this.doc.markup.tool == Tool::Note { Tool::Select } else { Tool::Note };
                    this.set_tool(t, cx);
                }))
                .into_any_element(),
        ]
    }

    /// The menu under the strip for the Highlight or Draw group
    pub fn strip_menu_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.doc.markup.menu.filter(|_| self.doc.markup.on)?;
        let p = &self.doc.markup.prefs;
        let mut row = card("strip-menu");
        match menu {
            Menu::Mark => {
                let cur = match self.doc.markup.tool {
                    Tool::Mark(k) => k,
                    _ => p.mark,
                };
                for (i, k) in MarkKind::ALL.into_iter().enumerate() {
                    row = row.child(choice(("menu-mark", i), mark_icon(k), k == cur, format!("{}  {}", mark_label(k), mark_key(k))).on_click(cx.listener(move |this, _, _, cx| this.set_tool(Tool::Mark(k), cx))));
                }
                row = row.child(divider());
                let c = p.mark_color(cur);
                for (i, col) in mk::MARK_COLORS.iter().copied().enumerate() {
                    row = row.child(swatch(("menu-mark-color", i), col, col == c, mk::MARK_COLOR_NAMES[i]).on_click(cx.listener(move |this, _, _, cx| {
                        let k = match this.doc.markup.tool {
                            Tool::Mark(k) => k,
                            _ => this.doc.markup.prefs.mark,
                        };
                        this.doc.markup.prefs.set_mark_color(k, col);
                        cx.notify();
                    })));
                }
            }
            Menu::Draw => {
                let cur = match self.doc.markup.tool {
                    Tool::Draw(d) => d,
                    _ => p.draw,
                };
                for (i, d) in DrawKind::ALL.into_iter().enumerate() {
                    row = row.child(choice(("menu-draw", i), d.icon(), d == cur, format!("{}  {}", d.label(), d.key())).on_click(cx.listener(move |this, _, _, cx| this.set_tool(Tool::Draw(d), cx))));
                }
                row = row.child(divider());
                for (i, col) in m::COLORS.iter().copied().enumerate() {
                    row = row.child(swatch(("menu-draw-color", i), col, col == p.draw_color, ["Black", "Blue", "Red", "Green", "Grey"][i]).on_click(cx.listener(move |this, _, _, cx| {
                        this.doc.markup.prefs.draw_color = col;
                        cx.notify();
                    })));
                }
                row = row.child(divider());
                for (i, w) in mk::WIDTHS.iter().copied().enumerate() {
                    row = row.child(width_choice(("menu-width", i), w, (w - p.width).abs() < 0.01).on_click(cx.listener(move |this, _, _, cx| {
                        this.doc.markup.prefs.width = w;
                        cx.notify();
                    })));
                }
                let boxy = matches!(cur, DrawKind::Shape(ShapeKind::Rect | ShapeKind::Oval));
                row = row.child(
                    choice("menu-fill", "icons/folio/paint-bucket.svg", p.fill && boxy, "Fill Rectangles and Ovals".into())
                        .disabled(!boxy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.doc.markup.prefs.fill = !this.doc.markup.prefs.fill;
                            cx.notify();
                        })),
                );
            }
        }
        Some(row.into_any_element())
    }

    /// What the strip's hint says for the tool in hand
    pub fn tool_hint(&self) -> Option<&'static str> {
        match self.doc.markup.tool {
            Tool::Sign if self.doc.markup.armed.is_some() => Some("Click where the signature goes"),
            Tool::Mark(_) if self.doc.markup.menu.is_none() => Some("Drag across the words to mark"),
            Tool::Draw(DrawKind::Pen) if self.doc.markup.menu.is_none() => Some("Draw on the page"),
            Tool::Draw(_) if self.doc.markup.menu.is_none() => Some("Drag on the page"),
            Tool::Note => Some("Click where the note goes"),
            _ => None,
        }
    }
}
