//! The continuous page column: every page stacked top to bottom, centred, each at its own size
//! (pages in one PDF can differ). Positions come from prefix sums of the page heights, so
//! finding the page at a scroll offset is a binary search, whatever the document's length.
//!
//! Units: page sizes are PDF points; everything else is the window's logical pixels, as `f64`
//! (a 5,000-page manual is millions of pixels tall, past where `f32` is pixel-precise). `zoom`
//! is logical pixels per point.
//!
//! Until a worker has reported every page's size, unknown pages are assumed to be the size of
//! the first page; [`Layout::set_sizes`] fills in the real ones and callers keep the reader's
//! place with an [`Anchor`].

use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        (r > x && b > y).then(|| Rect::new(x, y, r - x, b - y))
    }

    pub fn area(&self) -> f64 {
        self.w.max(0.) * self.h.max(0.)
    }
}

/// A place in the document that survives zooming and late page sizes: a page and how far down
/// it, as a fraction of its height (past 1 in the gap below it)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub page: usize,
    pub frac: f64,
}

#[derive(Clone, Debug)]
pub struct Layout {
    sizes: Vec<(f64, f64)>,
    is_known: Vec<bool>,
    known: usize,
    /// prefix[i] = the heights of pages 0..i, in points
    prefix: Vec<f64>,
    max_w: f64,
    /// Logical pixels per point
    pub zoom: f64,
    /// Between pages, logical pixels (not zoomed)
    pub gap: f64,
    /// Above the first page and below the last
    pub pad_y: f64,
    /// The least space beside the widest page
    pub pad_x: f64,
}

pub use folio_engine::protocol::{MAX_ZOOM, MIN_ZOOM};

