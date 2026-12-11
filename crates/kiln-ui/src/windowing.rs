//! Windowing for long lists of equal rows inside one ordinary scroll
//! container: build only the rows near the view and stand one spacer, as
//! tall as the rows it replaces, in for each run of the others. The page is
//! as tall as before and scrolls the same, but a frame no longer builds, lays
//! out and paints thousands of rows.
//!
//! Unlike GPUI's `uniform_list`, the rows can sit under a header of any
//! height and above a footer in the same scroll container (one
//! `ScrollHandle`, addressed by child index), so a page with a cover, a
//! title and a long track list scrolls as one.
//!
//! ```ignore
//! // Before building the rows: which to build
//! let window = RowWindow::plan(&scroll, fallback_h, n, row_h, OVERSCAN, first_row_child, reveal, near);
//! // Building them: a kept row is built, a run of the others is one spacer
//! let runs = RowRuns::new(n, |i| window.keeps(i, cursor));
//! for run in runs.runs() {
//!     match run {
//!         Run::Row(i) => children.push(build(*i)),
//!         Run::Gap { len, .. } => children.push(div().h(window.gap(*len)).into_any_element()),
//!     }
//! }
//! // `runs.piece_of(i)` is the child a row (or its spacer) became, for `scroll_to_item`;
//! // `window.redraw_probe(scroll, first_row_child)` asks for another frame when layout
//! // moved the view past the rows built
//! ```

use crate::zoom::{self, px};
use gpui_kit::{canvas, IntoElement, Pixels, ScrollHandle, Styled};
use std::ops::Range;

/// `n` rows `h` points tall (unzoomed) at `zoom`, built one by one, take
/// this many window points: each row's height is rounded to device pixels
/// (`scale` of them to a point) on its own, so a spacer standing in for
/// them is too
pub fn rows_height(h: f32, n: usize, zoom: f32, scale: f32) -> f32 {
    n as f32 * (h * zoom * scale).round() / scale
}

/// One row's height as drawn, at the current zoom and the window's scale
fn row_px(row_h: f32) -> f32 {
    rows_height(row_h, 1, zoom::zoom(), zoom::scale())
}

/// A row to bring into view, and where it lands: `lead` rows below the top
/// of the view, or the page at its very top when the row is one of the first
/// `home_below` (they show with the header)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reveal {
    pub row: usize,
    pub lead: usize,
    pub home_below: usize,
}

impl Reveal {
    /// The row that goes to the top of the view; `None`: the page goes to
    /// its top
    pub fn top_row(&self) -> Option<usize> {
        (self.row >= self.home_below).then(|| self.row.saturating_sub(self.lead))
    }
}

/// The rows (`n`, each `h` tall) within `over` of a view `view_h` tall
/// scrolled `y` down the page, given where the first row starts on the page
/// (`top`; `None`: not known yet, so they might start at the very top). A
/// row about to be revealed brings the view to it (see [`Reveal`]), and so
/// does one the keyboard is moving to (`near`) when it isn't among them
/// already: the view moves just enough to show it, so it ends up at the top
/// or the bottom of the view. Sizes are in the same unit (window pixels).
#[allow(clippy::too_many_arguments)]
pub fn row_range(n: usize, h: f32, over: f32, y: f32, view_h: f32, top: Option<f32>, reveal: Option<Reveal>, near: Option<usize>) -> Range<usize> {
    if n == 0 || h <= 0. {
        return 0..0;
    }
    // `as usize` saturates (∞ → usize::MAX, NaN → 0), and the sums below
    // saturate too, so a huge or infinite view or overscan means "every row"
    // instead of an overflow; for any finite size layout gives, nothing
    // reaches usize::MAX and the result is the plain sum's
    let row_at = |at: f32| (at / h).floor().max(0.) as usize;
    let (mut lo, mut hi) = match (reveal, top) {
        (Some(r), _) => {
            let at = r.top_row().unwrap_or(0);
            (at.saturating_sub(row_at(over).saturating_add(1)), at.saturating_add(row_at(view_h + over)).saturating_add(2))
        }
        (None, Some(top)) => (row_at(y - top - over), row_at(y - top + view_h + over).saturating_add(1)),
        (None, None) => (0, row_at(y + view_h + over).saturating_add(1)),
    };
    if let Some(i) = near.filter(|i| *i < lo || *i >= hi) {
        let reach = row_at(view_h + over).saturating_add(1);
        (lo, hi) = (i.saturating_sub(reach), i.saturating_add(reach).saturating_add(1));
    }
    let hi = hi.min(n);
    lo.min(hi)..hi
}

