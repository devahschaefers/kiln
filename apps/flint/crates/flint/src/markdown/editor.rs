//! The state behind the message body: its text, caret and selection, what the
//! keys and the mouse do, and the system's text input (IME). It has the same
//! calls as gpui-kit's text area, whose key bindings it also uses.

use super::edit::{self, Change, History, Intent, Tab};
use super::element::EditorElement;
use super::layout::{Layout, Look, Place};
use super::parse::Doc;
use crate::zoom::px;
use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::input::{InputEvent, *};
use gpui_kit::base::{Scrollbar, ScrollbarHandle};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Point, *};
use kiln_ui::theme::ThemeExt;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

const BLINK: Duration = Duration::from_millis(500);
/// How often the text scrolls on while a selection is dragged past its edge
const DRAG_SCROLL: Duration = Duration::from_millis(40);

/// How far the text is scrolled; shared with the scrollbar. Offsets are zero or less.
#[derive(Clone, Default)]
pub struct Scroll(Rc<ScrollCells>);

#[derive(Default)]
struct ScrollCells {
    offset: Cell<Pixels>,
    viewport: Cell<Bounds<Pixels>>,
    content: Cell<Pixels>,
}

impl Scroll {
    pub fn y(&self) -> Pixels {
        self.0.offset.get()
    }

    pub fn viewport(&self) -> Bounds<Pixels> {
        self.0.viewport.get()
    }

    pub fn set_extent(&self, viewport: Bounds<Pixels>, content: Pixels) {
        self.0.viewport.set(viewport);
        self.0.content.set(content);
        self.set_y(self.y());
    }

    pub fn set_y(&self, y: Pixels) {
        self.0.offset.set(y.max(-self.room()).min(gpui_kit::px(0.)));
    }

    /// How far it can scroll in all
    fn room(&self) -> Pixels {
        (self.0.content.get() - self.viewport().size.height).max(gpui_kit::px(0.))
    }
}

impl ScrollbarHandle for Scroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.viewport()
    }

    fn offset(&self) -> Point<Pixels> {
        point(gpui_kit::px(0.), self.y())
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.set_y(offset.y);
    }

    fn content_size(&self) -> Size<Pixels> {
        size(self.viewport().size.width, self.0.content.get())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Character,
    Word,
    Line,
}

/// A selection being dragged out
struct Drag {
    unit: Unit,
    /// What the press itself selected
    origin: Range<usize>,
    /// Markers stay as they were when it began, or the text would move under the pointer
    shown_for: Option<usize>,
    pointer: Point<Pixels>,
    _scroll: Task<()>,
}

pub struct BodyEditor {
    text: String,
    doc: Doc,
    /// The end of the selection that moves
    head: Place,
    anchor: usize,
    /// Text the input method is still working on
    marked: Option<Range<usize>>,
    history: History,
    focus: FocusHandle,
    placeholder: SharedString,
    /// Grow with the text between these many lines; `None` always fills its place
    rows: Option<(usize, usize)>,
    fill: bool,
    /// The page around the editor, scrolled along when the caret would leave it
    page: Option<ScrollHandle>,

    layout: Layout,
    /// What `layout` was made for: a count of edits, and the caret its markers show for
    edits: usize,
    laid_out: Option<(usize, Option<usize>)>,
    scroll: Scroll,
    /// Bring the caret into view at the next draw
    follow: bool,
    /// Where Up and Down aim
    goal_x: Option<Pixels>,
    drag: Option<Drag>,
    caret_on: bool,
    _blink: Task<()>,
    _subs: [Subscription; 2],
}

impl EventEmitter<InputEvent> for BodyEditor {}

impl Focusable for BodyEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// ---------- what the composer uses ----------

