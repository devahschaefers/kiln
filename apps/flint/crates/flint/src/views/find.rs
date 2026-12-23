//! Find in the open conversation (⌘F, Ctrl+F on Linux): a small bar at the
//! top right, every match lit up in the text, the current one more so.
//!
//! Both kinds of body are searched as they are shown. A plain one is
//! searched here ([`flint_html::find::matches`] over the text on screen); an
//! HTML one by the worker that laid it out, which answers with rectangles,
//! and again whenever the body is laid out anew. A folded message that
//! holds the words unfolds, since its matches couldn't be seen otherwise.

use crate::app::*;
use crate::theme::*;
use crate::util::plaintext;
use crate::views::thread::ReplyMode;
use crate::zoom::px;
use flint_core::storage::html_to_text::best_plain_text;
use flint_core::*;
use flint_html::select::Rect;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

const DEBOUNCE: Duration = Duration::from_millis(90);
/// Folded messages only open for this much: "e" is in all of them
const UNFOLD_MIN: usize = 2;
/// How long after a step the page still follows its match, while messages
/// around it unfold and lay out
const FOLLOW: Duration = Duration::from_millis(1500);
/// Room kept between a match and the window's edges when it is scrolled to
const MARGIN: f32 = 90.;

/// What is lit up in one body
#[derive(Clone)]
pub struct Marks {
    pub spots: Spots,
    /// Which is the current one, if it is in this body
    current: Option<usize>,
    /// Set when the page should scroll to the current match once it is drawn
    reveal: Rc<Cell<bool>>,
}

/// A body's matches, in reading order
#[derive(Clone)]
pub enum Spots {
    /// Byte ranges of the plain text shown
    Plain(Rc<[Range<usize>]>),
    /// Rectangles over the HTML document, one or more per match (CSS px)
    Html(Rc<[Vec<Rect>]>),
}

impl Spots {
    fn len(&self) -> usize {
        match self {
            Spots::Plain(s) => s.len(),
            Spots::Html(s) => s.len(),
        }
    }
}

pub struct FindState {
    input: Entity<InputState>,
    /// What had the keyboard before, such as the reply under way
    back: Option<FocusHandle>,
    /// The typed value once typing pauses
    query: String,
    spots: MessageMap<Spots>,
    /// HTML bodies asked about: the rendering and the words
    asked: MessageMap<(u64, String)>,
    /// What the plain bodies were last searched for, and in
    searched: Option<(String, Rc<[WireMessage]>)>,
    current: Option<(MessageId, usize)>,
    /// The reader stepped somewhere: matches found later don't take over
    stepped: bool,
    moved_at: Instant,
    reveal: Rc<Cell<bool>>,
    _debounce: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// The text a message without HTML shows
pub fn plain_text(m: &WireMessage) -> &str {
    if m.body_text.trim().is_empty() {
        &m.snippet
    } else {
        &m.body_text
    }
}

/// Could a folded message hold it? Its HTML isn't laid out yet, so both its
/// text part and the words of its HTML are looked through.
fn folded_holds(m: &WireMessage, needle: &str) -> bool {
    let has = |text: &str| !flint_html::find::matches(text, needle).is_empty();
    match &m.body_html {
        Some(html) => has(&m.body_text) || has(&best_plain_text("", Some(html))),
        None => has(&plaintext::body(plain_text(m))),
    }
}

/// The match `by` steps from `at` among bodies holding `counts` matches,
/// round the ends
fn step(counts: &[usize], at: Option<(usize, usize)>, by: isize) -> Option<(usize, usize)> {
    let total: usize = counts.iter().sum();
    if total == 0 {
        return None;
    }
    let flat = match at {
        Some((body, n)) => (counts[..body].iter().sum::<usize>() + n) as isize + by,
        None if by < 0 => -1,
        None => 0,
    };
    let mut left = flat.rem_euclid(total as isize) as usize;
    counts.iter().enumerate().find_map(|(body, n)| {
        if left < *n {
            return Some((body, left));
        }
        left -= n;
        None
    })
}

impl FlintApp {
    fn find(&self) -> Option<&FindState> {
        match &self.page {
            PageState::Thread(t) => t.find.as_ref(),
            _ => None,
        }
    }

    fn find_mut(&mut self) -> Option<&mut FindState> {
        match &mut self.page {
            PageState::Thread(t) => t.find.as_mut(),
            _ => None,
        }
    }

    /// The composer or a fullscreen reply is over the conversation
    fn covered(&self) -> bool {
        self.composer.is_some() || matches!(&self.page, PageState::Thread(t) if t.reply_mode == ReplyMode::Full)
    }

