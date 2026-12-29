//! A message's text/html part, rendered by flint-html (Blitz) on its worker
//! thread and shown as a picture (`views/picture.rs`). Unstyled mail gets the app's reading look
//! from a user-agent stylesheet; mail that styles itself keeps its own design.
//!
//! Each body renders at its column width × (screen scale × zoom), and again
//! when that changes. Remote images never hold up a render: the first one
//! shows the message without the images it doesn't have yet, they are
//! fetched in the background (`crate::images`), and the body renders again as
//! they land. Images sent inside the message (`cid:` parts) work the same
//! way through the attachment cache (`crate::attachments`), whether or not
//! remote images are allowed. Clicks
//! are hit-tested against the live document; only web links and mailto
//! reach the OS.
//!
//! Text selects like any other text in the window: each body takes part in
//! the window's selection (drag, shift-click, copy, a drag that runs on
//! into the next message), and the worker turns the selection's points into
//! highlight rectangles and copy text from the document's own layout.
//! Double and triple clicks select a word or a paragraph the same way.

use crate::app::*;
use crate::attachments::MessageParts;
use crate::theme::*;
use crate::views::find::{self, Marks, Spots};
use crate::views::picture::{ReadyPicture, ShownPicture};
use crate::zoom::px;
use flint_core::{MessageId, MessageMap, ThreadRef, WireMessage};
use flint_html::select::{Edge, Hover, Rect, Selected, Unit};
use flint_html::{Appearance, HtmlWorker, RenderOptions, PAPER_GROUND};
use gpui_kit::base::{TextSelectionCoverage, TextSelectionHandle, TextSelectionRegistration};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_DOC: AtomicU64 = AtomicU64::new(1);

/// How long the pointer rests on a list row before its conversation is laid
/// out ahead (instant.page's figure: by then about half of hovers click)
const WARM_AFTER: std::time::Duration = std::time::Duration::from_millis(65);
/// Conversations kept laid out ahead
const WARM_THREADS: usize = 4;

/// A conversation laid out ahead of being opened
pub struct WarmThread {
    pub thread_ref: ThreadRef,
    pub messages: Vec<WireMessage>,
    pub html: MessageMap<HtmlBody>,
}

/// What a body was (or is being) rendered at
#[derive(Clone, Copy, PartialEq)]
pub struct Target {
    width: f32,
    scale: f32,
    allow_images: bool,
}

impl Target {
    fn close_to(&self, other: &Target) -> bool {
        (self.width - other.width).abs() < 1.0 && (self.scale - other.scale).abs() < 0.01 && self.allow_images == other.allow_images
    }
}

pub struct HtmlBody {
    doc_id: u64,
    html: Arc<str>,
    /// The message's parts, for its `cid:` images
    parts: Option<Arc<MessageParts>>,
    picture: Option<Rc<ShownPicture>>,
    /// Rendered content height, CSS px
    height: f32,
    /// Painted width, CSS px (past the column when the mail is fixed-width)
    content_width: f32,
    /// Shown as its sender designed it, on a light page
    paper: bool,
    shown: Option<Target>,
    in_flight: Option<Target>,
    /// Images it was missing have landed since: render again
    stale: bool,
    failed: bool,
    /// Counts the documents laid out for it
    renderings: u64,
    pointer: Rc<Pointer>,
    /// This body's part in the window's text selection (made on first show)
    selection: Option<TextSelectionHandle>,
    _subscriptions: Vec<Subscription>,
}

/// Pointer and selection state, shared by the body, its paint callback and
/// the worker's replies
#[derive(Default)]
struct Pointer {
    /// Where the body was last painted
    bounds: Cell<Bounds<Pixels>>,
    /// Lines of visible text (CSS px), for telling text from blank space
    lines: RefCell<Arc<Vec<Rect>>>,
    /// The selection as shown and copied
    selected: RefCell<Selected>,
    /// What the window's selection last asked of this body, so each change is asked once
    asked: Cell<Option<(Edge, Edge)>>,
    /// Latest selection request; older replies are dropped
    seq: Cell<u64>,
    /// A word or paragraph picked by a double or triple click, which the
    /// window's selection doesn't track
    picked: Cell<bool>,
    hover: RefCell<Hover>,
    /// What the find bar lights up in it (see find.rs)
    marks: RefCell<Option<Marks>>,
    /// Where the left button went down, to tell a click from a drag
    press: Cell<Option<Point<Pixels>>>,
}