impl BodyEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let subs = [
            cx.on_focus(&focus, window, |this, _, cx| {
                this.restart_blink(cx);
                cx.emit(InputEvent::Focus);
                cx.notify();
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this._blink = Task::ready(());
                this.marked = None;
                this.drag = None;
                this.history.set_apart();
                cx.emit(InputEvent::Blur);
                cx.notify();
            }),
        ];
        BodyEditor {
            text: String::new(),
            doc: Doc::parse(""),
            head: Place::default(),
            anchor: 0,
            marked: None,
            history: History::default(),
            focus,
            placeholder: SharedString::default(),
            rows: None,
            fill: false,
            page: None,
            layout: Layout::default(),
            edits: 0,
            laid_out: None,
            scroll: Scroll::default(),
            follow: false,
            goal_x: None,
            drag: None,
            caret_on: true,
            _blink: Task::ready(()),
            _subs: subs,
        }
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// Grow with the text, from `min` lines to `max`, then scroll
    pub fn auto_grow(mut self, min: usize, max: usize) -> Self {
        self.rows = Some((min, max));
        self
    }

    /// Scroll `page`, which the editor is in, to keep the caret in view
    pub fn on_page(mut self, page: ScrollHandle) -> Self {
        self.page = Some(page);
        self
    }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, _: &mut Window, cx: &mut Context<Self>) {
        self.placeholder = text.into();
        cx.notify();
    }

    /// The Markdown
    pub fn value(&self) -> SharedString {
        self.text.clone().into()
    }

    /// Start over with this text: nothing to undo, no `Change`
    pub fn set_value(&mut self, text: impl Into<SharedString>, _: &mut Window, cx: &mut Context<Self>) {
        self.text = clean(&text.into());
        self.edited();
        self.history.clear();
        self.head = Place::default();
        self.anchor = 0;
        self.marked = None;
        self.scroll.set_y(gpui_kit::px(0.));
        cx.notify();
    }

    pub fn cursor(&self) -> usize {
        self.head.at
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.anchor.min(self.head.at)..self.anchor.max(self.head.at)
    }

    pub fn set_selected_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.anchor = edit::settle(&self.text, range.start);
        self.move_head(edit::settle(&self.text, range.end), true, cx);
    }

    /// Put `text` at the caret
    pub fn insert(&mut self, text: impl Into<SharedString>, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.head.at;
        self.apply(Change::new(at..at, clean(&text.into())), Intent::Whole, cx);
    }

    /// Put `text` in place of a stretch, as one step to undo, and select `select`
    pub fn replace_range(&mut self, range: Range<usize>, text: String, select: Range<usize>, cx: &mut Context<Self>) {
        self.apply(Change { range, text, select }, Intent::Whole, cx);
    }

    /// Put the selection between two markers, or take them off when it is
    pub fn wrap(&mut self, before: &str, after: &str, cx: &mut Context<Self>) {
        let change = edit::wrap(&self.text, &self.doc, &self.selected_range(), before, after);
        self.apply(change, Intent::Whole, cx);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    /// The editor as an element: as tall as `auto_grow` says, or with `fill`
    /// as tall as its place
    pub fn area(state: &Entity<BodyEditor>, fill: bool) -> BodyArea {
        BodyArea { state: state.clone(), fill }
    }
}

/// Line breaks as the editor keeps them
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

#[derive(IntoElement)]
pub struct BodyArea {
    state: Entity<BodyEditor>,
    fill: bool,
}

impl RenderOnce for BodyArea {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        self.state.update(cx, |s, _| s.fill = self.fill);
        self.state
    }
}

// ---------- editing ----------

impl BodyEditor {
    fn edited(&mut self) {
        self.doc = Doc::parse(&self.text);
        self.edits += 1;
        self.goal_x = None;
        self.follow = true;
    }

    fn apply(&mut self, change: Change, intent: Intent, cx: &mut Context<Self>) {
        let Change { range, text, select } = change;
        let old = self.text[range.clone()].to_string();
        if old.is_empty() && text.is_empty() {
            return;
        }
        let before = self.anchor..self.head.at;
        self.text.replace_range(range.clone(), &text);
        self.anchor = select.start;
        self.head = Place { at: select.end, upper: false };
        self.history.record(range.start, &old, &text, before, select, intent);
        self.marked = None;
        self.edited();
        self.restart_blink(cx);
        cx.emit(InputEvent::Change);
        cx.notify();
    }