impl Layout {
    /// `pages` pages, all assumed to be `first` (points) until told otherwise
    pub fn new(pages: usize, first: (f32, f32)) -> Layout {
        let first = sane(first).unwrap_or((612., 792.));
        let mut l = Layout {
            sizes: vec![first; pages],
            is_known: vec![false; pages],
            known: 0,
            prefix: Vec::new(),
            max_w: 0.,
            zoom: 1.,
            gap: 24.,
            pad_y: 28.,
            pad_x: 36.,
        };
        if pages > 0 {
            l.known = 1;
            l.is_known[0] = true;
        }
        l.rebuild();
        l
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    /// How many pages have their real size (the rest are guesses)
    pub fn known(&self) -> usize {
        self.known
    }

    /// Set the real sizes of pages `start..`; returns whether anything moved
    pub fn set_sizes(&mut self, start: usize, sizes: &[(f32, f32)]) -> bool {
        let mut changed = false;
        for (i, s) in sizes.iter().enumerate() {
            let Some(slot) = self.sizes.get_mut(start + i) else { break };
            if let Some(s) = sane(*s) {
                if *slot != s {
                    *slot = s;
                    changed = true;
                }
            }
            if !self.is_known[start + i] {
                self.is_known[start + i] = true;
                self.known += 1;
            }
        }
        if changed {
            self.rebuild();
        }
        changed
    }

    fn rebuild(&mut self) {
        self.prefix.clear();
        self.prefix.reserve(self.sizes.len() + 1);
        let mut sum = 0.;
        self.prefix.push(0.);
        let mut max_w: f64 = 0.;
        for &(w, h) in &self.sizes {
            sum += h;
            self.prefix.push(sum);
            max_w = max_w.max(w);
        }
        self.max_w = max_w;
    }

    /// Page `i`'s size in points
    pub fn size_pt(&self, i: usize) -> (f64, f64) {
        self.sizes[i]
    }

    /// The widest page, in points
    pub fn max_width_pt(&self) -> f64 {
        self.max_w
    }

    /// The top of page `i` (`i == len` is just past the last page's gap)
    pub fn page_top(&self, i: usize) -> f64 {
        self.pad_y + self.prefix[i] * self.zoom + i as f64 * self.gap
    }

    /// The column's size: at least the viewport's width, so narrow pages centre in it
    pub fn content_size(&self, view_w: f64) -> (f64, f64) {
        let n = self.len();
        let h = if n == 0 { 0. } else { self.page_top(n) - self.gap + self.pad_y };
        let w = view_w.max(self.max_w * self.zoom + 2. * self.pad_x);
        (w, h)
    }

    /// Page `i`'s box in content coordinates (centred in a column `content_w` wide)
    pub fn page_rect(&self, i: usize, content_w: f64) -> Rect {
        let (w, h) = self.sizes[i];
        let (w, h) = (w * self.zoom, h * self.zoom);
        Rect::new((content_w - w) / 2., self.page_top(i), w, h)
    }

    /// Page `i` in device pixels at `scale` (what a sharp render of it is)
    pub fn page_px(&self, i: usize, scale: f64) -> (u32, u32) {
        let (w, h) = self.sizes[i];
        (((w * self.zoom * scale).round() as u32).max(1), ((h * self.zoom * scale).round() as u32).max(1))
    }

    /// The page whose slot (the page and the gap below it) holds `y`, clamped to the document
    pub fn page_at(&self, y: f64) -> usize {
        let n = self.len();
        if n == 0 {
            return 0;
        }
        // The first page whose top is past y, minus one
        let (mut lo, mut hi) = (0usize, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.page_top(mid) <= y {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo.saturating_sub(1).min(n - 1)
    }

    /// The pages any part of which is between `y0` and `y1`
    pub fn visible(&self, y0: f64, y1: f64) -> Range<usize> {
        let n = self.len();
        if n == 0 || y1 <= y0 {
            return 0..0;
        }
        let mut first = self.page_at(y0);
        // y0 in the gap below `first`: the next page is the first one seen
        if self.page_top(first) + self.sizes[first].1 * self.zoom <= y0 && first + 1 < n {
            first += 1;
        }
        let mut last = self.page_at(y1);
        if self.page_top(last) >= y1 && last > first {
            last -= 1;
        }
        first..(last + 1).max(first + 1).min(n)
    }

    pub fn anchor(&self, y: f64) -> Anchor {
        if self.is_empty() {
            return Anchor { page: 0, frac: 0. };
        }
        let page = self.page_at(y);
        let h = (self.sizes[page].1 * self.zoom).max(1e-9);
        Anchor { page, frac: (y - self.page_top(page)) / h }
    }

    pub fn resolve(&self, a: Anchor) -> f64 {
        if self.is_empty() {
            return 0.;
        }
        let page = a.page.min(self.len() - 1);
        self.page_top(page) + a.frac * self.sizes[page].1 * self.zoom
    }

    /// The zoom at which the widest page fills `view_w`, less the side padding
    pub fn fit_width(&self, view_w: f64) -> f64 {
        ((view_w - 2. * self.pad_x) / self.max_w.max(1.)).clamp(MIN_ZOOM, MAX_ZOOM)
    }

    /// The zoom at which page `i` fits the viewport whole, with a gap's width of desk above and
    /// below it (so, centred, it shows no part of its neighbours)
    pub fn fit_page(&self, i: usize, view_w: f64, view_h: f64) -> f64 {
        if self.is_empty() {
            return 1.;
        }
        let (w, h) = self.sizes[i.min(self.len() - 1)];
        let zw = (view_w - 2. * self.pad_x) / w.max(1.);
        let zh = (view_h - 2. * self.gap) / h.max(1.);
        zw.min(zh).clamp(MIN_ZOOM, MAX_ZOOM)
    }
}

fn sane((w, h): (f32, f32)) -> Option<(f64, f64)> {
    (w.is_finite() && h.is_finite() && w > 0.5 && h > 0.5 && w < 200_000. && h < 200_000.).then_some((w as f64, h as f64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workers_first_page_guess_is_the_layouts_fit_width_render() {
        for page in [(612f32, 792f32), (595.276, 841.89), (1728., 2088.), (300.5, 200.25), (8.5, 11.)] {
            for (view_w, scale) in [(960., 1.), (960., 2.), (1333., 1.25), (520., 1.5)] {
                let mut l = Layout::new(10, page);
                l.zoom = l.fit_width(view_w);
                assert_eq!(folio_engine::protocol::fit_first(page, view_w, l.pad_x, scale), l.page_px(0, scale), "{page:?} {view_w} {scale}");
            }
        }
    }

    const LETTER: (f32, f32) = (612., 792.);

    fn mixed() -> Layout {
        // Letter, a landscape spread, a tiny card, letter
        let mut l = Layout::new(4, LETTER);
        l.set_sizes(0, &[LETTER, (1224., 792.), (200., 100.), LETTER]);
        l.zoom = 1.;
        l.gap = 10.;
        l.pad_y = 20.;
        l.pad_x = 20.;
        l
    }

    #[test]
    fn tops_are_prefix_sums_plus_gaps() {
        let l = mixed();
        assert_eq!(l.page_top(0), 20.);
        assert_eq!(l.page_top(1), 20. + 792. + 10.);
        assert_eq!(l.page_top(2), 20. + 792. * 2. + 20.);
        assert_eq!(l.page_top(3), 20. + 792. * 2. + 100. + 30.);
        let (_, h) = l.content_size(800.);
        assert_eq!(h, l.page_top(3) + 792. + 20.);
    }

    #[test]
    fn zoom_scales_pages_but_not_gaps() {
        let mut l = mixed();
        l.zoom = 2.;
        assert_eq!(l.page_top(1), 20. + 792. * 2. + 10.);
        assert_eq!(l.page_px(2, 2.), (800, 400));
    }

    #[test]
    fn page_at_finds_the_slot_holding_y() {
        let l = mixed();
        assert_eq!(l.page_at(-50.), 0);
        assert_eq!(l.page_at(0.), 0);
        assert_eq!(l.page_at(20. + 791.), 0);
        assert_eq!(l.page_at(20. + 795.), 0, "the gap belongs to the page above");
        assert_eq!(l.page_at(l.page_top(1)), 1);
        assert_eq!(l.page_at(l.page_top(2) + 50.), 2);
        assert_eq!(l.page_at(1e9), 3);
    }

    #[test]
    fn visible_covers_exactly_the_pages_in_view() {
        let l = mixed();
        // Inside page 0 only
        assert_eq!(l.visible(100., 500.), 0..1);
        // From page 0 into the gap: still page 0
        assert_eq!(l.visible(100., l.page_top(1) - 1.), 0..1);
        // Starting in the gap below page 0: page 1 is the first seen
        assert_eq!(l.visible(l.page_top(1) - 5., l.page_top(1) + 5.), 1..2);
        // Ending exactly at a page's top doesn't count it
        assert_eq!(l.visible(100., l.page_top(1)), 0..1);
        // A tall view sees them all
        assert_eq!(l.visible(0., 1e6), 0..4);
        assert_eq!(l.visible(5., 5.), 0..0);
    }

    #[test]
    fn page_at_agrees_with_a_linear_scan_on_a_huge_document() {
        let mut l = Layout::new(5364, LETTER);
        let sizes: Vec<(f32, f32)> = (0..5364).map(|i| if i % 97 == 0 { (792., 612.) } else { LETTER }).collect();
        l.set_sizes(0, &sizes);
        l.zoom = 1.7;
        let linear = |y: f64| (0..l.len()).rev().find(|&i| l.page_top(i) <= y).unwrap_or(0);
        let (_, h) = l.content_size(1000.);
        let mut y = -10.;
        while y < h + 10. {
            assert_eq!(l.page_at(y), linear(y), "y={y}");
            y += 1733.3;
        }
    }

    #[test]
    fn narrow_pages_centre_and_wide_ones_widen_the_column() {
        let l = mixed();
        let (w, _) = l.content_size(1000.);
        assert_eq!(w, 1224. + 40., "the spread is wider than the view");
        let r = l.page_rect(2, w);
        assert_eq!(r.x, (w - 200.) / 2.);
        let (w2, _) = l.content_size(5000.);
        assert_eq!(w2, 5000.);
    }

    #[test]
    fn an_anchor_survives_zooming() {
        let mut l = mixed();
        let y = l.page_top(1) + 300.;
        let a = l.anchor(y);
        assert_eq!(a.page, 1);
        l.zoom = 3.;
        let y2 = l.resolve(a);
        assert!((y2 - (l.page_top(1) + 900.)).abs() < 1e-9);
        assert_eq!(l.anchor(y2).page, 1);
    }

    #[test]
    fn late_sizes_keep_the_readers_place_through_an_anchor() {
        // All pages assumed letter; page 0 turns out to be tiny
        let mut l = Layout::new(100, LETTER);
        assert_eq!(l.known(), 1);
        let y = l.page_top(50) + 10.;
        let a = l.anchor(y);
        let moved = l.set_sizes(0, &[(100., 100.)]);
        assert!(moved);
        assert_eq!(l.anchor(l.resolve(a)), a);
        assert!(l.resolve(a) < y, "everything below the small page moved up");
        assert!(!l.set_sizes(1, &[LETTER, LETTER]), "the same sizes move nothing");
        assert_eq!(l.known(), 3);
    }

    #[test]
    fn nonsense_sizes_are_ignored() {
        let mut l = Layout::new(3, (0., 0.));
        assert_eq!(l.size_pt(0), (612., 792.), "an unknown first page is assumed letter");
        l.set_sizes(1, &[(f32::NAN, 5.), (-3., 4.)]);
        assert_eq!(l.size_pt(1), (612., 792.));
        assert_eq!(l.size_pt(2), (612., 792.));
    }

    #[test]
    fn fits() {
        let l = mixed();
        assert!((l.fit_width(1264.) - 1.).abs() < 1e-9, "the widest page fills the width");
        let z = l.fit_page(0, 2000., 812.);
        assert!((z - 1.).abs() < 1e-9, "letter fits by height, a gap above and below");
        let z = l.fit_page(2, 240., 10000.);
        assert!((z - 1.).abs() < 1e-9, "the card fits by width");
    }

    #[test]
    fn an_empty_document_is_harmless() {
        let l = Layout::new(0, LETTER);
        assert_eq!(l.visible(0., 100.), 0..0);
        assert_eq!(l.page_at(10.), 0);
        assert_eq!(l.content_size(100.).1, 0.);
        assert_eq!(l.resolve(l.anchor(5.)), 0.);
    }
}
