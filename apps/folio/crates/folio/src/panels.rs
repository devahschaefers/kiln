//! The side panel beside the pages: thumbnails, the outline, bookmarks. It slides in and out
//! (its width animates with the theme's motion; the pages stretch while it moves and go sharp
//! when it stops), and draws only what is in sight: the thumbnails are positioned from their own
//! page column (`Viewer::thumb_layout`), the outline is a uniform list.

use crate::app::{fmt_n, FolioApp};
use crate::theme::{self, alpha};
use crate::viewer::Viewer;
use folio_engine::OutlineItem;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::motion::Easing;
use kiln_ui::{px as zpx, Button, ButtonVariant};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The panel's width when open, unzoomed points: by default, and the range it can be dragged to
pub const PANEL_W: f32 = 232.;
pub const PANEL_MIN: f32 = 180.;
pub const PANEL_MAX: f32 = 480.;
/// The widest thumbnail at the default width (they grow a little with the panel)
const THUMB_W: f64 = 120.;
/// Above the first thumbnail, between them (room for the page number under each)
const THUMB_PAD: f64 = 18.;
const THUMB_GAP: f64 = 34.;
/// An outline row's height
const ROW_H: f32 = 28.;
/// Outlines longer than this start with only their top level showing
const EXPAND_ALL_UP_TO: usize = 80;
/// How long the view must be still before a long outline is first laid out
const OUTLINE_STILL: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Thumbs,
    Outline,
    Bookmarks,
}

impl Panel {
    pub fn name(self) -> &'static str {
        match self {
            Panel::Thumbs => "thumbs",
            Panel::Outline => "outline",
            Panel::Bookmarks => "bookmarks",
        }
    }

    pub fn parse(s: &str) -> Option<Panel> {
        match s {
            "thumbs" => Some(Panel::Thumbs),
            "outline" => Some(Panel::Outline),
            "bookmarks" => Some(Panel::Bookmarks),
            _ => None,
        }
    }
}

/// Which outline rows show (the rest are inside a collapsed entry)
#[derive(Default)]
pub struct OutlineRows {
    /// Indices into the outline, in order
    pub rows: Vec<usize>,
    /// Entries with children
    pub parents: HashSet<usize>,
    pub collapsed: HashSet<usize>,
    /// The outline these were made from
    of: Option<Arc<Vec<OutlineItem>>>,
    /// The list has been laid out once (the first layout of a long outline's rows, ~10 ms of
    /// text shaping, waits for the view to be still)
    pub shown: bool,
    /// A wake-up is due to show it
    wake: bool,
}

impl OutlineRows {
    /// Collapsed entries at the start: none for a short outline, every parent below the top
    /// level for a long one
    fn reset(&mut self, items: &Arc<Vec<OutlineItem>>) {
        self.parents = (0..items.len()).filter(|&i| items.get(i + 1).is_some_and(|n| n.level > items[i].level)).collect();
        self.collapsed = if items.len() <= EXPAND_ALL_UP_TO { HashSet::new() } else { self.parents.clone() };
        self.of = Some(items.clone());
        self.shown = false;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let Some(items) = self.of.clone() else { return };
        self.rows.clear();
        // Skip everything deeper than a collapsed entry until the level comes back up
        let mut hide_below: Option<u16> = None;
        for (i, it) in items.iter().enumerate() {
            if let Some(l) = hide_below {
                if it.level > l {
                    continue;
                }
                hide_below = None;
            }
            self.rows.push(i);
            if self.collapsed.contains(&i) {
                hide_below = Some(it.level);
            }
        }
    }

    /// Bring them up to date with the viewer's outline
    pub fn sync(&mut self, outline: Option<&Arc<Vec<OutlineItem>>>) {
        match (outline, &self.of) {
            (Some(o), Some(mine)) if Arc::ptr_eq(o, mine) => {}
            (Some(o), _) => self.reset(o),
            (None, _) => *self = OutlineRows::default(),
        }
    }

    pub fn toggle(&mut self, i: usize) {
        if !self.collapsed.remove(&i) {
            self.collapsed.insert(i);
        }
        self.rebuild();
    }

    /// The row showing entry `i`: its own, or that of the collapsed entry it's inside
    pub fn row_of(&self, i: usize) -> Option<usize> {
        match self.rows.binary_search(&i) {
            Ok(r) => Some(r),
            Err(0) => None,
            // The row before: the entry it's hidden in (or a sibling above, at worst)
            Err(r) => Some(r - 1),
        }
    }
}