    fn delete(&mut self, range: Range<usize>, intent: Intent, cx: &mut Context<Self>) {
        self.apply(Change::new(range, ""), intent, cx);
    }

    /// Delete the selection; false when there is none
    fn delete_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let range = self.selected_range();
        let some = !range.is_empty();
        if some {
            self.delete(range, Intent::Whole, cx);
        }
        some
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.delete_selection(cx) {
            return;
        }
        let at = self.head.at;
        match edit::backspace(&self.text, &self.doc, at) {
            Some(change) => self.apply(change, Intent::Whole, cx),
            None => self.delete(edit::step(&self.text, at, false)..at, Intent::Backspace, cx),
        }
    }

    /// Up to `to`, or when that's a line's end, over the break and the next line's markers
    fn delete_forward(&mut self, to: usize, intent: Intent, cx: &mut Context<Self>) {
        if self.delete_selection(cx) {
            return;
        }
        let at = self.head.at;
        let line = self.doc.line_at(at);
        let next = self.doc.lines.get(line + 1).filter(|_| at == self.doc.lines[line].range.end);
        self.delete(at..next.map_or(to, |l| to.max(l.content)), intent, cx);
    }

    fn delete_next(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_forward(edit::step(&self.text, self.head.at, true), Intent::Delete, cx);
    }

    fn delete_word_before(&mut self, _: &DeleteToPreviousWordStart, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.head.at;
        // Right after a marker it takes that off, as Backspace does
        if edit::backspace(&self.text, &self.doc, at).is_some() {
            return self.backspace(&Backspace, window, cx);
        }
        if !self.delete_selection(cx) {
            self.delete(edit::step_word(&self.text, at, false)..at, Intent::Whole, cx);
        }
    }

    fn delete_word_after(&mut self, _: &DeleteToNextWordEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_forward(edit::step_word(&self.text, self.head.at, true), Intent::Whole, cx);
    }

    fn delete_to_row_start(&mut self, _: &DeleteToBeginningOfLine, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.head.at;
        let start = self.layout.row_edge(&self.doc, self.head, false).at;
        if self.selected_range().is_empty() && (start >= at || self.doc.lines[self.doc.line_at(at)].content == at) {
            return self.backspace(&Backspace, window, cx);
        }
        if !self.delete_selection(cx) {
            self.delete(start..at, Intent::Whole, cx);
        }
    }

    fn delete_to_row_end(&mut self, _: &DeleteToEndOfLine, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.layout.row_edge(&self.doc, self.head, true).at;
        let to = if end > self.head.at { end } else { edit::step(&self.text, self.head.at, true) };
        self.delete_forward(to, Intent::Whole, cx);
    }

    fn enter(&mut self, key: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        self.apply(edit::enter(&self.text, &self.doc, &self.selected_range(), key.shift), Intent::Whole, cx);
        cx.emit(InputEvent::PressEnter { secondary: key.secondary, shift: key.shift });
    }

    fn tab(&mut self, back: bool, moves_focus: bool, cx: &mut Context<Self>) {
        match edit::tab(&self.text, &self.doc, &self.selected_range(), back) {
            Tab::Edit(change) => self.apply(change, Intent::Whole, cx),
            Tab::Nothing => {}
            Tab::Leave if moves_focus => cx.propagate(),
            Tab::Leave => {}
        }
    }

    fn go_through_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(select) = self.history.go(&mut self.text, redo) else { return };
        (self.anchor, self.head) = (select.start, Place { at: select.end, upper: false });
        self.marked = None;
        self.edited();
        self.restart_blink(cx);
        cx.emit(InputEvent::Change);
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.selected_range();
        if range.is_empty() {
            return cx.propagate();
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.text[range].to_string()));
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.selected_range();
        if !range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[range].to_string()));
            self.delete_selection(cx);
        }
    }

    fn paste_text(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()).filter(|t| !t.is_empty()) else {
            return;
        };
        self.apply(Change::new(self.selected_range(), clean(&text)), Intent::Whole, cx);
    }
}

