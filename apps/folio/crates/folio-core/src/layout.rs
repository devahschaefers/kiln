//! The continuous page column: rows of pages stacked top to bottom, centred, each page at its own
//! size (pages in one PDF can differ). A row is one page, or two side by side ([`Spread`]: a
//! book's facing pages, meeting at the spine). Positions come from prefix sums of the rows'
//! heights, so finding the row at a scroll offset is a binary search, whatever the document's
//! length. The view can be turned a quarter at a time ([`Layout::rotation`]): sizes are then the
//! turned page's.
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

/// How pages sit in rows
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spread {
    /// One page per row
    #[default]
    Single,
    /// Facing pages, two per row (pages 1–2, 3–4…)
    Two,
    /// Facing pages after a cover alone on the right (1, 2–3, 4–5…), as a printed book
    Cover,
}

impl Spread {
    pub fn name(self) -> &'static str {
        match self {
            Spread::Single => "single",
            Spread::Two => "two",
            Spread::Cover => "cover",
        }
    }

    pub fn parse(s: &str) -> Option<Spread> {
        [Spread::Single, Spread::Two, Spread::Cover].into_iter().find(|v| v.name() == s)
    }
}

#[derive(Clone, Debug)]
pub struct Layout {
    /// Each page's size as the PDF has it (points), before turning
    sizes: Vec<(f64, f64)>,
    is_known: Vec<bool>,
    known: usize,
    spread: Spread,
    /// Quarter turns clockwise, 0–3
    rotation: u8,
    /// The first page of each row, and `len` at the end
    rows: Vec<u32>,
    /// Each page's row
    row_of: Vec<u32>,
    /// prefix[r] = the heights of rows 0..r, in points (a row is as tall as its tallest page)
    prefix: Vec<f64>,
    /// The widest page (turned), in points
    max_w: f64,
    /// Logical pixels per point
    pub zoom: f64,
    /// Between rows, logical pixels (not zoomed)
    pub gap: f64,
    /// Between facing pages, at the spine
    pub spine: f64,
    /// Above the first row and below the last
    pub pad_y: f64,
    /// The least space beside the widest row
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
            spread: Spread::Single,
            rotation: 0,
            rows: Vec::new(),
            row_of: Vec::new(),
            prefix: Vec::new(),
            max_w: 0.,
            zoom: 1.,
            gap: 24.,
            spine: 2.,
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

    pub fn spread(&self) -> Spread {
        self.spread
    }

    /// Quarter turns clockwise
    pub fn rotation(&self) -> u8 {
        self.rotation
    }