    pub fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() || self.covered() || !matches!(self.page, PageState::Thread(_)) {
            cx.propagate();
            return;
        }
        if let Some(f) = self.find() {
            let input = f.input.clone();
            input.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in conversation"));
        let sub = cx.subscribe_in(&input, window, |this: &mut FlintApp, _, ev: &InputEvent, _, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            let Some(f) = this.find_mut() else { return };
            f._debounce = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                this.update(cx, |this, cx| this.find_settle(cx)).ok();
            }));
        });
        let back = window.focused(cx);
        input.update(cx, |s, cx| s.focus(window, cx));
        let PageState::Thread(t) = &mut self.page else { return };
        t.find = Some(FindState {
            input,
            back,
            query: String::new(),
            spots: MessageMap::default(),
            asked: MessageMap::default(),
            searched: None,
            current: None,
            stepped: false,
            moved_at: Instant::now(),
            reveal: Rc::default(),
            _debounce: None,
            _subs: vec![sub],
        });
        cx.notify();
    }

    /// Take up what is typed now
    fn find_settle(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.find_mut() else { return };
        let query = f.input.read(cx).value().trim().to_string();
        f._debounce = None;
        if query == f.query {
            return;
        }
        f.query = query;
        f.current = None;
        f.stepped = false;
        f.moved_at = Instant::now();
        f.spots.clear();
        cx.notify();
    }

    /// True when there was a bar to close
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Esc takes away what is on top first
        if self.covered() {
            return false;
        }
        let PageState::Thread(t) = &mut self.page else { return false };
        let Some(find) = t.find.take() else { return false };
        // (A reply put away meanwhile can't have it back)
        let back = find.back.filter(|_| t.reply_mode != ReplyMode::Collapsed).unwrap_or(self.focus.clone());
        for body in t.html.values() {
            body.set_marks(None);
        }
        window.focus(&back, cx);
        self.keep_writing(window, cx);
        cx.notify();
        true
    }

    pub fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.find_step(1, cx);
    }

    pub fn on_find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.find_step(-1, cx);
    }

    fn find_step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.find().is_none() || self.covered() {
            cx.propagate();
            return;
        }
        // Enter straight after typing means the words just typed
        self.find_settle(cx);
        self.find_sync(cx);
        let (order, counts) = self.find_counts();
        let Some(f) = self.find_mut() else { return };
        let at = f.current.and_then(|(id, n)| Some((order.iter().position(|o| *o == id)?, n)));
        f.current = step(&counts, at, by).map(|(body, n)| (order[body], n));
        f.stepped = true;
        f.moved_at = Instant::now();
        f.reveal.set(true);
        cx.notify();
    }

    /// The messages in order, and how many matches each holds
    fn find_counts(&self) -> (Vec<MessageId>, Vec<usize>) {
        let (PageState::Thread(t), Some(f)) = (&self.page, self.find()) else { return Default::default() };
        t.messages.iter().map(|m| (m.id, f.spots.get(&m.id).map_or(0, Spots::len))).unzip()
    }

    /// Bring the matches up to date with what is shown: called on each render
    /// of the conversation, and does nothing when nothing changed
    pub fn find_sync(&mut self, cx: &mut Context<Self>) {
        let PageState::Thread(t) = &mut self.page else { return };
        let Some(f) = &mut t.find else { return };
        let messages = t.messages.clone();
        let fresh = !f.searched.as_ref().is_some_and(|(q, m)| *q == f.query && Rc::ptr_eq(m, &messages));
        if fresh {
            f.searched = Some((f.query.clone(), messages.clone()));
            f.spots.retain(|id, _| messages.iter().any(|m| m.id == *id));
            for m in messages.iter().filter(|m| m.body_html.is_none()) {
                f.spots.insert(m.id, Spots::Plain(flint_html::find::matches(&plaintext::body(plain_text(m)), &f.query).into()));
            }
            // The last two are always open (see `render_thread`)
            if f.query.chars().count() >= UNFOLD_MIN {
                for m in messages.iter().take(messages.len().saturating_sub(2)) {
                    if !t.expanded.contains(&m.id) && folded_holds(m, &f.query) {
                        t.expanded.insert(m.id);
                    }
                }
            }
        }
        // A folded message's matches can't be seen or stepped to
        let open = messages.len().saturating_sub(2);
        for m in messages.iter().take(open).filter(|m| !t.expanded.contains(&m.id)) {
            f.spots.remove(&m.id);
        }

        let mut ask = Vec::new();
        for (id, body) in &t.html {
            let Some(rendering) = body.rendering() else { continue };
            let want = (rendering, f.query.clone());
            if f.asked.get(id) != Some(&want) {
                ask.push((*id, body.doc_id(), want.clone()));
                f.asked.insert(*id, want);
            }
        }
        for (id, doc, want) in ask {
            let worker = self.html.clone();
            let needle = want.1.clone();
            let found = cx.background_spawn(async move { worker.find(doc, &needle) });
            cx.spawn(async move |this, cx| {
                let found = found.await;
                this.update(cx, |this, cx| {
                    let Some(f) = this.find_mut() else { return };
                    // Asked again since, or answered by a newer question
                    let (Some(found), true) = (found, f.asked.get(&id) == Some(&want)) else { return };
                    f.spots.insert(id, Spots::Html(found.into()));
                    if f.moved_at.elapsed() < FOLLOW {
                        f.reveal.set(true);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        self.find_place();
    }

    /// Settle which match is the current one and hand each HTML body its marks
    fn find_place(&mut self) {
        let (order, counts) = self.find_counts();
        let PageState::Thread(t) = &mut self.page else { return };
        let Some(f) = &mut t.find else { return };
        let holds = |id: MessageId, n: usize| f.spots.get(&id).is_some_and(|s| n < s.len());
        let first = step(&counts, None, 1).map(|(body, n)| (order[body], n));
        let kept = f.current.filter(|(id, n)| f.stepped && holds(*id, *n));
        let current = kept.or_else(|| {
            // The body it was in is being laid out again: it will be back
            f.current.filter(|(id, _)| f.stepped && !f.spots.contains_key(id) && order.contains(id))
        });
        let current = current.or(first);
        if current != f.current {
            f.current = current;
            f.reveal.set(true);
        }
        for (id, body) in &t.html {
            body.set_marks(f.marks(*id));
        }
    }

    /// The marks of a plain body on screen
    fn find_marks(&self, id: MessageId) -> Option<Marks> {
        self.find()?.marks(id)
    }

    /// The body of a plain message with its matches lit up over the words
    pub fn with_marks(&self, m: &WireMessage, body: Div, cx: &mut Context<Self>) -> Div {
        let Some(marks) = self.find_marks(m.id).filter(|m| m.spots.len() > 0) else { return body };
        let Spots::Plain(ranges) = marks.spots.clone() else { return body };
        // The same words laid out the same way, unseen, to tell where each is:
        // SelectableText keeps its own layout to itself
        let text = SharedString::from(plaintext::body(plain_text(m)));
        let ghost = StyledText::new(text.clone());
        let layout = ghost.layout().clone();
        let app = cx.weak_entity();
        let lit = canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                let spots = ranges.iter().map(|r| quads(&layout, &text, r)).collect::<Vec<_>>();
                paint(&marks, &spots, &app, window, cx);
            },
        )
        .absolute()
        .inset_0();
        body.relative().child(div().absolute().inset_0().invisible().child(ghost)).child(lit)
    }

    /// Scroll so a match (in window coordinates) can be read
    fn find_reveal(&mut self, at: Bounds<Pixels>, cx: &mut Context<Self>) {
        let (top, bottom) = (px(DRAG_BAND + MARGIN), self.viewport.height - px(MARGIN));
        if at.top() >= top && at.bottom() <= bottom {
            return;
        }
        let target = top + (bottom - top) * 0.35;
        let offset = self.scroll.offset();
        let y = (offset.y - (at.top() - target)).min(gpui_kit::px(0.)).max(-self.scroll.max_offset().y);
        if (y - offset.y).abs() > gpui_kit::px(0.5) {
            self.scroll.set_offset(point(offset.x, y));
            cx.notify();
        }
    }

    pub fn render_find(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.covered() {
            return None;
        }
        let f = self.find()?;
        let input = f.input.clone();
        let (order, counts) = self.find_counts();
        let total: usize = counts.iter().sum();
        let pending = self.find_pending();
        let status = match f.current.and_then(|(id, n)| Some(counts[..order.iter().position(|o| *o == id)?].iter().sum::<usize>() + n + 1)) {
            _ if f.query.is_empty() => String::new(),
            Some(n) if total > 0 => format!("{n} of {total}"),
            _ if pending => "…".into(),
            _ => "No matches".into(),
        };
        let glyph = |id: &'static str, sign: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded(px(6.))
                .text_size(px(13.))
                .text_color(c(if on { QUIET } else { HINT }))
                .when(on, |d| d.cursor_pointer().hover(|s| s.bg(c(HOVER_STRONG)).text_color(c(INK))))
                .child(sign)
        };
        Some(
            div()
                .id("find-bar")
                .key_context("Find")
                .occlude()
                .absolute()
                // Between the window's top and the page's first row, clear of both
                .top(px(9.))
                .right(px(14.))
                .w(px(340.))
                .max_w(relative(0.8))
                .h(px(38.))
                .flex()
                .items_center()
                .gap(px(2.))
                .pl(px(14.))
                .pr(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(c(EDGE))
                .bg(c(POPOVER))
                .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.35), offset: point(px(0.), px(6.)), blur_radius: px(20.), spread_radius: px(0.), inset: false }])
                .child(div().flex_1().min_w_0().text_size(px(13.5)).text_color(c(INK)).child(gpui_kit::base::Input::new(&input)))
                .child(div().flex_none().px(px(8.)).whitespace_nowrap().text_size(px(12.5)).text_color(c(META)).child(status))
                .child(glyph("find-previous", "↑", total > 0).on_click(cx.listener(|this, _, _, cx| this.find_step(-1, cx))))
                .child(glyph("find-next", "↓", total > 0).on_click(cx.listener(|this, _, _, cx| this.find_step(1, cx))))
                .child(glyph("find-close", "✕", true).on_click(cx.listener(|this, _, window, cx| {
                    this.close_find(window, cx);
                })))
                .into_any_element(),
        )
    }

    /// Some HTML body on screen hasn't answered yet
    fn find_pending(&self) -> bool {
        let (PageState::Thread(t), Some(f)) = (&self.page, self.find()) else { return false };
        t.html.iter().any(|(id, b)| !b.failed() && !f.spots.contains_key(id))
    }
}

