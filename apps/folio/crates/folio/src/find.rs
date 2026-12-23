//! Find (⌘F): a bar that slides in over the pages' top right corner. The query is searched as
//! it's typed, in every page's text the index has read so far, on a background thread, nearest
//! pages first; pages the index reads later are searched as they come. Matches in view are
//! highlighted (see `text::highlights`), the current one stronger.

use crate::app::FolioApp;
use kiln_ui::px as zpx;
use crate::theme;
use folio_core::search::{self, Query};
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A page's matches: byte ranges of its text
type PageHits = Arc<[(u32, u32)]>;

/// Pages a background pass searches before handing its matches over
const BATCH: usize = 192;
const SLIDE: Duration = Duration::from_millis(180);
const BAR_H: f32 = 38.;

pub struct Find {
    pub input: Entity<InputState>,
    pub case: bool,
    pub word: bool,
    pub query: Option<Query>,
    /// What's typed in the bar
    pub input_text: String,
    gen: u64,
    /// Each page's matches (byte ranges of its text); None: not searched yet
    hits: Vec<Option<PageHits>>,
    pub total: usize,
    pub searched: usize,
    /// The current match: page, and which on it
    pub current: Option<(u32, u32)>,
    /// Scroll to the current match once its page's text is here (to place it exactly)
    reveal_pending: bool,
    pub opened_at: Instant,
    pub closing: Option<Instant>,
    /// For the bench: when the query was set, its first match, and when every page was searched
    pub started: Instant,
    pub first_ms: Option<f64>,
    /// When the current match was first picked and brought into view
    pub shown_ms: Option<f64>,
    pub done_ms: Option<f64>,
    task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Find {
    pub fn hits_on(&self, page: usize) -> &[(u32, u32)] {
        self.hits.get(page).and_then(|h| h.as_deref()).unwrap_or(&[])
    }

    /// The current match's number in document order (1-based)
    pub fn ordinal(&self) -> Option<usize> {
        let (p, k) = self.current?;
        let before: usize = self.hits[..p as usize].iter().map(|h| h.as_ref().map_or(0, |h| h.len())).sum();
        Some(before + k as usize + 1)
    }

    /// How far into its slide the bar is (0 hidden, 1 shown)
    fn shown(&self, now: Instant) -> f32 {
        let ease = |t: f32| 1. - (1. - t.clamp(0., 1.)).powi(5);
        match self.closing {
            Some(c) => 1. - ease(now.duration_since(c).as_secs_f32() / (SLIDE.as_secs_f32() * 0.8)),
            None => ease(now.duration_since(self.opened_at).as_secs_f32() / SLIDE.as_secs_f32()),
        }
    }

    pub fn animating(&self, now: Instant) -> bool {
        let s = self.shown(now);
        s > 0. && s < 1.
    }
}

impl FolioApp {
    /// ⌘F: open the bar (or put the caret back in it, its text selected)
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.viewer.as_ref().is_none_or(|v| !v.opened) {
            return;
        }
        self.doc.text.menu = None;
        if let Some(f) = self.doc.find.as_mut().filter(|f| f.closing.is_none()) {
            let input = f.input.clone();
            input.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in document"));
        let sub = cx.subscribe_in(&input, window, |this: &mut FolioApp, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => this.find_changed(cx),
            InputEvent::PressEnter { shift, .. } => this.find_step(!*shift, cx),
            _ => {}
        });
        let (last, case, word) = self.doc.last_find.clone();
        input.update(cx, |s, cx| {
            s.set_value(last.clone(), window, cx);
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        let pages = self.doc.viewer.as_ref().map_or(0, |v| v.pages);
        self.doc.find = Some(Find {
            input,
            case,
            word,
            query: None,
            input_text: String::new(),
            gen: 0,
            hits: vec![None; pages],
            total: 0,
            searched: 0,
            current: None,
            reveal_pending: false,
            opened_at: Instant::now(),
            closing: None,
            started: Instant::now(),
            first_ms: None,
            shown_ms: None,
            done_ms: None,
            task: None,
            _subs: vec![sub],
        });
        if let Some(v) = self.doc.viewer.as_mut() {
            v.start_index();
            v.pump(&mut self.engine);
        }
        if !last.is_empty() {
            self.find_changed(cx);
        }
        cx.notify();
    }

    /// Esc in the bar, or its ×: slide it away and give the pages the keyboard again
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.doc.find.as_mut().filter(|f| f.closing.is_none()) {
            self.doc.last_find = (f.input_text.clone(), f.case, f.word);
            f.closing = Some(Instant::now());
            f.task = None;
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// The bar is gone once it has slid away
    pub fn find_frame(&mut self, now: Instant, window: &mut Window) {
        if let Some(f) = &self.doc.find {
            if f.closing.is_some() && f.shown(now) <= 0. {
                self.doc.find = None;
            } else if f.animating(now) {
                window.request_animation_frame();
            }
        }
    }

    pub fn set_find_option(&mut self, case: Option<bool>, word: Option<bool>, cx: &mut Context<Self>) {
        if let Some(f) = self.doc.find.as_mut() {
            f.case = case.unwrap_or(f.case);
            f.word = word.unwrap_or(f.word);
        }
        self.restart_search(true, cx);
    }

    fn find_changed(&mut self, cx: &mut Context<Self>) {
        self.restart_search(false, cx);
    }

    /// Set the query from the bar (the dev steps type through here too)
    pub fn set_find_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.doc.find.as_ref() else { return };
        let input = f.input.clone();
        input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
        self.restart_search(false, cx);
    }

    /// Search again from scratch: the query or its options changed
    fn restart_search(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let Some(f) = self.doc.find.as_mut() else { return };
        let text = f.input.read(cx).value().to_string();
        let q = Query::new(&text, f.case, f.word);
        f.input_text = text;
        if q == f.query && !force {
            return;
        }
        f.query = q.clone();
        f.gen += 1;
        f.hits = vec![None; v.pages];
        f.total = 0;
        f.searched = 0;
        f.current = None;
        f.reveal_pending = false;
        f.started = Instant::now();
        f.first_ms = None;
        f.shown_ms = None;
        f.done_ms = None;
        f.task = None;
        // Pages the index reads from now on are searched as they come; these are what it has
        v.index.fresh.clear();
        let Some(q) = q else {
            cx.notify();
            return;
        };
        let snapshot: Arc<Vec<Option<Arc<str>>>> = Arc::new(v.index.pages.clone());
        let from = v.current_page();
        let n = v.pages;
        let order: Vec<usize> = (from..n).chain(0..from).filter(|&p| snapshot.get(p).is_some_and(|t| t.is_some())).collect();
        let gen = f.gen;
        let tab = self.doc.id;
        f.task = Some(cx.spawn(async move |this, cx| {
            for chunk in order.chunks(BATCH) {
                let (snap, q, chunk) = (snapshot.clone(), q.clone(), chunk.to_vec());
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        chunk
                            .into_iter()
                            .filter_map(|p| snap[p].as_ref().map(|t| (p, PageHits::from(search::find(t, &q)))))
                            .collect::<Vec<_>>()
                    })
                    .await;
                if this.update(cx, |this, cx| this.in_doc(tab, |this| this.take_hits(gen, found, cx))).is_err() {
                    break;
                }
            }
        }));
        self.check_done();
        cx.notify();
    }