// ---------- moving ----------

impl BodyEditor {
    fn move_to(&mut self, place: Place, select: bool, cx: &mut Context<Self>) {
        self.head = place;
        if !select {
            self.anchor = place.at;
        }
        self.goal_x = None;
        self.follow = true;
        self.history.set_apart();
        self.restart_blink(cx);
        cx.notify();
    }

    fn move_head(&mut self, at: usize, select: bool, cx: &mut Context<Self>) {
        self.move_to(Place { at, upper: false }, select, cx);
    }

    /// Left and Right: to the selection's end on that side, or one character
    fn sideways(&mut self, forward: bool, select: bool, cx: &mut Context<Self>) {
        let range = self.selected_range();
        let at = match (range.is_empty() || select, forward) {
            (true, _) => edit::step(&self.text, self.head.at, forward),
            (false, true) => range.end,
            (false, false) => range.start,
        };
        self.move_head(at, select, cx);
    }

    /// Up and Down by one row, or by `page`
    fn vertical(&mut self, down: bool, page: Option<Pixels>, select: bool, cx: &mut Context<Self>) {
        let zero = gpui_kit::px(0.);
        let caret = self.layout.caret(&self.doc, self.head);
        let x = self.goal_x.unwrap_or(caret.origin.x);
        let Some(line) = self.layout.lines.get(self.doc.line_at(self.head.at)) else { return };
        let y = match (page, down) {
            (Some(page), true) => caret.top() + page,
            (Some(page), false) => (caret.top() - page).max(if caret.top() > zero { zero } else { -gpui_kit::px(1.) }),
            (None, true) => caret.bottom() + gpui_kit::px(1.),
            // From the first row, over the gap a heading has above it
            (None, false) if caret.top() <= line.y + line.shaped.gap_above => line.y - gpui_kit::px(1.),
            (None, false) => caret.top() - gpui_kit::px(1.),
        };
        let place = if y < zero {
            Place::default()
        } else if y >= self.layout.height {
            Place { at: self.text.len(), upper: false }
        } else {
            self.layout.place_at(&self.text, &self.doc, point(x, y))
        };
        self.move_to(place, select, cx);
        self.goal_x = Some(x);
    }

    fn page(&self) -> Option<Pixels> {
        Some((self.scroll.viewport().size.height * 0.9).max(gpui_kit::px(20.)))
    }

    fn go_to_row_edge(&mut self, end: bool, select: bool, cx: &mut Context<Self>) {
        let place = self.layout.row_edge(&self.doc, self.head, end);
        self.move_to(place, select, cx);
    }

    fn by_word(&mut self, forward: bool, select: bool, cx: &mut Context<Self>) {
        self.move_head(edit::step_word(&self.text, self.head.at, forward), select, cx);
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        if kiln_ui::theme::is_installed(cx) && !cx.kiln_theme().motion.caret_blink {
            return;
        }
        self._blink = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(BLINK).await;
            let blinked = this.update(cx, |this, cx| {
                this.caret_on = !this.caret_on;
                cx.notify();
            });
            if blinked.is_err() {
                break;
            }
        });
    }
}

// ---------- the mouse ----------

impl BodyEditor {
    fn place_at(&self, at: Point<Pixels>) -> Place {
        let view = self.scroll.viewport();
        let at = at - view.origin - point(gpui_kit::px(0.), self.scroll.y());
        self.layout.place_at(&self.text, &self.doc, at)
    }