/// How far down a scroll container is and how tall its view is, in window
/// pixels: `fallback_h` stands in for the view's height before its first
/// layout, and a scroll past the end counts as the end (layout clamps it;
/// the last frame said where that is)
pub fn scroll_view(scroll: &ScrollHandle, fallback_h: Pixels) -> (f32, f32) {
    let view = scroll.bounds();
    let mut view_h = f32::from(view.size.height);
    if view_h <= 0. {
        view_h = f32::from(fallback_h);
    }
    let max = f32::from(scroll.max_offset().y);
    let y = -f32::from(scroll.offset().y);
    let y = if max > 0. { y.min(max) } else { y };
    (y, view_h)
}

/// Which of a list's rows a frame builds: `n` rows, each `row_h` points
/// tall (unzoomed), `rows` of them built
#[derive(Clone, Debug, PartialEq)]
pub struct RowWindow {
    pub rows: Range<usize>,
    /// Each row's height, in points
    pub row_h: f32,
    pub n: usize,
}

impl RowWindow {
    /// Plans a frame from where `scroll` is: the rows within `overscan`
    /// points of its view. `first` is the child index of the list's first
    /// row when the last frame laid out this same list (so where it sat
    /// tells where the rows start), `None` otherwise.
    #[allow(clippy::too_many_arguments)]
    pub fn plan(
        scroll: &ScrollHandle,
        fallback_h: Pixels,
        n: usize,
        row_h: f32,
        overscan: f32,
        first: Option<usize>,
        reveal: Option<Reveal>,
        near: Option<usize>,
    ) -> RowWindow {
        let (y, view_h) = scroll_view(scroll, fallback_h);
        let view = scroll.bounds();
        let top = first.and_then(|i| scroll.bounds_for_item(i)).map(|b| f32::from(b.top() - view.top()));
        let (h, over) = (row_px(row_h), f32::from(px(overscan)));
        RowWindow { rows: row_range(n, h, over, y, view_h, top, reveal, near), row_h, n }
    }

    /// How tall a spacer standing in for `len` rows is: as tall as they
    /// would be drawn ([`rows_height`])
    pub fn gap(&self, len: usize) -> Pixels {
        gpui_kit::px(rows_height(self.row_h, len, zoom::zoom(), zoom::scale()))
    }

    /// Whether row `i` is built (the keyboard's row, `cursor`, always is)
    pub fn keeps(&self, i: usize, cursor: Option<usize>) -> bool {
        self.rows.contains(&i) || cursor == Some(i)
    }

    /// Whether the rows built cover what's on screen now (after layout,
    /// which may have moved the view); `first` is the first row's child
    pub fn covers(&self, scroll: &ScrollHandle, first: usize) -> bool {
        let view = scroll.bounds();
        let Some(row) = scroll.bounds_for_item(first) else { return true };
        let top = f32::from(row.top() - view.top());
        let need = row_range(self.n, row_px(self.row_h), 0., -f32::from(scroll.offset().y), f32::from(view.size.height), Some(top), None, None);
        need.is_empty() || (self.rows.start <= need.start && need.end <= self.rows.end)
    }

    /// A zero-size element to put beside the scroll container: after paint
    /// it asks for another frame if layout moved the view past the rows
    /// built (a reveal or a keyboard jump)
    pub fn redraw_probe(self, scroll: ScrollHandle, first: usize) -> impl IntoElement {
        canvas(|_, _, _| {}, move |_, _, window, _| {
            if !self.covers(&scroll, first) {
                window.request_animation_frame();
            }
        })
        .absolute()
        .size_0()
    }
}

/// One piece of a windowed list: a built row, or a spacer standing in for
/// the `len` rows from `start`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Row(usize),
    Gap { start: usize, len: usize },
}

/// A list of `n` rows as the pieces a frame builds: every kept row, and one
/// gap for each run of the others, in order
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowRuns {
    runs: Vec<Run>,
    piece: Vec<usize>,
}