    /// Matches for some pages came in
    fn take_hits(&mut self, gen: u64, found: Vec<(usize, PageHits)>, cx: &mut Context<Self>) {
        let Some(f) = self.doc.find.as_mut().filter(|f| f.gen == gen) else { return };
        for (p, h) in found {
            if f.hits[p].is_none() {
                f.total += h.len();
                f.searched += 1;
                f.hits[p] = Some(h);
            }
        }
        if f.total > 0 && f.first_ms.is_none() {
            f.first_ms = Some(f.started.elapsed().as_secs_f64() * 1000.);
        }
        if f.current.is_none() && f.total > 0 {
            self.pick_current();
            self.reveal(cx);
            if let Some(f) = self.doc.find.as_mut().filter(|f| f.current.is_some() && f.shown_ms.is_none()) {
                f.shown_ms = Some(f.started.elapsed().as_secs_f64() * 1000.);
            }
        }
        self.check_done();
        cx.notify();
    }

    /// After workers' answers: search the pages the index has just read
    pub fn find_fresh(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let fresh = std::mem::take(&mut v.index.fresh);
        let Some(f) = self.doc.find.as_mut() else { return };
        let Some(q) = f.query.clone() else { return };
        let mut found = Vec::new();
        for p in fresh {
            if f.hits.get(p as usize).is_some_and(|h| h.is_none()) {
                if let Some(Some(t)) = v.index.pages.get(p as usize) {
                    found.push((p as usize, PageHits::from(search::find(t, &q))));
                }
            }
        }
        let gen = f.gen;
        let pending = f.reveal_pending;
        if !found.is_empty() {
            self.take_hits(gen, found, cx);
        } else {
            self.check_done();
        }
        // The current match's page text came: place it exactly
        if pending {
            self.reveal(cx);
        }
    }

    fn check_done(&mut self) {
        let (Some(v), Some(f)) = (self.doc.viewer.as_ref(), self.doc.find.as_mut()) else { return };
        if f.done_ms.is_none() && f.query.is_some() && v.index.is_complete() && f.searched == v.pages {
            f.done_ms = Some(f.started.elapsed().as_secs_f64() * 1000.);
        }
    }