pub struct Sidebar {
    /// What it shows (kept while it closes, so it slides out with its content)
    pub panel: Panel,
    pub open: bool,
    /// Sliding: from width, to width, since
    anim: Option<(f32, f32, Instant)>,
    /// The thumbnail column's scroll
    pub thumb_sy: f64,
    /// The panel's own height (last frame), logical px
    pub height: f64,
    /// The page the panels last showed as current (to follow the reader)
    last_page: Option<usize>,
    last_section: Option<usize>,
    pub outline: OutlineRows,
    pub outline_scroll: UniformListScrollHandle,
    /// Its width when open (dragged by its edge, remembered), unzoomed points
    pub panel_w: f32,
    /// The width it has now: `panel_w`, or less when the window is narrow (`ask::fit_columns`)
    pub fit_w: f32,
    /// The widest the window allows now, beside the Ask panel (`ask::fit_columns`)
    pub max_w: f32,
    /// Open, but hidden this frame: the window is too narrow for it and the pages
    pub squeezed: bool,
    /// Asked for after the Ask panel: in a window too narrow for both, Ask steps aside
    pub first: bool,
    /// Its edge or a list's scrollbar being dragged
    pub drag: Option<PanelDrag>,
    /// The lists' scrollbars show while scrolling, on hover, while dragged
    pub bar_until: Option<Instant>,
    pub hover: bool,
    /// The shown list's top in the window (last frame), px
    pub list_top: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PanelDrag {
    /// The edge: where the pointer and the width were when it began (window px, points)
    Edge { x0: f32, w0: f32 },
    /// A list's scrollbar, grabbed this far below its thumb's top (px)
    Bar { grab: f32 },
}

/// A slim scrollbar over a list: where its thumb is, px from the list's top
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub top: f32,
    pub len: f32,
}

impl Bar {
    /// For a list `view` tall showing `content` from `offset` (all px); none if it all fits
    pub fn of(offset: f32, content: f32, view: f32) -> Option<Bar> {
        if content <= view + 0.5 || view <= 8. {
            return None;
        }
        let track = view - 8.;
        let len = (track * view / content).clamp(28., track);
        let max = content - view;
        Some(Bar { top: 4. + (offset / max).clamp(0., 1.) * (track - len), len })
    }

    /// The offset that puts the thumb's top (less `grab`) at `y`
    pub fn offset_at(y: f32, grab: f32, content: f32, view: f32) -> f32 {
        let Some(b) = Bar::of(0., content, view) else { return 0. };
        let track = view - 8.;
        ((y - 4. - grab) / (track - b.len).max(1.)).clamp(0., 1.) * (content - view)
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        Sidebar {
            panel: Panel::Thumbs,
            open: false,
            anim: None,
            thumb_sy: 0.,
            height: 600.,
            last_page: None,
            last_section: None,
            outline: OutlineRows::default(),
            outline_scroll: UniformListScrollHandle::new(),
            panel_w: PANEL_W,
            fit_w: PANEL_W,
            max_w: PANEL_MAX,
            squeezed: false,
            first: false,
            drag: None,
            bar_until: None,
            hover: false,
            list_top: 0.,
        }
    }
}

fn motion_ms(cx: &App) -> u64 {
    use kiln_ui::theme::ThemeExt;
    if crate::theme::reduce_motion() {
        return 1;
    }
    u64::from(cx.kiln_theme().motion.normal_ms.max(1))
}

impl Sidebar {
    /// The width now (animating, it eases towards open or shut)
    pub fn width(&mut self, now: Instant, cx: &App) -> f32 {
        let full = if self.squeezed { 0. } else { f32::from(zpx(self.fit_w)) };
        let Some((from, to, t0)) = self.anim else { return if self.open { full } else { 0. } };
        let t = (now - t0).as_secs_f32() / Duration::from_millis(motion_ms(cx)).as_secs_f32();
        if t >= 1. {
            self.anim = None;
            return to * full;
        }
        (from + (to - from) * Easing::EaseOutQuint.apply(t)) * full
    }

    pub fn animating(&self) -> bool {
        self.anim.is_some()
    }