    fn unit_at(&self, unit: Unit, at: usize) -> Range<usize> {
        let line = &self.doc.lines[self.doc.line_at(at)];
        match unit {
            Unit::Character => at..at,
            Unit::Word => edit::word_at(&self.text, &(line.content..line.range.end), at.max(line.content)),
            Unit::Line => line.content..line.range.end,
        }
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.marked = None;
        let place = self.place_at(ev.position);
        if ev.button == MouseButton::Right {
            let range = self.selected_range();
            if range.is_empty() || !(range.start..=range.end).contains(&place.at) {
                self.move_to(place, false, cx);
            }
            return;
        }
        let shown_for = self.laid_out.and_then(|l| l.1);
        let unit = match ev.click_count {
            0 | 1 => Unit::Character,
            2 => Unit::Word,
            _ => Unit::Line,
        };
        let origin = if ev.modifiers.shift { self.anchor..self.anchor } else { self.unit_at(unit, place.at) };
        if ev.modifiers.shift {
            self.move_to(place, true, cx);
        } else if unit == Unit::Character {
            self.move_to(place, false, cx);
        } else {
            self.anchor = origin.start;
            self.move_head(origin.end, true, cx);
        }
        let scroll = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(DRAG_SCROLL).await;
            if this.update(cx, |this, cx| this.drag_past_edge(cx)).is_err() {
                break;
            }
        });
        self.drag = Some(Drag { unit, origin, shown_for, pointer: ev.position, _scroll: scroll });
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn mouse_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let place = self.place_at(position);
        let Some(drag) = &mut self.drag else { return };
        if drag.pointer == position && drag.unit != Unit::Character {
            return;
        }
        drag.pointer = position;
        let (unit, origin) = (drag.unit, drag.origin.clone());
        let to = self.unit_at(unit, place.at);
        let (anchor, head) = if to.start < origin.start { (origin.end, to.start) } else { (origin.start, to.end.max(origin.end)) };
        // By characters, exactly where the pointer is
        let head = if unit == Unit::Character { place } else { Place { at: head, upper: false } };
        if (self.anchor, self.head) != (anchor, head) {
            self.anchor = anchor;
            self.move_to(head, true, cx);
        }
    }

    /// The pointer holds still past the edge: the text keeps scrolling
    fn drag_past_edge(&mut self, cx: &mut Context<Self>) {
        let view = self.scroll.viewport();
        if let Some(at) = self.drag.as_ref().map(|d| d.pointer) {
            if at.y < view.top() || at.y > view.bottom() {
                self.mouse_drag(at, cx);
            }
        }
    }

    pub fn mouse_up(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    fn wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = ev.delta.pixel_delta(window.line_height());
        if delta.y.abs() < delta.x.abs() || self.scroll.room() == gpui_kit::px(0.) {
            return; // the page's to scroll
        }
        let before = self.scroll.y();
        self.scroll.set_y(before + delta.y);
        cx.stop_propagation();
        if self.scroll.y() != before {
            cx.notify();
        }
    }
}

// ---------- drawing (for the element) ----------

impl BodyEditor {
    /// Lay the text out `width` wide and return the height the editor wants
    pub fn lay_out(&mut self, look: &Look, width: Pixels, window: &Window) -> Pixels {
        let caret = match &self.drag {
            Some(d) => d.shown_for,
            None => self.focus.is_focused(window).then_some(self.head.at),
        };
        if self.laid_out != Some((self.edits, caret)) || !self.layout.is_for(look, width) {
            self.layout.update(&self.text, &self.doc, caret, look, width, window);
            self.laid_out = Some((self.edits, caret));
        }
        match self.rows {
            Some((min, max)) => self.layout.height.max(look.line_height * min as f32).min(look.line_height * max as f32),
            None => self.layout.height.max(look.line_height),
        }
    }

