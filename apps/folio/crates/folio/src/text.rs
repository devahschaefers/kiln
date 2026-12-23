//! Selecting and copying the pages' text, and the pages' right-click menu. The page text comes
//! from the workers (see `folio_engine::text`); here it's only looked up. Highlights are drawn
//! over the pages as shapes, so they're crisp at every zoom.

use crate::app::FolioApp;
use crate::theme;
use folio_core::select::{step, Pos, Selection, Step};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::{PopoverDivider, PopoverItem};
use std::time::Instant;

/// A drag that comes within this of the canvas's top or bottom (or goes past it) scrolls: a
/// maximised window leaves no room past its edge
const DRAG_EDGE: f64 = 28.;
/// How fast: px per frame for each px into the edge zone (and past it)
const DRAG_SCROLL: f64 = 0.35;
const DRAG_SCROLL_MAX: f64 = 60.;
/// A copy waiting longer than this for pages' text gives up and says so
const COPY_WAIT: std::time::Duration = std::time::Duration::from_secs(12);

#[derive(Default)]
pub struct TextUi {
    pub sel: Option<Selection>,
    /// A drag selecting text is under way: the pointer on the canvas
    pub drag: Option<(f64, f64)>,
    /// Where it was pressed (scrolling at the edges waits until the drag has moved)
    press: (f64, f64),
    pub over_text: bool,
    /// The right-click menu: where it opened (window coordinates)
    pub menu: Option<Point<Pixels>>,
    /// A copy waiting for some pages' text
    pending_copy: Option<(Selection, Instant)>,
    /// What was copied last (dev steps read it)
    pub copied: Option<String>,
}

/// What a highlight over the page is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hl {
    Selection,
    Match,
    Current,
    /// A cited passage glowing, at this strength (of 255)
    Flash(u8),
}

impl TextUi {
    /// A copy is waiting for pages' text
    pub fn waiting(&self) -> bool {
        self.pending_copy.is_some()
    }
}

impl FolioApp {
    /// The caret under a point of the canvas, if that page's text is here (asked for if not)
    fn caret_at(&mut self, x: f64, y: f64) -> Option<Pos> {
        let v = self.doc.viewer.as_mut()?;
        let (page, px, py) = v.point_on_page(x, y)?;
        let Some(t) = v.text(page) else {
            v.want_text(page);
            return None;
        };
        Some(Pos::new(page, t.hit(px, py)?))
    }

    /// A press on the pages (not on a link): a click places, double-click selects a word,
    /// triple-click a line, shift-click extends
    pub fn text_press(&mut self, x: f64, y: f64, clicks: usize, shift: bool, cx: &mut Context<Self>) {
        self.doc.text.menu = None;
        let Some(pos) = self.caret_at(x, y) else {
            if !shift {
                self.doc.text.sel = None;
            }
            cx.notify();
            return;
        };
        match (&mut self.doc.text.sel, shift) {
            (Some(sel), true) => sel.extend_to(pos),
            _ => {
                let v = self.doc.viewer.as_ref().unwrap();
                let t = v.text(pos.page as usize).unwrap().clone();
                self.doc.text.sel = Some(Selection::click(&t, pos.page as usize, pos.caret as usize, clicks));
            }
        }
        self.doc.text.drag = Some((x, y));
        self.doc.text.press = (x, y);
        cx.notify();
    }

    /// The pointer moved while selecting
    pub fn text_drag(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.doc.text.drag.is_none() {
            return;
        }
        self.doc.text.drag = Some((x, y));
        self.drag_to(x, y);
        cx.notify();
    }

    fn drag_to(&mut self, x: f64, y: f64) {
        let Some(pos) = self.caret_at(x, y) else { return };
        let Some(v) = self.doc.viewer.as_ref() else { return };
        let Some(t) = v.text(pos.page as usize).cloned() else { return };
        if let Some(sel) = self.doc.text.sel.as_mut() {
            sel.drag(&t, pos.page as usize, pos.caret as usize);
        }
    }

    /// The button came up: a selection stays, and so does a bare caret (a shift-click extends
    /// from it)
    pub fn text_release(&mut self, cx: &mut Context<Self>) {
        if self.doc.text.drag.take().is_some() {
            self.selection_settled(cx);
            cx.notify();
        }
        // A mark tool's drag: the words go marked
        self.markup_marked(cx);
    }