    /// Open on `panel`, or shut if it's already showing (`None`: shut, or open what it showed)
    pub fn show(&mut self, panel: Option<Panel>, animate: bool) {
        let open = match panel {
            Some(p) if self.open && self.panel == p => false,
            Some(p) => {
                self.panel = p;
                true
            }
            None => !self.open,
        };
        self.set_open(open, animate);
    }

    pub fn set_open(&mut self, open: bool, animate: bool) {
        if open == self.open {
            return;
        }
        let now = Instant::now();
        // From wherever a slide under way has got to
        let from = match self.anim {
            Some((f, t, t0)) => {
                let k = ((now - t0).as_secs_f32() / 0.3).min(1.);
                f + (t - f) * k
            }
            None => {
                if self.open {
                    1.
                } else {
                    0.
                }
            }
        };
        self.open = open;
        self.anim = animate.then_some((from, if open { 1. } else { 0. }, now));
        self.last_page = None;
        self.last_section = None;
    }

    /// What the store remembers
    pub fn remembered(&self) -> Option<String> {
        self.open.then(|| self.panel.name().to_string())
    }

    /// Size the thumbnail column, follow the reader, and tell the viewer which thumbnails are in
    /// sight (so their previews are rendered and kept)
    pub fn prepare(&mut self, v: &mut Viewer) {
        let showing = self.open || self.anim.is_some();
        let page = v.current_page();
        let t = &mut v.thumb_layout;
        let maxw = t.max_width_pt().max(1.);
        t.zoom = self.thumb_w() / maxw;
        t.gap = THUMB_GAP;
        t.pad_y = THUMB_PAD;
        if !(showing && self.panel == Panel::Thumbs && v.opened) {
            v.thumbs = None;
            return;
        }
        let (_, ch) = t.content_size(f64::from(self.fit_w));
        let max = (ch - self.height).max(0.);
        // Follow the reader: when the current page changes, keep its thumbnail in sight
        if self.last_page != Some(page) {
            self.last_page = Some(page);
            let top = t.page_top(page);
            let h = t.size_pt(page).1 * t.zoom;
            if top - THUMB_PAD < self.thumb_sy || top + h + THUMB_GAP > self.thumb_sy + self.height {
                self.thumb_sy = top + h / 2. - self.height / 2.;
            }
        }
        self.thumb_sy = self.thumb_sy.clamp(0., max);
        let seen = t.visible(self.thumb_sy, self.thumb_sy + self.height);
        // A couple more each way, so a short scroll of the panel finds them ready
        let n = t.len();
        v.thumbs = Some((seen.start.saturating_sub(2), (seen.end + 2).min(n)));
    }

    /// The outline entry to show as current changed: scroll it into sight
    fn follow_section(&mut self, v: &Viewer) -> Option<usize> {
        let cur = v.current_section();
        let row = cur.and_then(|i| self.outline.row_of(i));
        if cur != self.last_section {
            self.last_section = cur;
            if let Some(r) = row {
                self.outline_scroll.scroll_to_item(r, ScrollStrategy::Nearest);
            }
        }
        row
    }

    pub fn scroll_thumbs(&mut self, dy: f64) {
        self.thumb_sy += dy;
        self.scrolled();
    }

    /// The lists scrolled: show their scrollbar for a moment
    pub fn scrolled(&mut self) {
        self.bar_until = Some(Instant::now() + Duration::from_millis(900));
    }

    fn bar_shown(&self) -> bool {
        self.hover || self.drag.is_some() || self.bar_until.is_some_and(|t| t > Instant::now())
    }

    /// The thumbnails' widest page, logical px, at the panel's width
    fn thumb_w(&self) -> f64 {
        (f64::from(self.fit_w) * 0.52).clamp(THUMB_W, 200.)
    }

    /// A new width from the edge dragged to `x` (window px); None when not dragging the edge
    pub fn drag_edge(&mut self, x: f32, point: f32) -> bool {
        let Some(PanelDrag::Edge { x0, w0 }) = self.drag else { return false };
        let max = self.max_w.clamp(PANEL_MIN, PANEL_MAX);
        self.panel_w = (w0 + (x - x0) / point.max(0.1)).clamp(PANEL_MIN, max).round();
        self.fit_w = self.panel_w;
        self.last_page = None;
        true
    }
}