impl FindState {
    fn marks(&self, id: MessageId) -> Option<Marks> {
        let spots = self.spots.get(&id)?.clone();
        let current = self.current.filter(|(at, _)| *at == id).map(|(_, n)| n);
        Some(Marks { spots, current, reveal: self.reveal.clone() })
    }
}

/// The boxes that cover a range of laid-out text, one per line it runs over
fn quads(layout: &TextLayout, text: &str, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let second = range.start + text[range.start..].chars().next().map_or(0, char::len_utf8);
    let (Some(mut start), Some(second), Some(end)) =
        (layout.position_for_index(range.start), layout.position_for_index(second), layout.position_for_index(range.end))
    else {
        return Vec::new();
    };
    let (bounds, line) = (layout.bounds(), layout.line_height());
    // The first letter of a wrapped line counts as the end of the line above
    if second.y > start.y {
        start = point(bounds.left(), second.y);
    }
    if start.y == end.y {
        return vec![Bounds::from_corners(start, point(end.x, end.y + line))];
    }
    let mut out = vec![Bounds::from_corners(start, point(bounds.right(), start.y + line))];
    if end.y > start.y + line {
        out.push(Bounds::from_corners(point(bounds.left(), start.y + line), point(bounds.right(), end.y)));
    }
    out.push(Bounds::from_corners(point(bounds.left(), end.y), point(end.x, end.y + line)));
    out
}