impl Pointer {
    fn clear(&self) {
        self.selected.replace(Selected::default());
        self.picked.set(false);
        self.seq.set(self.seq.get() + 1);
    }
}

impl HtmlBody {
    pub fn new(html: Arc<str>) -> Self {
        HtmlBody {
            doc_id: NEXT_DOC.fetch_add(1, Ordering::Relaxed),
            html,
            parts: None,
            picture: None,
            height: 0.0,
            content_width: 0.0,
            paper: false,
            shown: None,
            in_flight: None,
            stale: false,
            failed: false,
            renderings: 0,
            pointer: Rc::new(Pointer::default()),
            selection: None,
            _subscriptions: Vec::new(),
        }
    }

    pub fn doc_id(&self) -> u64 {
        self.doc_id
    }

    /// Which document is on screen: changes when it is laid out anew, None
    /// before there is one
    pub fn rendering(&self) -> Option<u64> {
        self.shown.map(|_| self.renderings)
    }

    pub fn set_marks(&self, marks: Option<Marks>) {
        self.pointer.marks.replace(marks);
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The parts its `cid:` images come from. They can arrive after the body
    /// first rendered (attachments of older mail are filled on open): then it
    /// renders again with them.
    pub fn set_parts(&mut self, parts: Option<Arc<MessageParts>>) {
        if self.parts == parts {
            return;
        }
        let had = self.parts.is_some();
        self.parts = parts;
        if self.parts.is_some() && (had || self.shown.is_some() || self.in_flight.is_some()) {
            self.stale = true;
        }
    }
}

impl FlintApp {
    /// Width of a message body column in logical pixels: the page minus its
    /// margins, minus the avatar and its gap
    pub fn body_width(&self, window: &Window) -> Pixels {
        let page = window.viewport_size().width;
        (page - self.page_left_gutter() - page * 0.09 - px(40.)).max(gpui_kit::px(200.))
    }