fn tab(id: &'static str, icon: &'static str, tip: &'static str, on: bool) -> Button {
    Button::bare(id)
        .variant(ButtonVariant::Ghost)
        .icon(icon)
        .icon_size(15.)
        .w(zpx(34.))
        .h(zpx(26.))
        .p_0()
        .justify_center()
        .rounded(zpx(6.))
        .icon_color(if on { theme::accent() } else { theme::ink_muted() })
        .when(on, |b| b.bg(alpha(theme::accent(), 0.13)))
        .tooltip(kiln_ui::tooltip(tip))
}

impl FolioApp {
    /// The side panel at its current width (the content keeps its full width and is clipped)
    pub fn sidebar(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let panel = self.doc.sidebar.panel;
        let mk = |k: &str| if cfg!(target_os = "macos") { format!("⌥⌘{k}") } else { format!("Ctrl+Alt+{k}") };
        let tips: [&'static str; 3] = [
            Box::leak(format!("Thumbnails  {}", mk("1")).into_boxed_str()),
            Box::leak(format!("Outline  {}", mk("2")).into_boxed_str()),
            Box::leak(format!("Bookmarks  {}", mk("3")).into_boxed_str()),
        ];
        let header = div()
            .flex_none()
            .h(zpx(40.))
            .flex()
            .items_center()
            .justify_center()
            .gap(zpx(4.))
            .border_b_1()
            .border_color(theme::hairline())
            .child(tab("tab-thumbs", "icons/folio/thumbnails.svg", tips[0], panel == Panel::Thumbs).on_click(cx.listener(|this, _, _, cx| {
                this.show_panel(Some(Panel::Thumbs), true, cx)
            })))
            .child(tab("tab-outline", "icons/folio/outline.svg", tips[1], panel == Panel::Outline).on_click(cx.listener(|this, _, _, cx| {
                this.show_panel(Some(Panel::Outline), true, cx)
            })))
            .child(tab("tab-bookmarks", "icons/folio/bookmark.svg", tips[2], panel == Panel::Bookmarks).on_click(cx.listener(|this, _, _, cx| {
                this.show_panel(Some(Panel::Bookmarks), true, cx)
            })));
        let body = match panel {
            Panel::Thumbs => self.thumbs_panel(cx),
            Panel::Outline => self.outline_panel(cx),
            Panel::Bookmarks => self.bookmarks_panel(cx),
        };
        let edge_on = matches!(self.doc.sidebar.drag, Some(PanelDrag::Edge { .. }));
        let edge = div()
            .id("sidebar-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(6.))
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(2.))
                    .when(edge_on, |d| d.bg(theme::accent()))
                    .when(!edge_on, |d| d.hover(|s| s.bg(alpha(theme::accent(), 0.6)))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    // From the width it has now, which a narrow window may have made less than chosen
                    this.doc.sidebar.panel_w = this.doc.sidebar.fit_w;
                    this.doc.sidebar.drag = Some(PanelDrag::Edge { x0: f32::from(ev.position.x), w0: this.doc.sidebar.panel_w });
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        div()
            .id("sidebar")
            .flex_none()
            .w(px(width))
            .h_full()
            .overflow_hidden()
            .on_hover(cx.listener(|this, h: &bool, _, cx| {
                this.doc.sidebar.hover = *h;
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .w(zpx(self.doc.sidebar.fit_w))
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(theme::sidebar_bg())
                    .border_r_1()
                    .border_color(theme::hairline())
                    .child(header)
                    .child(div().flex_1().min_h_0().relative().child(body))
                    .child(edge),
            )
            .into_any_element()
    }

    fn thumbs_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return div().into_any_element() };
        let t = &v.thumb_layout;
        let sy = self.doc.sidebar.thumb_sy;
        let current = v.current_page();
        let cw = f64::from(self.doc.sidebar.fit_w);
        let seen = t.visible(sy, sy + self.doc.sidebar.height);
        let content_h = t.content_size(cw).1;
        let mut col = div().absolute().inset_0().overflow_hidden();
        for p in seen {
            let r = t.page_rect(p, cw);
            let on = p == current;
            let mut sheet = div()
                .absolute()
                .left(px(r.x as f32))
                .top(px((r.y - sy) as f32))
                .w(px(r.w as f32))
                .h(px(r.h as f32))
                .bg(theme::page_paper(self.night))
                .shadow(theme::thumb_shadows().to_vec());
            if let Some(pic) = v.preview(p) {
                sheet = sheet.child(img(pic.img.clone()).size_full());
            }
            let ring = div()
                .absolute()
                .left(px(r.x as f32 - 4.))
                .top(px((r.y - sy) as f32 - 4.))
                .w(px(r.w as f32 + 8.))
                .h(px(r.h as f32 + 8.))
                .rounded(zpx(5.))
                .border_2()
                .border_color(if on { theme::accent() } else { gpui_kit::transparent_black() });
            let label = div()
                .absolute()
                .left_0()
                .right_0()
                .top(px((r.y + r.h - sy) as f32 + 7.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(zpx(6.))
                        .h(zpx(17.))
                        .flex()
                        .items_center()
                        .rounded(zpx(5.))
                        .text_size(zpx(11.))
                        .when(on, |d| d.bg(theme::accent_fill()).text_color(gpui_kit::white()).font_weight(FontWeight::MEDIUM))
                        .when(!on, |d| d.text_color(theme::ink_muted()))
                        .child(fmt_n(p + 1)),
                );
            col = col.child(ring).child(sheet).child(label).child(
                div()
                    .id(("thumb", p))
                    .absolute()
                    .left(px(r.x as f32 - 4.))
                    .top(px((r.y - sy) as f32 - 4.))
                    .w(px(r.w as f32 + 8.))
                    .h(px(r.h as f32 + 30.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_viewer(cx, |v| v.go_to_page_remembering(p));
                    })),
            );
        }
        div()
            .id("thumbs")
            .size_full()
            .relative()
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Lines(d) => -(d.y as f64) * 60.,
                    ScrollDelta::Pixels(d) => -f64::from(f32::from(d.y)),
                };
                this.doc.sidebar.scroll_thumbs(dy);
                this.schedule_hide(cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                canvas(
                    {
                        let entity = cx.entity().downgrade();
                        move |bounds, _, cx| {
                            let h = f64::from(f32::from(bounds.size.height));
                            let top = f32::from(bounds.origin.y);
                            entity
                                .update(cx, |this, cx| {
                                    this.doc.sidebar.list_top = top;
                                    if (this.doc.sidebar.height - h).abs() > 0.5 {
                                        this.doc.sidebar.height = h;
                                        cx.notify();
                                    }
                                })
                                .ok();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(col)
            .child(self.list_bar("thumbs-bar", sy as f32, content_h as f32, self.doc.sidebar.height as f32, cx))
            .into_any_element()
    }

    /// A slim scrollbar over a list (shown while it scrolls, on hover, while dragged); dragging
    /// it scrolls the list the panel shows
    fn list_bar(&self, id: &'static str, offset: f32, content: f32, view: f32, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.doc.sidebar.bar_shown();
        let Some(bar) = Bar::of(offset, content, view) else { return div().into_any_element() };
        let held = matches!(self.doc.sidebar.drag, Some(PanelDrag::Bar { .. }));
        div()
            .id(id)
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(12.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let y = f32::from(ev.position.y) - this.doc.sidebar.list_top;
                    let grab = if y >= bar.top && y <= bar.top + bar.len { y - bar.top } else { bar.len / 2. };
                    this.doc.sidebar.drag = Some(PanelDrag::Bar { grab });
                    this.drag_panel(ev.position, cx);
                    cx.stop_propagation();
                }),
            )
            .when(shown, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(3.))
                        .top(px(bar.top))
                        .h(px(bar.len))
                        .w(px(if held { 6. } else { 4. }))
                        .rounded_full()
                        .bg(alpha(theme::ink(), if held { 0.45 } else { 0.28 })),
                )
            })
            .into_any_element()
    }

    /// The pointer moved with the panel's edge or a list's scrollbar held
    pub fn drag_panel(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        match self.doc.sidebar.drag {
            Some(PanelDrag::Edge { .. }) => {
                if self.doc.sidebar.drag_edge(f32::from(at.x), f32::from(zpx(1.))) {
                    cx.notify();
                }
            }
            Some(PanelDrag::Bar { grab }) => {
                let y = f32::from(at.y) - self.doc.sidebar.list_top;
                match self.doc.sidebar.panel {
                    Panel::Thumbs => {
                        let Some(v) = self.doc.viewer.as_ref() else { return };
                        let content = v.thumb_layout.content_size(f64::from(self.doc.sidebar.fit_w)).1 as f32;
                        let view = self.doc.sidebar.height as f32;
                        self.doc.sidebar.thumb_sy = f64::from(Bar::offset_at(y, grab, content, view));
                    }
                    Panel::Outline => {
                        let h = self.doc.sidebar.outline_scroll.0.borrow().base_handle.clone();
                        let view = self.doc.sidebar.height as f32;
                        let content = self.doc.sidebar.outline.rows.len() as f32 * f32::from(zpx(ROW_H)) + f32::from(zpx(12.));
                        h.set_offset(point(px(0.), -px(Bar::offset_at(y, grab, content, view))));
                    }
                    Panel::Bookmarks => {}
                }
                self.doc.sidebar.scrolled();
                cx.notify();
            }
            None => {}
        }
    }

    /// The edge or a scrollbar let go: a new width is remembered
    pub fn end_panel_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(PanelDrag::Edge { w0, .. }) = self.doc.sidebar.drag.take() {
            if (w0 - self.doc.sidebar.panel_w).abs() >= 1. {
                self.remember_setting("sidebar_w", self.doc.sidebar.panel_w.to_string());
                // The pages changed width: like the end of a pinch, sharp pages come now
                if let Some(v) = self.doc.viewer.as_mut() {
                    v.zoom_ended();
                }
            }
        }
        self.schedule_hide(cx);
        cx.notify();
    }

    fn outline_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(v) = self.doc.viewer.as_ref() else { return div().into_any_element() };
        self.doc.sidebar.outline.sync(v.outline.as_ref());
        let Some(items) = v.outline.clone() else {
            return empty_note(if v.opened { "Reading…" } else { "" });
        };
        if items.is_empty() {
            return empty_note("No outline");
        }
        if !self.doc.sidebar.outline.shown {
            // Its first layout would cost a frame mid-fling: show it once the view is still
            if v.animating() || v.moved_at.elapsed() < OUTLINE_STILL {
                if !std::mem::replace(&mut self.doc.sidebar.outline.wake, true) {
                    cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor().timer(OUTLINE_STILL).await;
                            let still = this.update(cx, |this, cx| {
                                let still = this.doc.viewer.as_ref().is_none_or(|v| !v.animating() && v.moved_at.elapsed() >= OUTLINE_STILL);
                                if still {
                                    this.doc.sidebar.outline.wake = false;
                                    cx.notify();
                                }
                                still
                            });
                            if !matches!(still, Ok(false)) {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                return empty_note("Reading…");
            }
            self.doc.sidebar.outline.shown = true;
        }
        let current_row = self.doc.sidebar.follow_section(v);
        let rows = self.doc.sidebar.outline.rows.clone();
        let parents = self.doc.sidebar.outline.parents.clone();
        let collapsed = self.doc.sidebar.outline.collapsed.clone();
        let count = rows.len();
        let view = cx.entity().downgrade();
        let row_w = self.doc.sidebar.fit_w - 12.;
        let list = uniform_list("outline", count, move |range, _, _| {
            range
                .map(|r| {
                    let i = rows[r];
                    let it = &items[i];
                    let on = Some(r) == current_row;
                    let parent = parents.contains(&i);
                    let shut = collapsed.contains(&i);
                    let indent = 10. + f32::from(it.level.min(8)) * 14.;
                    let dest = it.dest;
                    let chevron = div()
                        .id(("chev", i))
                        .flex_none()
                        .w(zpx(16.))
                        .h(zpx(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(zpx(4.))
                        .when(parent, |d| {
                            let view = view.clone();
                            d.hover(|s| s.bg(theme::hover_bg()))
                                .child(
                                    svg()
                                        .path(if shut { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" })
                                        .size(zpx(12.))
                                        .text_color(theme::ink_subtle()),
                                )
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    view.update(cx, |this, cx| {
                                        this.doc.sidebar.outline.toggle(i);
                                        cx.notify();
                                    })
                                    .ok();
                                })
                        });
                    let view = view.clone();
                    div()
                        .id(("row", i))
                        .h(zpx(ROW_H))
                        .w(zpx(row_w))
                        .overflow_hidden()
                        .mx(zpx(6.))
                        .pl(zpx(indent - 6.))
                        .pr(zpx(8.))
                        .flex()
                        .items_center()
                        .gap(zpx(3.))
                        .rounded(zpx(6.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(theme::selected_bg()))
                        .when(!on, |d| d.hover(|s| s.bg(theme::hover_bg())))
                        .child(chevron)
                        .child(
                            div()
                                .id(("title", i))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .tooltip(kiln_ui::tooltip(it.title.clone()))
                                .text_size(zpx(12.5))
                                .when(it.level == 0, |d| d.font_weight(FontWeight::MEDIUM))
                                .text_color(if on { theme::accent() } else if dest.is_some() { theme::ink() } else { theme::ink_subtle() })
                                .child(it.title.clone()),
                        )
                        .when_some(dest, |d, dest| {
                            d.child(div().flex_none().text_size(zpx(11.)).text_color(theme::ink_subtle()).child(fmt_n(dest.page as usize + 1)))
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| this.with_viewer(cx, |v| v.go_to_dest(dest))).ok();
                                })
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.doc.sidebar.outline_scroll)
        .py(zpx(6.))
        .size_full();
        // Rows are all one height: the list's length is known without asking GPUI
        let offset = -f32::from(self.doc.sidebar.outline_scroll.0.borrow().base_handle.offset().y);
        let content = count as f32 * f32::from(zpx(ROW_H)) + f32::from(zpx(12.));
        let view_h = self.doc.sidebar.height as f32;
        let entity = cx.entity().downgrade();
        div()
            .size_full()
            .relative()
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                this.doc.sidebar.scrolled();
                this.schedule_hide(cx);
                cx.notify();
            }))
            .child(list)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let top = f32::from(bounds.origin.y);
                        let h = f64::from(f32::from(bounds.size.height));
                        entity
                            .update(cx, |this, cx| {
                                this.doc.sidebar.list_top = top;
                                if (this.doc.sidebar.height - h).abs() > 0.5 {
                                    this.doc.sidebar.height = h;
                                    cx.notify();
                                }
                            })
                            .ok();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(self.list_bar("outline-bar", offset, content, view_h, cx))
            .into_any_element()
    }

    fn bookmarks_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.doc.bookmarks.is_empty() {
            return empty_note("No bookmarks");
        }
        let current = self.doc.viewer.as_ref().map_or(usize::MAX, |v| v.current_page());
        let mut list = div().id("bookmarks").size_full().overflow_y_scroll().py(zpx(6.)).flex().flex_col();
        for b in self.doc.bookmarks.clone() {
            let page = b.page as usize;
            let on = page == current;
            // Named from the outline as it is now (a bookmark made before the outline came in
            // was "Page n"); with no outline entry, the page alone, said once (VERIFY-CLEAN4 L-5)
            let at = format!("Page {}", fmt_n(page + 1));
            let name = self.doc.viewer.as_ref().and_then(|v| crate::app::outline_title(v, b.page)).or(Some(b.label.clone())).filter(|l| *l != at && !l.trim().is_empty());
            let has_name = name.is_some();
            list = list.child(
                div()
                    .id(("bm", page))
                    .group("bm")
                    .h(zpx(42.))
                    .mx(zpx(6.))
                    .px(zpx(10.))
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .rounded(zpx(6.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::selected_bg()))
                    .when(!on, |d| d.hover(|s| s.bg(theme::hover_bg())))
                    .child(svg().path("icons/folio/bookmark.svg").size(zpx(13.)).flex_none().text_color(theme::accent()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when_some(name, |d, name| d.child(div().truncate().text_size(zpx(12.5)).text_color(theme::ink()).child(name)))
                            .child(div().text_size(if has_name { zpx(11.) } else { zpx(12.5) }).text_color(if has_name { theme::ink_subtle() } else { theme::ink() }).child(at)),
                    )
                    .child(
                        div()
                            .id(("bm-x", page))
                            .flex_none()
                            .invisible()
                            .group_hover("bm", |s| s.visible())
                            .w(zpx(20.))
                            .h(zpx(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(zpx(5.))
                            .hover(|s| s.bg(theme::hover_bg()))
                            .child(svg().path("icons/folio/x.svg").size(zpx(12.)).text_color(theme::ink_muted()))
                            .tooltip(kiln_ui::tooltip("Remove Bookmark"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_bookmark(Some(page), cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.with_viewer(cx, |v| v.go_to_page_remembering(page)))),
            );
        }
        list.into_any_element()
    }
}

fn empty_note(text: &'static str) -> AnyElement {
    div()
        .size_full()
        .flex()
        .justify_center()
        .pt(zpx(40.))
        .px(zpx(22.))
        .child(div().text_center().text_size(zpx(12.5)).text_color(theme::ink_subtle()).child(text))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's prelude has a `test` macro of its own
    use super::{Bar, OutlineRows, Panel, PanelDrag, Sidebar, PANEL_MAX, PANEL_MIN, PANEL_W};
    use folio_engine::{Dest, OutlineItem};
    use std::collections::HashSet;
    use std::sync::Arc;

    fn item(level: u16, title: &str) -> OutlineItem {
        OutlineItem { level, title: title.into(), dest: Some(Dest { page: 0, y: None }) }
    }

    fn outline() -> Arc<Vec<OutlineItem>> {
        Arc::new(vec![item(0, "A"), item(1, "A.1"), item(2, "A.1.a"), item(1, "A.2"), item(0, "B"), item(1, "B.1")])
    }

    #[test]
    fn collapsing_an_outline_entry_hides_everything_inside_it_and_nothing_else() {
        let mut o = OutlineRows::default();
        o.sync(Some(&outline()));
        assert_eq!(o.rows, vec![0, 1, 2, 3, 4, 5], "a short outline starts open");
        assert_eq!(o.parents, HashSet::from([0, 1, 4]));
        o.toggle(1);
        assert_eq!(o.rows, vec![0, 1, 3, 4, 5]);
        o.toggle(0);
        assert_eq!(o.rows, vec![0, 4, 5]);
        // A.1.a is inside A: its row is A's
        assert_eq!(o.row_of(2), Some(0));
        assert_eq!(o.row_of(5), Some(2));
        o.toggle(0);
        assert_eq!(o.rows, vec![0, 1, 3, 4, 5], "A.1 stays collapsed");
    }

    #[test]
    fn a_long_outline_starts_with_its_top_level() {
        let mut items = Vec::new();
        for i in 0..50 {
            items.push(item(0, &format!("{i}")));
            items.push(item(1, &format!("{i}.1")));
        }
        let mut o = OutlineRows::default();
        o.sync(Some(&Arc::new(items)));
        assert_eq!(o.rows.len(), 50);
    }

    #[test]
    fn the_lists_scrollbar_follows_the_list_and_drags_it() {
        assert_eq!(Bar::of(0., 500., 600.), None, "all of it fits");
        let top = Bar::of(0., 6000., 600.).unwrap();
        let end = Bar::of(5400., 6000., 600.).unwrap();
        assert_eq!(top.top, 4.);
        assert!((end.top + end.len - 596.).abs() < 0.01, "{end:?}");
        assert!(top.len >= 28. && top.len < 600.);
        // Dragging the thumb's middle to the track's middle shows the middle of the list
        let mid = Bar::offset_at(300., top.len / 2., 6000., 600.);
        assert!((mid - 2700.).abs() < 1., "{mid}");
        assert_eq!(Bar::offset_at(-50., 0., 6000., 600.), 0.);
        assert_eq!(Bar::offset_at(5000., 0., 6000., 600.), 5400.);
    }

    #[test]
    fn the_panels_edge_drags_its_width_within_limits() {
        let mut s = Sidebar::default();
        assert!(!s.drag_edge(500., 1.), "not dragging");
        s.drag = Some(PanelDrag::Edge { x0: 232., w0: PANEL_W });
        assert!(s.drag_edge(352., 1.));
        assert_eq!(s.panel_w, 352.);
        // At a UI zoom of 2, a pointer move of 2 px is a point
        assert!(s.drag_edge(432., 2.));
        assert_eq!(s.panel_w, 332.);
        s.drag_edge(5000., 1.);
        assert_eq!(s.panel_w, PANEL_MAX);
        s.drag_edge(-5000., 1.);
        assert_eq!(s.panel_w, PANEL_MIN);
        // A narrow window allows less (VERIFY-CLEAN B-2)
        s.max_w = 300.;
        s.drag_edge(5000., 1.);
        assert_eq!(s.panel_w, 300.);
    }

    #[test]
    fn a_panel_toggles_and_switches() {
        let mut s = Sidebar::default();
        s.show(Some(Panel::Outline), false);
        assert!(s.open && s.panel == Panel::Outline);
        s.show(Some(Panel::Thumbs), false);
        assert!(s.open && s.panel == Panel::Thumbs);
        s.show(Some(Panel::Thumbs), false);
        assert!(!s.open);
        s.show(None, false);
        assert!(s.open && s.panel == Panel::Thumbs);
        assert_eq!(s.remembered().as_deref(), Some("thumbs"));
        assert_eq!(Panel::parse("bookmarks"), Some(Panel::Bookmarks));
    }
}