    /// Lay the pages out in rows of `spread`, turned `rotation` quarter turns
    pub fn arrange(&mut self, spread: Spread, rotation: u8) {
        self.spread = spread;
        self.rotation = rotation % 4;
        self.rebuild();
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

    /// The page's size as shown: turned with the view
    fn shown(&self, i: usize) -> (f64, f64) {
        let (w, h) = self.sizes[i];
        if self.rotation % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    fn rebuild(&mut self) {
        let n = self.sizes.len();
        self.rows.clear();
        self.row_of.clear();
        self.row_of.reserve(n);
        let mut i = 0;
        while i < n {
            let r = self.rows.len() as u32;
            self.rows.push(i as u32);
            let two = match self.spread {
                Spread::Single => false,
                Spread::Two => true,
                Spread::Cover => i > 0,
            };
            let count = if two { 2.min(n - i) } else { 1 };
            for _ in 0..count {
                self.row_of.push(r);
            }
            i += count;
        }
        self.rows.push(n as u32);
        self.prefix.clear();
        self.prefix.reserve(self.rows.len());
        self.prefix.push(0.);
        let mut sum = 0.;
        let mut max_w: f64 = 0.;
        for r in 0..self.rows.len() - 1 {
            let mut h: f64 = 0.;
            for p in self.rows[r] as usize..self.rows[r + 1] as usize {
                let (pw, ph) = self.shown(p);
                h = h.max(ph);
                max_w = max_w.max(pw);
            }
            sum += h;
            self.prefix.push(sum);
        }
        self.max_w = max_w;
    }

    /// Page `i`'s size in points, as shown (turned with the view)
    pub fn size_pt(&self, i: usize) -> (f64, f64) {
        self.shown(i)
    }

    /// The widest page, in points (as shown)
    pub fn max_width_pt(&self) -> f64 {
        self.max_w
    }

    /// Whether pages face each other in rows of two
    fn facing(&self) -> bool {
        self.spread != Spread::Single
    }

    /// How many rows
    pub fn rows(&self) -> usize {
        self.rows.len() - 1
    }

    /// Page `i`'s row
    pub fn row_of(&self, i: usize) -> usize {
        self.row_of.get(i).map_or(self.rows(), |&r| r as usize)
    }

    /// The pages in row `r`
    pub fn row_pages(&self, r: usize) -> Range<usize> {
        let r = r.min(self.rows().saturating_sub(1));
        self.rows.get(r).map_or(0, |&a| a as usize)..self.rows.get(r + 1).map_or(0, |&b| b as usize)
    }

    /// The top of row `r` (`r == rows` is just past the last row's gap)
    pub fn row_top(&self, r: usize) -> f64 {
        self.pad_y + self.prefix[r] * self.zoom + r as f64 * self.gap
    }

    /// Row `r`'s height, logical px
    pub fn row_h(&self, r: usize) -> f64 {
        (self.prefix[r + 1] - self.prefix[r]) * self.zoom
    }

    /// The top of page `i` (`i == len` is just past the last row's gap). A page shorter than
    /// the page beside it is centred on the row.
    pub fn page_top(&self, i: usize) -> f64 {
        if i >= self.len() {
            return self.row_top(self.rows());
        }
        let r = self.row_of(i);
        self.row_top(r) + (self.row_h(r) - self.shown(i).1 * self.zoom) / 2.
    }

    /// The column's size: at least the viewport's width, so narrow pages centre in it
    pub fn content_size(&self, view_w: f64) -> (f64, f64) {
        let n = self.len();
        let h = if n == 0 { 0. } else { self.row_top(self.rows()) - self.gap + self.pad_y };
        let w = view_w.max(self.row_width() + 2. * self.pad_x);
        (w, h)
    }

    /// The widest row, logical px: facing pages meet at a spine down the middle
    fn row_width(&self) -> f64 {
        if self.facing() {
            2. * self.max_w * self.zoom + self.spine
        } else {
            self.max_w * self.zoom
        }
    }

    /// Page `i`'s box in content coordinates (centred in a column `content_w` wide; facing
    /// pages either side of its middle, a cover on the right, a last page alone on the left)
    pub fn page_rect(&self, i: usize, content_w: f64) -> Rect {
        let (w, h) = self.shown(i);
        let (w, h) = (w * self.zoom, h * self.zoom);
        let x = if self.facing() {
            let mid = content_w / 2.;
            let right = (i + usize::from(self.spread == Spread::Cover)) % 2 == 1;
            if right {
                mid + self.spine / 2.
            } else {
                mid - self.spine / 2. - w
            }
        } else {
            (content_w - w) / 2.
        };
        Rect::new(x, self.page_top(i), w, h)
    }

    /// Page `i` in device pixels at `scale` (what a sharp render of it is)
    pub fn page_px(&self, i: usize, scale: f64) -> (u32, u32) {
        let (w, h) = self.shown(i);
        (((w * self.zoom * scale).round() as u32).max(1), ((h * self.zoom * scale).round() as u32).max(1))
    }

    /// The row whose slot (the row and the gap below it) holds `y`, clamped to the document
    pub fn row_at(&self, y: f64) -> usize {
        let n = self.rows();
        if n == 0 {
            return 0;
        }
        let (mut lo, mut hi) = (0usize, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.row_top(mid) <= y {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo.saturating_sub(1).min(n - 1)
    }

    /// The first page of the row whose slot holds `y`, clamped to the document
    pub fn page_at(&self, y: f64) -> usize {
        if self.is_empty() {
            return 0;
        }
        self.rows[self.row_at(y)] as usize
    }

    /// The pages any part of whose row is between `y0` and `y1`
    pub fn visible(&self, y0: f64, y1: f64) -> Range<usize> {
        let n = self.rows();
        if n == 0 || y1 <= y0 {
            return 0..0;
        }
        let mut first = self.row_at(y0);
        // y0 in the gap below `first`: the next row is the first seen
        if self.row_top(first) + self.row_h(first) <= y0 && first + 1 < n {
            first += 1;
        }
        let mut last = self.row_at(y1);
        if self.row_top(last) >= y1 && last > first {
            last -= 1;
        }
        let last = last.max(first).min(n - 1);
        self.rows[first] as usize..self.rows[last + 1] as usize
    }

    /// A place: the row's first page, and how far down the row
    pub fn anchor(&self, y: f64) -> Anchor {
        if self.is_empty() {
            return Anchor { page: 0, frac: 0. };
        }
        let r = self.row_at(y);
        let h = self.row_h(r).max(1e-9);
        Anchor { page: self.rows[r] as usize, frac: (y - self.row_top(r)) / h }
    }

    pub fn resolve(&self, a: Anchor) -> f64 {
        if self.is_empty() {
            return 0.;
        }
        let r = self.row_of(a.page.min(self.len() - 1));
        self.row_top(r) + a.frac * self.row_h(r)
    }

    /// The zoom at which the widest row fills `view_w`, less the side padding
    pub fn fit_width(&self, view_w: f64) -> f64 {
        let (pages, spine) = if self.facing() { (2., self.spine) } else { (1., 0.) };
        ((view_w - 2. * self.pad_x - spine) / (pages * self.max_w.max(1.))).clamp(MIN_ZOOM, MAX_ZOOM)
    }

    /// The zoom at which page `i`'s row fits the viewport whole, with a gap's width of desk
    /// above and below it (so, centred, it shows no part of its neighbours)
    pub fn fit_page(&self, i: usize, view_w: f64, view_h: f64) -> f64 {
        if self.is_empty() {
            return 1.;
        }
        let r = self.row_of(i.min(self.len() - 1));
        let pages = self.row_pages(r);
        let w = pages.clone().map(|p| self.shown(p).0).fold(0., f64::max);
        let h = pages.map(|p| self.shown(p).1).fold(0., f64::max);
        let (zw, spine) = if self.facing() { (2. * w, self.spine) } else { (w, 0.) };
        let zw = (view_w - 2. * self.pad_x - spine) / zw.max(1.);
        let zh = (view_h - 2. * self.gap) / h.max(1.);
        zw.min(zh).clamp(MIN_ZOOM, MAX_ZOOM)
    }
}

/// A rect given as fractions of the page (x0, y0, x1, y1), as it shows on the page turned
/// `k` quarter turns clockwise
pub fn turn(f: [f32; 4], k: u8) -> [f32; 4] {
    let [x0, y0, x1, y1] = f;
    match k % 4 {
        1 => [1. - y1, x0, 1. - y0, x1],
        2 => [1. - x1, 1. - y1, 1. - x0, 1. - y0],
        3 => [y0, 1. - x1, y1, 1. - x0],
        _ => f,
    }
}

/// A point on the page as shown turned `k` quarter turns (fractions), back on the page as the
/// PDF has it
pub fn unturn(x: f64, y: f64, k: u8) -> (f64, f64) {
    match k % 4 {
        1 => (y, 1. - x),
        2 => (1. - x, 1. - y),
        3 => (1. - y, x),
        _ => (x, y),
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

    #[test]
    fn facing_pages_share_a_row_and_meet_at_the_spine() {
        let mut l = Layout::new(5, LETTER);
        l.zoom = 1.;
        l.arrange(Spread::Two, 0);
        assert_eq!(l.rows(), 3);
        assert_eq!(l.row_pages(0), 0..2);
        assert_eq!(l.row_pages(2), 4..5);
        let (w, _) = l.content_size(100.);
        assert_eq!(w, 2. * 612. + l.spine + 2. * l.pad_x);
        let (a, b) = (l.page_rect(0, w), l.page_rect(1, w));
        assert_eq!(a.y, b.y);
        assert!((b.x - a.right() - l.spine).abs() < 1e-9 && (a.right() + l.spine / 2. - w / 2.).abs() < 1e-9);
        assert_eq!(l.page_rect(4, w).right(), a.right(), "a last page alone is a left page");
        assert_eq!(l.visible(l.row_top(1) + 5., l.row_top(1) + 50.), 2..4);
        assert_eq!(l.page_at(l.row_top(1) + 5.), 2);
        // With a cover: it is alone, on the right
        l.arrange(Spread::Cover, 0);
        assert_eq!(l.row_pages(0), 0..1);
        assert_eq!(l.row_pages(1), 1..3);
        assert_eq!(l.page_rect(0, w).x, w / 2. + l.spine / 2.);
        assert_eq!(l.page_rect(1, w).right(), w / 2. - l.spine / 2.);
        // An anchor keeps its page through a change of rows
        l.arrange(Spread::Single, 0);
        let a = l.anchor(l.page_top(3) + 10.);
        l.arrange(Spread::Two, 0);
        assert_eq!(l.row_of(a.page), 1);
        assert!((l.fit_width(2. * 612. + l.spine + 2. * l.pad_x) - 1.).abs() < 1e-9);
    }

    #[test]
    fn a_turned_view_swaps_each_pages_width_and_height() {
        let mut l = mixed();
        l.arrange(Spread::Single, 1);
        assert_eq!(l.size_pt(0), (792., 612.));
        assert_eq!(l.size_pt(1), (792., 1224.));
        assert_eq!(l.page_px(2, 1.), (100, 200));
        assert_eq!(l.page_top(1), 20. + 612. + 10.);
        l.arrange(Spread::Single, 2);
        assert_eq!(l.size_pt(1), (1224., 792.));
    }

    #[test]
    fn a_short_page_beside_a_tall_one_is_centred_on_the_row() {
        let mut l = Layout::new(2, LETTER);
        l.set_sizes(0, &[LETTER, (612., 392.)]);
        l.zoom = 1.;
        l.arrange(Spread::Two, 0);
        assert_eq!(l.page_top(1), l.page_top(0) + 200.);
    }

    #[test]
    fn turning_a_rect_and_back_lands_where_it_was() {
        let f = [0.1f32, 0.2, 0.3, 0.6];
        for k in 0..4u8 {
            let t = turn(f, k);
            assert!(t[0] <= t[2] && t[1] <= t[3], "{k}: {t:?}");
            // The rect's corners come back through unturn
            let (a, b) = unturn(f64::from(t[0]), f64::from(t[1]), k);
            let (c, d) = unturn(f64::from(t[2]), f64::from(t[3]), k);
            let (x0, x1) = (a.min(c) as f32, a.max(c) as f32);
            let (y0, y1) = (b.min(d) as f32, b.max(d) as f32);
            assert!((x0 - f[0]).abs() < 1e-6 && (x1 - f[2]).abs() < 1e-6 && (y0 - f[1]).abs() < 1e-6 && (y1 - f[3]).abs() < 1e-6, "{k}");
        }
        // A quarter turn clockwise: the page's top-left corner goes to the top right
        assert_eq!(unturn(0.99, 0.01, 1), (0.01, 0.010000000000000009));
    }
}