    /// Fix the scroll for where the editor ended up, following the caret if it moved
    pub fn settle_scroll(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.scroll.set_extent(bounds, self.layout.height);
        if !std::mem::take(&mut self.follow) {
            return;
        }
        let caret = self.layout.caret(&self.doc, self.head);
        let y = self.scroll.y();
        if caret.top() + y < gpui_kit::px(0.) {
            self.scroll.set_y(-caret.top());
        } else if caret.bottom() + y > bounds.size.height {
            self.scroll.set_y(bounds.size.height - caret.bottom());
        }
        if self.focus.is_focused(window) {
            window.invalidate_character_coordinates();
            self.scroll_page(caret + bounds.origin + point(gpui_kit::px(0.), self.scroll.y()), cx);
        }
    }

    fn scroll_page(&self, caret: Bounds<Pixels>, cx: &mut Context<Self>) {
        let Some(page) = self.page.clone().filter(|_| !self.fill) else { return };
        let view = page.bounds();
        // Below the text come the card's edge and its row of buttons
        let below = caret.bottom() + px(84.) - view.bottom();
        let above = view.top() + px(8.) - caret.top();
        let by = if above > gpui_kit::px(0.) {
            above
        } else if below > gpui_kit::px(0.) {
            -below
        } else {
            return;
        };
        let mut offset = page.offset();
        offset.y = (offset.y + by).max(-page.max_offset().y).min(gpui_kit::px(0.));
        if offset != page.offset() {
            page.set_offset(offset);
            // The page is already placed for this frame
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                this.update(cx, |_, cx| cx.notify()).ok();
            });
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn doc(&self) -> &Doc {
        &self.doc
    }

    pub fn head(&self) -> Place {
        self.head
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn scroll_y(&self) -> Pixels {
        self.scroll.y()
    }

    /// Where the caret is on screen, once the frame has been laid out
    pub fn caret_in_window(&self) -> Bounds<Pixels> {
        self.layout.caret(&self.doc, self.head) + self.scroll.viewport().origin + point(gpui_kit::px(0.), self.scroll.y())
    }

    pub fn fills(&self) -> bool {
        self.fill
    }

    pub fn hint(&self) -> Option<SharedString> {
        (self.text.is_empty() && !self.placeholder.is_empty()).then(|| self.placeholder.clone())
    }

    pub fn shows_caret(&self, window: &Window) -> bool {
        self.caret_on && self.focus.is_focused(window) && window.is_window_active()
    }

    pub fn focus_ref(&self) -> &FocusHandle {
        &self.focus
    }
}

impl Render for BodyEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("body-editor")
            // gpui-kit's text keys, bound for its own inputs
            .key_context("Input")
            .track_focus(&self.focus)
            .role(Role::MultilineTextInput)
            .when(window.is_a11y_active(), |d| d.aria_value(self.text.clone()))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete_next))
            .on_action(cx.listener(Self::delete_word_before))
            .on_action(cx.listener(Self::delete_word_after))
            .on_action(cx.listener(Self::delete_to_row_start))
            .on_action(cx.listener(Self::delete_to_row_end))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(|this, _: &IndentInline, _, cx| this.tab(false, true, cx)))
            .on_action(cx.listener(|this, _: &OutdentInline, _, cx| this.tab(true, true, cx)))
            .on_action(cx.listener(|this, _: &Indent, _, cx| this.tab(false, false, cx)))
            .on_action(cx.listener(|this, _: &Outdent, _, cx| this.tab(true, false, cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.go_through_history(false, cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.go_through_history(true, cx)))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste_text))
            .on_action(cx.listener(|this, _: &MoveLeft, _, cx| this.sideways(false, false, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, _, cx| this.sideways(true, false, cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.sideways(false, true, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.sideways(true, true, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.vertical(false, None, false, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.vertical(true, None, false, cx)))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.vertical(false, None, true, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.vertical(true, None, true, cx)))
            .on_action(cx.listener(|this, _: &MovePageUp, _, cx| this.vertical(false, this.page(), false, cx)))
            .on_action(cx.listener(|this, _: &MovePageDown, _, cx| this.vertical(true, this.page(), false, cx)))
            .on_action(cx.listener(|this, _: &MoveHome, _, cx| this.go_to_row_edge(false, false, cx)))
            .on_action(cx.listener(|this, _: &MoveEnd, _, cx| this.go_to_row_edge(true, false, cx)))
            .on_action(cx.listener(|this, _: &SelectToStartOfLine, _, cx| this.go_to_row_edge(false, true, cx)))
            .on_action(cx.listener(|this, _: &SelectToEndOfLine, _, cx| this.go_to_row_edge(true, true, cx)))
            .on_action(cx.listener(|this, _: &MoveToPreviousWord, _, cx| this.by_word(false, false, cx)))
            .on_action(cx.listener(|this, _: &MoveToNextWord, _, cx| this.by_word(true, false, cx)))
            .on_action(cx.listener(|this, _: &SelectToPreviousWordStart, _, cx| this.by_word(false, true, cx)))
            .on_action(cx.listener(|this, _: &SelectToNextWordEnd, _, cx| this.by_word(true, true, cx)))
            .on_action(cx.listener(|this, _: &MoveToStart, _, cx| this.move_head(0, false, cx)))
            .on_action(cx.listener(|this, _: &MoveToEnd, _, cx| this.move_head(this.text.len(), false, cx)))
            .on_action(cx.listener(|this, _: &SelectToStart, _, cx| this.move_head(0, true, cx)))
            .on_action(cx.listener(|this, _: &SelectToEnd, _, cx| this.move_head(this.text.len(), true, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.anchor = 0;
                this.move_head(this.text.len(), true, cx);
                // The view stays where it is
                this.follow = false;
            }))
            .on_action(cx.listener(|_, _: &ShowCharacterPalette, window, _| window.show_character_palette()))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::wheel))
            .cursor_text()
            .relative()
            .w_full()
            .when(self.fill, |d| d.h_full())
            .child(EditorElement::new(cx.entity()))
            .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.scroll)))
    }
}