    /// The first match at or after the page in view, once every page from there to it has been
    /// searched (the index reads in two places at once: a match further on can come first)
    fn pick_current(&mut self) {
        let (Some(v), Some(f)) = (self.doc.viewer.as_ref(), self.doc.find.as_mut()) else { return };
        f.current = first_from(&f.hits, v.current_page()).map(|p| (p as u32, 0));
    }

    /// Enter / ⌘G: the next match (or the previous), wrapping around
    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(f) = self.doc.find.as_mut() else { return };
        if f.total == 0 {
            return;
        }
        let Some((p, k)) = f.current else {
            self.pick_current();
            self.reveal(cx);
            return;
        };
        let (p, k) = (p as usize, k as usize);
        let n = f.hits.len();
        let here = f.hits_on(p).len();
        f.current = if forward && k + 1 < here {
            Some((p as u32, k as u32 + 1))
        } else if !forward && k > 0 {
            Some((p as u32, k as u32 - 1))
        } else if forward {
            (p + 1..n).chain(0..=p).find(|&q| !f.hits_on(q).is_empty()).map(|q| (q as u32, 0))
        } else {
            (0..p).rev().chain((p..n).rev()).find(|&q| !f.hits_on(q).is_empty()).map(|q| (q as u32, f.hits_on(q).len() as u32 - 1))
        };
        self.reveal(cx);
        cx.notify();
    }

    /// Scroll the current match into view (smoothly when it's near), a third of the way down
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let (Some(v), Some(f)) = (self.doc.viewer.as_mut(), self.doc.find.as_mut()) else { return };
        let Some((p, k)) = f.current else { return };
        let page = p as usize;
        let Some(&(s, e)) = f.hits_on(page).get(k as usize) else { return };
        // Where on the page: exactly from the page's text, else guessed from where in its text
        let (fy0, fy1, exact) = match v.text(page) {
            Some(t) => {
                let (a, b) = t.chars_of(s as usize, e as usize);
                let r = t.rects(a, b);
                match (r.first(), r.last()) {
                    (Some(r0), Some(r1)) => {
                        // Where it shows, turned with the view
                        let c = v.frac_on_canvas(page, [r0[0] / t.w, r0[1] / t.h, r1[2] / t.w, r1[3] / t.h]);
                        let pr = v.page_on_canvas(page);
                        ((c.y - pr.y) / pr.h.max(1.), (c.y + c.h - pr.y) / pr.h.max(1.), true)
                    }
                    _ => (0., 0.05, true),
                }
            }
            None => {
                v.want_text(page);
                let len = v.index.pages.get(page).and_then(|t| t.as_ref()).map_or(1, |t| t.len().max(1));
                let g = s as f64 / len as f64;
                (g, g + 0.02, false)
            }
        };
        f.reveal_pending = !exact;
        let r = v.page_on_canvas(page);
        let (y0, y1) = (r.y + fy0 * r.h, r.y + fy1 * r.h);
        let margin = 24.;
        if y0 < margin + 40. || y1 > v.view_h - margin {
            let target = v.sy + y0 - v.view_h / 3.;
            v.travel_to(target);
        }
        v.pump(&mut self.engine);
        cx.notify();
    }

    /// What the bar says about the matches
    fn find_status(&self) -> String {
        let Some(f) = &self.doc.find else { return String::new() };
        let Some(v) = &self.doc.viewer else { return String::new() };
        if f.query.is_none() {
            return String::new();
        }
        let reading = !v.index.is_complete();
        if f.total == 0 {
            return if reading { format!("Reading… {}%", (v.index.progress() * 100.) as u32) } else { "No matches".into() };
        }
        let n = crate::app::fmt_n(f.total);
        match f.ordinal() {
            Some(o) if reading => format!("{} of {n}+", crate::app::fmt_n(o)),
            Some(o) => format!("{} of {n}", crate::app::fmt_n(o)),
            None => format!("{n} matches"),
        }
    }

    pub fn find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.doc.find.as_ref()?;
        let now = Instant::now();
        let shown = f.shown(now);
        let status = self.find_status();
        let reading = self.doc.viewer.as_ref().is_some_and(|v| f.query.is_some() && !v.index.is_complete());
        let toggle = |id: &'static str, icon: &'static str, on: bool, tip: &'static str| {
            div()
                .id(id)
                .size(zpx(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(zpx(6.))
                .cursor_pointer()
                .when(on, |d| d.bg(theme::selected_bg()))
                .hover(|d| d.bg(theme::hover_bg()))
                .tooltip(kiln_ui::tooltip(tip))
                .child(svg().path(icon).size(zpx(15.)).text_color(if on { theme::accent() } else { theme::ink_muted() }))
        };
        let can_step = f.total > 0;
        let button = |id: &'static str, icon: &'static str, tip: &'static str| {
            div()
                .id(id)
                .size(zpx(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(zpx(6.))
                .when(can_step || id == "find-close", |d| d.cursor_pointer().hover(|d| d.bg(theme::hover_bg())))
                .tooltip(kiln_ui::tooltip(tip))
                .child(svg().path(icon).size(zpx(15.)).text_color(if can_step || id == "find-close" { theme::ink_muted() } else { theme::ink_subtle() }))
        };
        let mod_key = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let bar = div()
            .id("find-bar")
            .occlude()
            .absolute()
            .top(zpx(10. - (1. - shown) * (BAR_H + 16.)))
            .right(zpx(22.))
            .opacity(shown)
            .h(zpx(BAR_H))
            .pl(zpx(10.))
            .pr(zpx(5.))
            .flex()
            .items_center()
            .gap(zpx(2.))
            .rounded(zpx(10.))
            .bg(theme::toolbar_bg())
            .border_1()
            .border_color(theme::hairline())
            .shadow(theme::popover_shadows().to_vec())
            .text_size(zpx(13.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(svg().path("icons/search.svg").size(zpx(14.)).flex_none().text_color(theme::ink_subtle()))
            .child(div().w(zpx(200.)).h(zpx(26.)).px(zpx(6.)).flex().items_center().child(gpui_kit::base::Input::new(&f.input)))
            .child(
                div()
                    .min_w(zpx(78.))
                    .px(zpx(6.))
                    .flex()
                    .justify_end()
                    .text_size(zpx(12.))
                    .text_color(if reading { theme::ink_subtle() } else { theme::ink_muted() })
                    .whitespace_nowrap()
                    .child(status),
            )
            .child(div().w(px(1.)).h(zpx(18.)).mx(zpx(4.)).bg(theme::hairline()))
            .child(toggle("find-case", "icons/case-sensitive.svg", f.case, "Match Case").on_click(cx.listener(|this, _, _, cx| {
                let on = this.doc.find.as_ref().is_some_and(|f| !f.case);
                this.set_find_option(Some(on), None, cx);
            })))
            .child(toggle("find-word", "icons/folio/whole-word.svg", f.word, "Whole Words").on_click(cx.listener(|this, _, _, cx| {
                let on = this.doc.find.as_ref().is_some_and(|f| !f.word);
                this.set_find_option(None, Some(on), cx);
            })))
            .child(
                button("find-prev", "icons/chevron-up.svg", if mod_key == "⌘" { "Previous (⇧⌘G)" } else { "Previous (Shift+Enter)" })
                    .on_click(cx.listener(|this, _, _, cx| this.find_step(false, cx))),
            )
            .child(
                button("find-next", "icons/chevron-down.svg", if mod_key == "⌘" { "Next (⌘G)" } else { "Next (Enter)" })
                    .on_click(cx.listener(|this, _, _, cx| this.find_step(true, cx))),
            )
            .child(button("find-close", "icons/folio/x.svg", "Close (Esc)").on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))))
            // While the index reads: how far, as a hairline along the bar's foot
            .when(reading, |d| {
                let done = self.doc.viewer.as_ref().map_or(0., |v| v.index.progress()) as f32;
                d.child(
                    div()
                        .absolute()
                        .bottom(zpx(3.))
                        .left(zpx(14.))
                        .right(zpx(14.))
                        .h(zpx(2.))
                        .rounded_full()
                        .bg(theme::hairline())
                        .child(div().h_full().w(relative(done)).rounded_full().bg(theme::alpha(theme::accent(), 0.7))),
                )
            });
        Some(bar.into_any_element())
    }
}

/// The first page from `from` on (then from the start) with a match, if every page before it
/// in that order has been searched
fn first_from(hits: &[Option<PageHits>], from: usize) -> Option<usize> {
    let n = hits.len();
    for p in (from.min(n)..n).chain(0..from.min(n)) {
        match &hits[p] {
            None => return None,
            Some(h) if !h.is_empty() => return Some(p),
            Some(_) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{first_from, PageHits};

    #[test]
    fn the_first_match_waits_for_the_pages_before_it() {
        let some = |n: usize| Some(PageHits::from(vec![(0, 1); n]));
        let mut hits = vec![None; 10];
        // A match on page 8 came first; pages 5..8 haven't been searched
        hits[8] = some(2);
        assert_eq!(first_from(&hits, 5), None);
        hits[5] = some(0);
        hits[6] = some(1);
        assert_eq!(first_from(&hits, 5), Some(6));
        // Nothing from 5 to the end: wraps to the start
        let mut hits = vec![some(0); 10];
        hits[2] = some(3);
        assert_eq!(first_from(&hits, 5), Some(2));
        assert_eq!(first_from(&vec![some(0); 4], 1), None);
    }
}