    /// Kick a render when the body is missing or stale for `target`
    fn ensure_html(&mut self, key: MessageId, target: Target, cx: &mut Context<Self>) {
        let worker = self.html.clone();
        let engine = self.engine.clone();
        let Some(body) = self.html_body_mut(key) else { return };
        if body.failed || body.in_flight.is_some() || (!body.stale && body.shown.is_some_and(|s| s.close_to(&target))) {
            return;
        }
        body.in_flight = Some(target);
        body.stale = false;
        let (doc_id, html) = (body.doc_id, body.html.clone());
        let misses = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let fetch = target.allow_images.then(|| crate::images::fetcher(misses.clone()));
        let message_parts = body.parts.clone();
        let part_misses = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let parts = message_parts.clone().map(|p| crate::attachments::parts_fetcher(engine.clone(), p, part_misses.clone()));
        let task = cx.background_spawn(async move {
            let opts = RenderOptions { width: target.width, scale: target.scale, fetch, parts, appearance: Appearance::Adaptive };
            let p = worker.render(doc_id, html, opts)?;
            anyhow::Ok((ReadyPicture::new(p.picture)?, p.height, p.content_width, p.paper, p.lines))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let unused_images = this.unused_images.clone();
                let Some(body) = this.html_body_mut(key) else { return };
                body.in_flight = None;
                match result {
                    Ok((picture, height, content_width, paper, lines)) => {
                        // A new document: what was selected in the old one is gone,
                        // and the window's selection is asked of this one afresh
                        body.pointer.lines.replace(Arc::new(lines));
                        body.pointer.clear();
                        body.pointer.asked.set(None);
                        body.picture = Some(Rc::new(ShownPicture::new(picture, &unused_images)));
                        body.paper = paper;
                        body.height = height;
                        body.content_width = content_width;
                        body.shown = Some(target);
                        body.renderings += 1;
                    }
                    Err(err) => {
                        log::error!("mail html render failed: {err:#}");
                        body.failed = true;
                    }
                }
                // A resize or zoom during the render is picked up on this re-render
                cx.notify();
            })
            .ok();
            let missed_parts: Vec<String> = part_misses.lock().unwrap().drain().collect();
            if let (Some(p), false) = (message_parts, missed_parts.is_empty()) {
                let fetched = cx.background_spawn(async move { crate::attachments::download_inline(&engine, &p, &missed_parts) });
                let this = this.clone();
                cx.spawn(async move |cx| {
                    if fetched.await {
                        this.update(cx, |this, cx| this.images_landed(key, cx)).ok();
                    }
                })
                .detach();
            }
            let missed: Vec<String> = misses.lock().unwrap().drain().collect();
            if !missed.is_empty() {
                Self::await_images(this, key, missed, cx).await;
            }
        })
        .detach();
    }

    /// A body's picture can't be drawn: show the message the plainer way
    fn give_up_on_picture(&mut self, key: MessageId, cx: &mut Context<Self>) {
        if let Some(body) = self.html_body_mut(key) {
            body.picture = None;
            body.failed = true;
            cx.notify();
        }
    }

    /// Images a body went without have landed: render it again (now, if it
    /// is laid out ahead off screen; otherwise when it is next drawn)
    fn images_landed(&mut self, key: MessageId, cx: &mut Context<Self>) -> bool {
        let Some(body) = self.html_body_mut(key) else { return false };
        body.stale = true;
        let target = body.shown.or(body.in_flight);
        if self.is_warm(key) {
            if let Some(target) = target {
                self.ensure_html(key, target, cx);
            }
        }
        cx.notify();
        true
    }

    /// Fetch the images a render went without and mark the body stale as
    /// they land: the first of a burst plus whatever follows within a short
    /// wait, so a message fills in over a few renders rather than one per
    /// image or one after the slowest
    async fn await_images(this: WeakEntity<Self>, key: MessageId, urls: Vec<String>, cx: &mut AsyncApp) {
        use futures::{FutureExt, StreamExt};
        const BATCH: std::time::Duration = std::time::Duration::from_millis(120);
        let mut landed = crate::images::fetch(urls);
        while landed.next().await.is_some() {
            let mut closed = false;
            let mut timer = std::pin::pin!(cx.background_executor().timer(BATCH).fuse());
            loop {
                futures::select_biased! {
                    next = landed.next() => if next.is_none() { closed = true; break },
                    _ = timer => break,
                }
            }
            // Off screen (warmed from the list): nothing will draw it, so it
            // renders again now, ready for when it opens
            let alive = this.update(cx, |this, cx| this.images_landed(key, cx)).unwrap_or(false);
            if closed || !alive {
                return;
            }
        }
    }

    /// The target a body in the thread view would render at now
    fn target_now(&self, allow_images: bool, window: &Window) -> Target {
        let width = self.body_width(window);
        let zoom = crate::zoom::zoom();
        Target { width: f32::from(width) / zoom, scale: window.scale_factor() * zoom, allow_images }
    }

    /// The pointer rests on a conversation in a list (or left it). After
    /// [`WARM_AFTER`] still there, it is laid out ahead: messages loaded, the
    /// bodies the thread view will show expanded rendered at its width, their
    /// images fetched. Opening it then shows a finished picture.
    pub fn hover_thread(&mut self, r: &ThreadRef, hovered: bool, window: &Window, cx: &mut Context<Self>) {
        if !hovered {
            if self.warm_hover.as_ref().is_some_and(|(h, _)| h == r) {
                self.warm_hover = None;
            }
            return;
        }
        self.warm_seq += 1;
        let seq = self.warm_seq;
        self.warm_hover = Some((r.clone(), seq));
        let target = self.target_now(true, window);
        let r = r.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WARM_AFTER).await;
            this.update(cx, |this, cx| {
                if this.warm_hover.as_ref().is_some_and(|(_, s)| *s == seq) {
                    this.warm_thread(r, target, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn warm_thread(&mut self, r: ThreadRef, target: Target, cx: &mut Context<Self>) {
        log::debug!("[warm] {}", r.thread_key);
        if matches!(&self.page, PageState::Thread(t) if t.thread_ref == r) {
            return;
        }
        if let Some(i) = self.warm.iter().position(|w| w.thread_ref == r) {
            let w = self.warm.remove(i);
            self.warm.push(w);
            return;
        }
        self.warm.push(WarmThread { thread_ref: r.clone(), messages: Vec::new(), html: MessageMap::default() });
        while self.warm.len() > WARM_THREADS {
            let old = self.warm.remove(0);
            release(&self.html, old.html.values().map(|b| b.doc_id));
        }
        self.bg(
            cx,
            move |engine| engine.store().thread_messages(&r).map(|m| (r, m)),
            move |this, result, cx| {
                let Ok((r, mut messages)) = result else { return };
                messages.sort_by_key(|m| m.date_ms);
                let Some(w) = this.warm.iter_mut().find(|w| w.thread_ref == r) else { return };
                // What the thread view shows expanded: the last two
                let n = messages.len();
                let mut keys = Vec::new();
                for m in messages.iter().skip(n.saturating_sub(2)) {
                    if let Some(html) = &m.body_html {
                        let key = m.id;
                        w.html.entry(key).or_insert_with(|| HtmlBody::new(html.clone())).set_parts(MessageParts::of(m));
                        keys.push(key);
                    }
                }
                w.messages = messages;
                for key in keys {
                    this.ensure_html(key, target, cx);
                }
            },
        );
    }

    /// A conversation laid out ahead, if there is one (the thread view adopts it)
    pub fn take_warm(&mut self, r: &ThreadRef) -> Option<WarmThread> {
        let i = self.warm.iter().position(|w| &w.thread_ref == r)?;
        Some(self.warm.remove(i))
    }

    fn is_warm(&self, key: MessageId) -> bool {
        let on_screen = matches!(&self.page, PageState::Thread(t) if t.html.contains_key(&key));
        !on_screen && self.warm.iter().any(|w| w.html.contains_key(&key))
    }

    /// The rendered body, or None while its first render is in flight (the
    /// caller shows the plain text meanwhile). `order` places it among the
    /// thread's messages for a selection that runs across them.
    pub fn html_body(&mut self, key: MessageId, order: u64, allow_images: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let width = self.body_width(window);
        let zoom = crate::zoom::zoom();
        let target = self.target_now(allow_images, window);
        self.ensure_html(key, target, cx);

        let worker = self.html.clone();
        let app = cx.weak_entity();
        let body = self.html_body_mut(key)?;
        let picture = body.picture.clone()?;
        let shown = body.shown?;
        let pointer = body.pointer.clone();
        let selection = match &body.selection {
            Some(handle) => handle.clone(),
            None => {
                let handle = TextSelectionHandle::new("", cx);
                let p = pointer.clone();
                handle.copy_with(move |_| p.selected.borrow().text.clone(), cx);
                let (p, app) = (pointer.clone(), app.clone());
                handle.clear_with(
                    move |cx| {
                        p.clear();
                        app.update(cx, |_, cx| cx.notify()).ok();
                    },
                    cx,
                );
                body._subscriptions.push(handle.refresh_window_on_change(window, cx));
                body.selection = Some(handle.clone());
                handle
            }
        };
        // Keep the last frame up (stretched to the new width) until its re-render lands
        let stretch = if shown.close_to(&target) { 1.0 } else { (f32::from(width) / (shown.width * zoom)).max(0.01) };
        let pixel_size = zoom * stretch / shown.scale;
        let logical_h = gpui_kit::px(body.height * zoom * stretch);
        let logical_w = gpui_kit::px(body.content_width * zoom * stretch);
        let doc_id = body.doc_id;
        let rendered_width = body.content_width;
        let overflows = body.content_width > shown.width;
        let paper = body.paper;
        let hovered_link = pointer.hover.borrow().link.clone();

        // CSS px of the document under a window point
        let to_css = {
            let pointer = pointer.clone();
            move |pos: Point<Pixels>| {
                let b = pointer.bounds.get();
                let factor = rendered_width / f32::from(b.size.width).max(1.0);
                (f32::from(pos.x - b.origin.x) * factor, f32::from(pos.y - b.origin.y) * factor)
            }
        };

        let page = div()
            .id(("mail-html", doc_id as usize))
            .relative()
            .w(logical_w)
            .h(logical_h)
            // Mail designed for a light page gets one, as its sender saw it
            .when(paper, |d| {
                let [r, g, b] = PAPER_GROUND;
                d.bg(rgb((r as u32) << 16 | (g as u32) << 8 | b as u32)).rounded(px(6.))
            })
            .child(
                canvas(
                    {
                        let (pointer, selection) = (pointer.clone(), selection.clone());
                        move |bounds, window, cx| {
                            pointer.bounds.set(bounds);
                            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                            let text_bounds = pointer.lines.borrow().iter().map(|r| to_window(r, bounds, rendered_width)).collect();
                            let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
                                .with_document_order(order)
                                .with_text_bounds(text_bounds)
                                .with_rendered_element(&selection, window, cx);
                            selection.register(registration, window, cx);
                            hitbox
                        }
                    },
                    {
                        let (pointer, worker, app) = (pointer.clone(), worker.clone(), app.clone());
                        move |bounds, hitbox, window, cx| {
                            if let Err(err) = picture.paint(bounds.origin, pixel_size, window) {
                                log::error!("mail picture not drawn: {err:#}");
                                let app = app.clone();
                                cx.defer(move |cx| drop(app.update(cx, |this, cx| this.give_up_on_picture(key, cx))));
                            }
                            ask_for_selection(&selection, &pointer, &worker, doc_id, &app, rendered_width / f32::from(bounds.size.width).max(1.0), cx);
                            let highlight = ca(ACCENT, 0.3);
                            for rect in &pointer.selected.borrow().rects {
                                window.paint_quad(fill(to_window(rect, bounds, rendered_width), highlight));
                            }
                            if let Some(marks) = &*pointer.marks.borrow() {
                                if let Spots::Html(found) = &marks.spots {
                                    let spots: Vec<Vec<_>> =
                                        found.iter().map(|m| m.iter().map(|r| to_window(r, bounds, rendered_width)).collect()).collect();
                                    find::paint(marks, &spots, &app, window, cx);
                                }
                            }
                            let hover = pointer.hover.borrow();
                            if hover.link.is_some() {
                                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                            } else if hover.text {
                                window.set_cursor_style(CursorStyle::IBeam, &hitbox);
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(MouseButton::Left, {
                let (pointer, worker, app, to_css) = (pointer.clone(), worker.clone(), app.clone(), to_css.clone());
                move |ev: &MouseDownEvent, _, cx| {
                    pointer.press.set(Some(ev.position));
                    // Double click: the word; triple: the paragraph
                    if ev.click_count < 2 {
                        return;
                    }
                    let unit = if ev.click_count == 2 { Unit::Word } else { Unit::Paragraph };
                    let (x, y) = to_css(ev.position);
                    let seq = pointer.seq.get() + 1;
                    pointer.seq.set(seq);
                    let worker = worker.clone();
                    let picked = cx.background_spawn(async move { worker.select_unit(doc_id, x, y, unit) });
                    let (pointer, app) = (pointer.clone(), app.clone());
                    cx.spawn(async move |cx| {
                        let Some(selected) = picked.await else { return };
                        if pointer.seq.get() != seq {
                            return;
                        }
                        app.update(cx, |this, cx| {
                            pointer.selected.replace(selected);
                            pointer.picked.set(true);
                            if let Some(handle) = this.html_selection(doc_id) {
                                handle.set_local_selection(true, cx);
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                }
            })
            .on_mouse_move({
                let (pointer, worker, app, to_css) = (pointer.clone(), worker.clone(), app.clone(), to_css.clone());
                move |ev: &MouseMoveEvent, _, cx| {
                    // Mid-drag the selection owns the pointer
                    if ev.pressed_button.is_some() {
                        return;
                    }
                    let (x, y) = to_css(ev.position);
                    let worker = worker.clone();
                    let hover = cx.background_spawn(async move { worker.hover(doc_id, x, y) });
                    let (pointer, app) = (pointer.clone(), app.clone());
                    cx.spawn(async move |cx| {
                        let Some(hover) = hover.await else { return };
                        if *pointer.hover.borrow() != hover {
                            pointer.hover.replace(hover);
                            app.update(cx, |_, cx| cx.notify()).ok();
                        }
                    })
                    .detach();
                }
            })
            .on_hover({
                let (pointer, app) = (pointer.clone(), app.clone());
                move |hovered, _, cx| {
                    if !*hovered && *pointer.hover.borrow() != Hover::default() {
                        pointer.hover.replace(Hover::default());
                        app.update(cx, |_, cx| cx.notify()).ok();
                    }
                }
            })
            .on_click(cx.listener({
                let pointer = pointer.clone();
                move |_, ev: &ClickEvent, _, cx| {
                    // A drag that selected text, or the second click of a double click, follows no link
                    let pressed = pointer.press.take();
                    let dragged = pressed.is_some_and(|p| {
                        let d = ev.position() - p;
                        f32::from(d.x).abs() > 3.0 || f32::from(d.y).abs() > 3.0
                    });
                    if dragged || ev.click_count() > 1 {
                        return;
                    }
                    let (x, y) = to_css(ev.position());
                    let worker = worker.clone();
                    let hit = cx.background_spawn(async move { worker.link_at(doc_id, x, y) });
                    cx.spawn(async move |_, cx| {
                        let Some(url) = hit.await else { return };
                        // Mail HTML is attacker-controlled: only web links and mailto reach the OS
                        let lower = url.to_ascii_lowercase();
                        if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:") {
                            cx.update(|cx| cx.open_url(&url));
                        } else {
                            log::warn!("dropped link: {url}");
                        }
                    })
                    .detach();
                }
            }));

        // Where a hovered link goes, in the window's bottom-left corner as a
        // browser shows it: mail text can say one address and link another
        let link_preview = hovered_link.map(|url| {
            let corner = point(gpui_kit::px(12.), window.viewport_size().height - gpui_kit::px(36.));
            deferred(
                anchored().position(corner).child(
                    div()
                        .max_w(gpui_kit::px(640.))
                        .truncate()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .bg(c(BG))
                        .border_1()
                        .border_color(c(LINE_STRONG))
                        .text_size(px(11.5))
                        .text_color(c(LABEL))
                        .child(url),
                ),
            )
            .with_priority(1)
        });

        // Restricted to its axis, or GPUI would turn vertical wheel movement
        // over wide mail into sideways scrolling and strand the page
        Some(
            div()
                .id(("mail-html-scroll", doc_id as usize))
                .w(width)
                .when(overflows, |d| d.overflow_x_scroll().restrict_scroll_to_axis())
                .child(page)
                .children(link_preview)
                .into_any_element(),
        )
    }

    /// The selection handle of the body showing a document
    fn html_selection(&self, doc_id: u64) -> Option<TextSelectionHandle> {
        self.html_bodies().find(|b| b.doc_id == doc_id)?.selection.clone()
    }

    /// A dim stand-in while the first render is in flight
    pub fn html_placeholder(&self) -> Div {
        div().h(px(24.)).text_size(px(12.)).text_color(c(HINT)).child("…")
    }
}

/// A rectangle of the document (CSS px) in window coordinates
fn to_window(r: &Rect, bounds: Bounds<Pixels>, rendered_width: f32) -> Bounds<Pixels> {
    let k = f32::from(bounds.size.width) / rendered_width.max(1.0);
    Bounds::new(
        point(bounds.origin.x + gpui_kit::px(r.x * k), bounds.origin.y + gpui_kit::px(r.y * k)),
        size(gpui_kit::px(r.width * k), gpui_kit::px(r.height * k)),
    )
}

/// Ask the worker for what the window's selection now covers of this body,
/// when that changed since it was last asked
fn ask_for_selection(
    handle: &TextSelectionHandle,
    pointer: &Rc<Pointer>,
    worker: &HtmlWorker,
    doc_id: u64,
    app: &WeakEntity<FlintApp>,
    css_per_px: f32,
    cx: &mut App,
) {
    let me = handle.entity_id();
    let at = |e: gpui_kit::base::TextSelectionEndpoint| {
        let p = e.content_point();
        Edge::At(f32::from(p.x) * css_per_px, f32::from(p.y) * css_per_px)
    };
    let ask = handle.snapshot(cx).and_then(|s| {
        let (anchor, cursor) = (s.anchor(), s.cursor());
        let mine = if anchor.entity_id() == Some(me) { anchor } else { cursor };
        match s.coverage() {
            TextSelectionCoverage::Bounded => {
                (anchor.entity_id() == Some(me) && cursor.entity_id() == Some(me)).then(|| (at(anchor), at(cursor)))
            }
            TextSelectionCoverage::FromStart => Some((Edge::Start, at(mine))),
            TextSelectionCoverage::ToEnd => Some((at(mine), Edge::End)),
            TextSelectionCoverage::Full => Some((Edge::Start, Edge::End)),
        }
    });
    if ask == pointer.asked.get() || (ask.is_none() && pointer.picked.get()) {
        return;
    }
    pointer.asked.set(ask);
    let Some((from, to)) = ask else {
        // Nothing selected here any more: no need to ask
        pointer.clear();
        return;
    };
    pointer.picked.set(false);
    let seq = pointer.seq.get() + 1;
    pointer.seq.set(seq);
    let worker = worker.clone();
    let selected = cx.background_spawn(async move { worker.select(doc_id, from, to) });
    let (pointer, app) = (pointer.clone(), app.clone());
    cx.spawn(async move |cx| {
        let Some(selected) = selected.await else { return };
        if pointer.seq.get() != seq {
            return;
        }
        pointer.selected.replace(selected);
        app.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

/// Free a thread's documents on the worker when the thread view goes away
pub fn release(worker: &HtmlWorker, bodies: impl Iterator<Item = u64>) {
    for id in bodies {
        worker.drop_document(id);
    }
}