// ---------- the system's text input ----------

impl BodyEditor {
    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let start = edit::from_utf16(&self.text, range.start);
        start..edit::from_utf16(&self.text, range.end).max(start)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        edit::to_utf16(&self.text, range.start)..edit::to_utf16(&self.text, range.end)
    }

    /// What the input method means to replace: what it says, else the text it's working on
    fn input_target(&self, range: Option<Range<usize>>) -> Range<usize> {
        range.map(|r| self.range_from_utf16(&r)).or(self.marked.clone()).unwrap_or(self.selected_range())
    }
}

impl EntityInputHandler for BodyEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range);
        *adjusted = Some(self.range_to_utf16(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected_range()), reversed: self.head.at < self.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            self.history.set_apart();
            cx.notify();
        }
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.input_target(range);
        self.marked = None;
        self.apply(Change::new(range, clean(text)), Intent::Typing, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.input_target(range);
        let text = clean(text);
        let mark = range.start..range.start + text.len();
        let mut change = Change::new(range, text);
        if let Some(sel) = selected {
            // Counted within the new text
            let at = |i| mark.start + edit::from_utf16(&change.text, i);
            change.select = at(sel.start)..at(sel.end);
        }
        self.apply(change, Intent::Composing, cx);
        self.marked = (!mark.is_empty()).then_some(mark);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range);
        let start = self.layout.caret(&self.doc, Place { at: range.start, upper: false });
        let end = self.layout.caret(&self.doc, Place { at: range.end, upper: true });
        let width = if end.top() == start.top() { end.left() - start.left() } else { gpui_kit::px(0.) };
        let origin = start.origin + bounds.origin + point(gpui_kit::px(0.), self.scroll.y());
        Some(Bounds::new(origin, size(width, start.size.height)))
    }

    fn character_index_for_point(&mut self, at: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(edit::to_utf16(&self.text, self.place_at(at).at))
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.range_from_utf16(&range);
        self.set_selected_range(range, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }
}