/// Light up a body's matches, given where each is in the window, and have
/// the page scroll to the current one if that was asked for
pub fn paint(marks: &Marks, spots: &[Vec<Bounds<Pixels>>], app: &WeakEntity<FlintApp>, window: &mut Window, cx: &mut App) {
    for (i, spot) in spots.iter().enumerate() {
        let current = marks.current == Some(i);
        for b in spot {
            // Just the words, not the whole line they are on
            let tall = b.size.height.min(b.size.height * 0.5 + px(9.));
            let b = Bounds::new(point(b.origin.x, b.origin.y + (b.size.height - tall) / 2.), size(b.size.width, tall));
            let quad = fill(b, ca(WARN, if current { 0.55 } else { 0.25 })).corner_radii(px(2.));
            window.paint_quad(if current { quad.border_widths(px(1.5)).border_color(c(WARN)) } else { quad });
        }
    }
    let Some(at) = marks.current.and_then(|i| spots.get(i)?.first().copied()) else { return };
    if marks.reveal.take() {
        // Not while painting: the page is being read
        let app = app.clone();
        cx.defer(move |cx| {
            app.update(cx, |this, cx| this.find_reveal(at, cx)).ok();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn steps_go_round_through_bodies_in_order() {
        let counts = [2, 0, 1, 3];
        let mut at = None;
        let mut seen = Vec::new();
        for _ in 0..7 {
            at = step(&counts, at, 1);
            seen.push(at.unwrap());
        }
        assert_eq!(seen, [(0, 0), (0, 1), (2, 0), (3, 0), (3, 1), (3, 2), (0, 0)]);
        assert_eq!(step(&counts, Some((0, 0)), -1), Some((3, 2)));
        assert_eq!(step(&counts, Some((2, 0)), -1), Some((0, 1)));
        assert_eq!(step(&counts, None, -1), Some((3, 2)));
        assert_eq!(step(&[], None, 1), None);
        assert_eq!(step(&[0, 0], Some((1, 0)), 1), None);
    }
}