impl RowRuns {
    pub fn new(n: usize, keep: impl Fn(usize) -> bool) -> Self {
        let mut runs = Vec::new();
        let mut piece = Vec::with_capacity(n);
        let mut gap: Option<usize> = None;
        for i in 0..n {
            if keep(i) {
                if let Some(start) = gap.take() {
                    runs.push(Run::Gap { start, len: i - start });
                }
                piece.push(runs.len());
                runs.push(Run::Row(i));
            } else {
                gap.get_or_insert(i);
                piece.push(runs.len());
            }
        }
        if let Some(start) = gap {
            runs.push(Run::Gap { start, len: n - start });
        }
        RowRuns { runs, piece }
    }

    /// The pieces, in order
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// Which piece row `i` became: its own, or the gap standing in for it
    pub fn piece_of(&self, i: usize) -> Option<usize> {
        self.piece.get(i).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reveal(row: usize) -> Option<Reveal> {
        Some(Reveal { row, lead: 2, home_below: 5 })
    }

    #[test]
    fn a_long_list_builds_the_rows_near_the_view_only() {
        // 3000 rows of 56 under a 400 pt header, 800 pt view, 600 pt around it
        let r = row_range(3000, 56., 600., 0., 800., Some(400.), None, None);
        assert_eq!(r, 0..18);
        // 10 000 pt down: rows from (10000 - 400 - 600) / 56 to (10000 - 400 + 1400) / 56
        let r = row_range(3000, 56., 600., 10_000., 800., Some(400.), None, None);
        assert_eq!(r, 160..197);
        // The end of the list
        let r = row_range(3000, 56., 600., 167_000., 800., Some(400.), None, None);
        assert_eq!(r.end, 3000);
    }

    #[test]
    fn before_the_first_layout_rows_might_start_at_the_top() {
        let r = row_range(3000, 56., 600., 0., 800., None, None, None);
        assert_eq!(r, 0..26);
        assert_eq!(row_range(10, 56., 600., 0., 800., None, None, None), 0..10);
        assert_eq!(row_range(0, 56., 600., 0., 800., None, None, None), 0..0);
        assert_eq!(row_range(10, 0., 600., 0., 800., None, None, None), 0..0, "no height, no rows");
    }

    #[test]
    fn a_revealed_row_brings_its_screen() {
        let r = row_range(3000, 56., 600., 0., 800., Some(400.), reveal(2000), None);
        assert!(r.contains(&1998) && r.contains(&(2000 + 800 / 56)));
        assert!(r.len() < 80, "{r:?}");
        // Near the start, the page goes to its top
        assert_eq!(row_range(3000, 56., 600., 5000., 800., Some(400.), reveal(3), None).start, 0);
        assert_eq!(Reveal { row: 3, lead: 2, home_below: 5 }.top_row(), None);
        assert_eq!(Reveal { row: 5, lead: 2, home_below: 5 }.top_row(), Some(3));
        assert_eq!(Reveal { row: 1, lead: 2, home_below: 0 }.top_row(), Some(0), "never above the first row");
    }

    #[test]
    fn the_keyboards_row_brings_its_screen_when_it_is_far() {
        // Near the view: nothing changes
        let here = row_range(3000, 56., 600., 0., 800., Some(400.), None, None);
        assert_eq!(row_range(3000, 56., 600., 0., 800., Some(400.), None, Some(10)), here);
        // Far: the rows on either side of it, a view and more each way
        let r = row_range(3000, 56., 600., 0., 800., Some(400.), None, Some(2500));
        assert!(r.contains(&(2500 - 800 / 56)) && r.contains(&(2500 + 800 / 56)), "{r:?}");
        assert!(r.len() < 60, "{r:?}");
    }

    #[test]
    fn a_spacer_rounds_each_row_as_it_would_be_drawn() {
        // 56 pt rows at 110% on a 2× screen: 123.2 device pixels, drawn as 123
        assert_eq!(rows_height(56., 10, 1.1, 2.), 615.);
        // At 100% it's what it always was
        assert_eq!(rows_height(56., 10, 1.0, 2.), 560.);
        assert_eq!(rows_height(36., 7, 1.0, 1.), 252.);
    }

    #[test]
    fn the_cursors_row_is_kept_outside_the_window() {
        let w = RowWindow { rows: 10..20, row_h: 48., n: 100 };
        assert!(w.keeps(10, None) && w.keeps(19, None));
        assert!(!w.keeps(20, None) && !w.keeps(9, None));
        assert!(w.keeps(70, Some(70)));
    }

    #[test]
    fn runs_of_unbuilt_rows_become_one_gap_each() {
        let runs = RowRuns::new(10, |i| (3..5).contains(&i) || i == 8);
        assert_eq!(
            runs.runs(),
            &[Run::Gap { start: 0, len: 3 }, Run::Row(3), Run::Row(4), Run::Gap { start: 5, len: 3 }, Run::Row(8), Run::Gap { start: 9, len: 1 }]
        );
        // Each row maps to its piece, or to the gap in its place
        let pieces: Vec<usize> = (0..10).map(|i| runs.piece_of(i).unwrap()).collect();
        assert_eq!(pieces, [0, 0, 0, 1, 2, 3, 3, 3, 4, 5]);
        assert_eq!(runs.piece_of(10), None);
        // The gaps and rows add up to the whole list
        let total: usize = runs.runs().iter().map(|r| match r { Run::Row(_) => 1, Run::Gap { len, .. } => *len }).sum();
        assert_eq!(total, 10);
    }

    #[test]
    fn every_row_kept_or_none_kept() {
        let all = RowRuns::new(4, |_| true);
        assert_eq!(all.runs(), &[Run::Row(0), Run::Row(1), Run::Row(2), Run::Row(3)]);
        assert_eq!((0..4).map(|i| all.piece_of(i).unwrap()).collect::<Vec<_>>(), [0, 1, 2, 3]);
        let none = RowRuns::new(4, |_| false);
        assert_eq!(none.runs(), &[Run::Gap { start: 0, len: 4 }]);
        assert_eq!(RowRuns::new(0, |_| true).runs(), &[]);
    }

    /// verify-5 #2: a huge or infinite view or overscan used to overflow
    /// (`usize::MAX + 1`); it now means every row
    #[test]
    fn a_huge_or_infinite_view_or_overscan_builds_every_row_instead_of_overflowing() {
        let big = [1e30_f32, f32::MAX, f32::INFINITY];
        for v in big {
            for (view_h, over) in [(v, 0.), (800., v), (v, v)] {
                for top in [None, Some(400.)] {
                    for rev in [None, reveal(2000), reveal(3)] {
                        for near in [None, Some(0), Some(2999), Some(usize::MAX)] {
                            let r = row_range(3000, 56., over, 0., view_h, top, rev, near);
                            assert_eq!(r.end, 3000, "{view_h} {over} {top:?} {rev:?} {near:?}");
                        }
                    }
                }
            }
            // A far scroll, or a keyboard row at the very end of usize
            assert_eq!(row_range(3000, 56., 600., v, 800., Some(400.), None, None), 3000..3000);
            assert_eq!(row_range(3000, 56., 600., 0., 800., Some(400.), None, Some(usize::MAX)), 3000..3000);
        }
        // NaN counts as no rows above or below (as `as usize` makes it 0)
        assert_eq!(row_range(3000, 56., f32::NAN, 0., f32::NAN, None, None, None), 0..1);
    }

    /// The saturating sums give exactly the plain sums' result on every
    /// input that didn't overflow before: main's arithmetic, side by side
    /// with today's, on random ordinary inputs
    #[test]
    fn saturating_row_range_equals_the_plain_sums_for_ordinary_sizes() {
        #[allow(clippy::too_many_arguments)]
        fn plain(n: usize, h: f32, over: f32, y: f32, view_h: f32, top: Option<f32>, reveal: Option<Reveal>, near: Option<usize>) -> Range<usize> {
            if n == 0 || h <= 0. {
                return 0..0;
            }
            let row_at = |at: f32| (at / h).floor().max(0.) as usize;
            let (mut lo, mut hi) = match (reveal, top) {
                (Some(r), _) => {
                    let at = r.top_row().unwrap_or(0);
                    (at.saturating_sub(row_at(over) + 1), at + row_at(view_h + over) + 2)
                }
                (None, Some(top)) => (row_at(y - top - over), row_at(y - top + view_h + over) + 1),
                (None, None) => (0, row_at(y + view_h + over) + 1),
            };
            if let Some(i) = near.filter(|i| *i < lo || *i >= hi) {
                let reach = row_at(view_h + over) + 1;
                (lo, hi) = (i.saturating_sub(reach), i + reach + 1);
            }
            let hi = hi.min(n);
            lo.min(hi)..hi
        }
        // xorshift64*: deterministic, no dev-dependency
        let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            s.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        let mut unit = || (next() >> 11) as f32 / (1u64 << 53) as f32;
        for _ in 0..300_000 {
            let n = (unit() * 20_000.) as usize;
            let h = match (unit() * 10.) as u32 { 0 => 0., 1 => -unit() * 50., 2 => unit() * 0.01, _ => 1. + unit() * 120. };
            let over = unit() * 3000. - 200.;
            let y = unit() * 2_000_000. - 1000.;
            let view_h = unit() * 4000. - 100.;
            let top = (unit() < 0.7).then(|| unit() * 2000. - 500.);
            let row = (unit() * 25_000.) as usize;
            let rev = (unit() < 0.3).then(|| Reveal { row, lead: (unit() * 5.) as usize, home_below: (unit() * 8.) as usize });
            let near = (unit() < 0.4).then(|| (unit() * 25_000.) as usize);
            assert_eq!(row_range(n, h, over, y, view_h, top, rev, near), plain(n, h, over, y, view_h, top, rev, near), "{n} {h} {over} {y} {view_h} {top:?} {rev:?} {near:?}");
        }
    }

    /// Real GPUI layout: a header, 1000 rows windowed in one scroll container
    #[test]
    fn a_windowed_list_is_as_tall_as_the_whole_one_and_covers_its_view() {
        use gpui_kit::{div, Context, InteractiveElement, ParentElement, Render, StatefulInteractiveElement, TestAppContext, Window};
        use std::cell::RefCell;
        use std::rc::Rc;
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        const N: usize = 1000;
        const ROW: f32 = 20.;
        struct List {
            scroll: ScrollHandle,
            windowed: bool,
            laid_out: bool,
            built: Rc<RefCell<Vec<usize>>>,
        }
        impl Render for List {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let first = 1; // after the header
                let mut children = vec![div().h(px(100.)).into_any_element()];
                let window = RowWindow::plan(&self.scroll, px(300.), N, ROW, 50., self.laid_out.then_some(first), None, None);
                self.laid_out = true;
                let keep = |i: usize| !self.windowed || window.keeps(i, None);
                let runs = RowRuns::new(N, keep);
                let mut built = self.built.borrow_mut();
                built.clear();
                for run in runs.runs() {
                    match *run {
                        Run::Row(i) => {
                            built.push(i);
                            children.push(div().h(px(ROW)).into_any_element());
                        }
                        Run::Gap { len, .. } => children.push(div().h(px(ROW * len as f32)).into_any_element()),
                    }
                }
                children.push(div().h(px(40.)).into_any_element());
                div()
                    .size_full()
                    .child(div().id("list").size_full().overflow_y_scroll().track_scroll(&self.scroll).children(children))
                    .child(window.redraw_probe(self.scroll.clone(), first))
            }
        }
        let max = |windowed: bool| {
            let mut cx = TestAppContext::single();
            cx.update(|cx| crate::install(crate::Theme::dark(), cx));
            let built: Rc<RefCell<Vec<usize>>> = Rc::default();
            let b2 = built.clone();
            let (view, vcx) = cx.add_window_view(|_, _| List { scroll: ScrollHandle::new(), windowed, laid_out: false, built: b2 });
            vcx.run_until_parked();
            let scroll = vcx.update(|_, cx| view.read(cx).scroll.clone());
            let top_max = scroll.max_offset().y;
            // To the middle: the next frames build the rows there, and they cover the view
            scroll.set_offset(gpui_kit::point(gpui_kit::px(0.), -(top_max / 2.)));
            vcx.update(|w, _| w.refresh());
            vcx.run_until_parked();
            vcx.update(|w, _| w.refresh());
            vcx.run_until_parked();
            let (y, view_h) = scroll_view(&scroll, gpui_kit::px(0.));
            let rows = built.borrow().clone();
            (top_max, y, view_h, rows)
        };
        let (full_max, ..) = max(false);
        let (win_max, y, view_h, rows) = max(true);
        assert_eq!(win_max, full_max, "the spacers keep the page as tall");
        assert!(rows.len() < 100, "only the rows near the view: {}", rows.len());
        // Every row on screen is built
        let first_on = ((y - 100.) / ROW).floor() as usize;
        let last_on = ((y - 100. + view_h) / ROW).ceil() as usize;
        assert!((first_on..last_on).all(|i| rows.contains(&i)), "{first_on}..{last_on} in {rows:?}");
    }
}