    /// While a drag is near or past the top or bottom of the canvas, scroll towards it (each
    /// frame, whether or not the pointer moves)
    pub fn drag_scroll(&mut self) -> bool {
        let Some((x, y)) = self.doc.text.drag else { return false };
        let Some(v) = self.doc.viewer.as_mut() else { return false };
        let (px, py) = self.doc.text.press;
        if (x - px).abs().max((y - py).abs()) < 4. {
            return false;
        }
        let edge = DRAG_EDGE.min(v.view_h / 4.);
        let past = if y < edge { y - edge } else if y > v.view_h - edge { y - (v.view_h - edge) } else { 0. };
        if past == 0. {
            return false;
        }
        let dy = (past * DRAG_SCROLL).clamp(-DRAG_SCROLL_MAX, DRAG_SCROLL_MAX);
        let before = v.sy;
        v.jump_to(v.sy + dy);
        let moved = v.sy != before;
        self.drag_to(x, y.clamp(0., self.doc.viewer.as_ref().map_or(0., |v| v.view_h)));
        // At the document's end there's nothing left to scroll: stop asking for frames
        moved
    }

    /// Whether the pointer is over text (the I-beam)
    pub fn text_hover(&mut self, x: f64, y: f64) -> bool {
        let over = self.doc.viewer.as_ref().and_then(|v| {
            let (page, px, py) = v.point_on_page(x, y)?;
            let r = v.page_on_canvas(page);
            if x < r.x || x > r.x + r.w || y < r.y || y > r.y + r.h {
                return Some(false);
            }
            Some(v.text(page)?.over_text(px, py))
        });
        over.unwrap_or(false)
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return };
        self.doc.text.sel = Some(Selection::all(v.pages));
        cx.notify();
    }

    /// Shift-arrows: move the selection's free end
    pub fn extend_selection(&mut self, dir: Step, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let Some(sel) = self.doc.text.sel.as_mut() else { return };
        let pages = v.pages;
        let focus = step(sel.focus, dir, pages, |p| v.text(p).map(|t| &**t));
        sel.extend_to(focus);
        // The next page's text, for the step after
        v.want_text(focus.page as usize);
        if focus.page > 0 {
            v.want_text(focus.page as usize - 1);
        }
        cx.notify();
    }

    /// The selected text: pages wholly selected come from the index, the ends from the pages'
    /// own text; None while some haven't come (they're asked for)
    pub(crate) fn selection_text(&mut self, sel: &Selection) -> Option<String> {
        let v = self.doc.viewer.as_mut()?;
        let (a, b) = sel.range();
        let mut out = String::new();
        let mut missing = false;
        for p in a.page as usize..=(b.page as usize).min(v.pages.saturating_sub(1)) {
            let whole = (p > a.page as usize || a.caret == 0) && (p < b.page as usize || b.caret == u32::MAX);
            let piece = match v.text(p) {
                Some(t) => Some(sel.on_page(p, t.chars.len()).map_or(String::new(), |(s, e)| t.copy(s, e).to_string())),
                None if whole => v.index.pages.get(p).cloned().flatten().map(|s| s.to_string()),
                None => None,
            };
            match piece {
                Some(s) if s.is_empty() => {}
                Some(s) => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&s);
                }
                None => {
                    missing = true;
                    if whole {
                        v.start_index();
                    } else {
                        v.want_text(p);
                    }
                }
            }
        }
        (!missing).then_some(out)
    }

    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        self.doc.text.menu = None;
        let Some(sel) = self.doc.text.sel.filter(|s| !s.is_empty()) else { return };
        match self.selection_text(&sel) {
            Some(s) => self.put_on_clipboard(s, false, cx),
            None => {
                self.doc.text.pending_copy = Some((sel, Instant::now()));
                self.notice("Copying…", cx);
                // If the text never comes (a worker that keeps dying on a page), say so
                let tab = self.doc.id;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(COPY_WAIT).await;
                    this.update(cx, |this, cx| {
                        this.in_doc(tab, |this| {
                            if this.doc.text.pending_copy.is_some_and(|(_, t)| t.elapsed() >= COPY_WAIT) {
                                this.doc.text.pending_copy = None;
                                this.tell("Couldn't copy: the text isn't ready yet. Try again in a moment.", cx);
                            }
                        })
                    })
                    .ok();
                })
                .detach();
            }
        }
        if let Some(v) = self.doc.viewer.as_mut() {
            v.pump(&mut self.engine);
        }
        cx.notify();
    }

    fn put_on_clipboard(&mut self, s: String, waited: bool, cx: &mut Context<Self>) {
        crate::trace(format_args!("copied {} characters", s.chars().count()));
        cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
        // Kept only for the dev steps that check what was copied (⌘A on a big book is MBs)
        if crate::dev::requested() {
            self.doc.text.copied = Some(s);
        }
        if waited {
            self.notice("Copied", cx);
        }
    }

    /// After workers' answers: a copy that was waiting for text may be done
    pub fn retry_copy(&mut self, cx: &mut Context<Self>) {
        let Some((sel, _)) = self.doc.text.pending_copy else { return };
        if let Some(s) = self.selection_text(&sel) {
            self.doc.text.pending_copy = None;
            self.put_on_clipboard(s, true, cx);
        }
    }

    pub fn copy_pending(&self) -> bool {
        self.doc.text.pending_copy.is_some()
    }

    /// A right-click on the pages: the menu, and the word under the pointer selected if the
    /// click is outside the selection
    pub fn open_menu(&mut self, at: Point<Pixels>, x: f64, y: f64, cx: &mut Context<Self>) {
        if let Some(pos) = self.caret_at(x, y) {
            let inside = self.doc.text.sel.is_some_and(|s| {
                let (a, b) = s.range();
                pos >= a && pos <= b && !s.is_empty()
            });
            if !inside && self.text_hover(x, y) {
                let t = self.doc.viewer.as_ref().and_then(|v| v.text(pos.page as usize).cloned());
                if let Some(t) = t {
                    let sel = Selection::click(&t, pos.page as usize, pos.caret as usize, 2);
                    self.doc.text.sel = (!sel.is_empty()).then_some(sel);
                }
            }
        }
        self.doc.text.menu = Some(at);
        cx.notify();
    }

    pub fn context_menu(&self, max_h: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.doc.text.menu?;
        let can_copy = self.doc.text.sel.is_some_and(|s| !s.is_empty());
        let shortcut = |k: &'static str| div().ml_auto().pl(px(24.)).text_color(theme::ink_subtle()).child(k);
        let mod_key = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let item = |id: &'static str, label: &'static str, enabled: bool| {
            PopoverItem::new(id, false).gap(px(8.)).when(!enabled, |d| d.text_color(theme::ink_subtle()).cursor_default()).child(label)
        };
        let menu = kiln_ui::ContextMenu::new(at, max_h)
            .child(
                item("copy", "Copy", can_copy)
                    .child(shortcut(if cfg!(target_os = "macos") { "⌘C" } else { "Ctrl+C" }))
                    .when(can_copy, |d| d.on_click(cx.listener(|this, _, _, cx| this.copy_selection(cx)))),
            )
            .child(
                item("select-all", "Select All", true)
                    .child(shortcut(if mod_key == "⌘" { "⌘A" } else { "Ctrl+A" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.doc.text.menu = None;
                        this.select_all(cx);
                    })),
            )
            .child(PopoverDivider::new())
            .child(
                item("ask", "Ask", true)
                    .child(shortcut(if mod_key == "⌘" { "⌘↩" } else { "Ctrl+Enter" }))
                    .on_click(cx.listener(|this, _, window, cx| this.ask_about_selection(window, cx))),
            );
        Some(menu.into_any_element())
    }

    /// The highlights to draw on the pages in view: (page, rect as fractions of the page, kind)
    pub fn highlights(&self) -> Vec<(usize, [f32; 4], Hl)> {
        let mut out = Vec::new();
        let Some(v) = self.doc.viewer.as_ref() else { return out };
        for page in v.visible_pages() {
            out.extend(self.flash_on(page).into_iter().map(|(r, k)| (page, r, Hl::Flash((k * 255.) as u8))));
            let Some(t) = v.text(page) else { continue };
            let frac = |r: [f32; 4]| [r[0] / t.w, r[1] / t.h, r[2] / t.w, r[3] / t.h];
            if let Some(f) = self.doc.find.as_ref() {
                for (k, &(s, e)) in f.hits_on(page).iter().enumerate() {
                    let (a, b) = t.chars_of(s as usize, e as usize);
                    let kind = if f.current == Some((page as u32, k as u32)) { Hl::Current } else { Hl::Match };
                    out.extend(t.rects(a, b).into_iter().map(|r| (page, frac(r), kind)));
                }
            }
            if let Some((a, b)) = self.doc.text.sel.and_then(|s| s.on_page(page, t.chars.len())) {
                out.extend(t.rects(a, b).into_iter().map(|r| (page, frac(r), Hl::Selection)));
            }
        }
        out
    }
}

/// A highlight's fill and edge over the page
pub fn hl_colors(kind: Hl, night: bool) -> (Hsla, Option<Hsla>) {
    match kind {
        Hl::Selection => (theme::alpha(theme::accent(), if night { 0.42 } else { 0.28 }), None),
        Hl::Match => (theme::alpha(theme::hsl(46., 95., 55.), if night { 0.34 } else { 0.42 }), None),
        Hl::Current => (theme::alpha(theme::hsl(28., 95., 55.), 0.55), Some(theme::hsl(24., 90., 45.))),
        Hl::Flash(k) => {
            let k = f32::from(k) / 255.;
            (theme::alpha(theme::accent(), k * if night { 0.5 } else { 0.38 }), Some(theme::alpha(theme::accent(), k * 0.9)))
        }
    }
}
