//! What to render next, in what order, and what to stop rendering.
//!
//! Three tiers (spec §3):
//! - **Preview**: every page small (about 192 px wide), for a window of pages around the reader,
//!   so a page scrolled into view always has something to show, if only soft.
//! - **Sharp**: visible pages at the window's device resolution.
//! - **Tiles**: past a size (zoomed in far), a page is drawn in 512 px tiles of the visible part
//!   only, over a "base" render of the whole page at a modest size.
//!
//! Order: visible pages missing any picture get a preview first; then sharp (and tiles) for the
//! visible pages, centre first; then previews ahead in the direction of travel, a few behind; the
//! pages next to the view sharp; then previews outward through the window. While the view moves
//! fast (a fling, a zoom gesture), previews ahead come before sharp renders and no tiles are
//! asked for: a page that will be gone in 100 ms isn't worth a tile.
//!
//! [`Planner::wants`] says whether a request still matters; the app cancels the ones that
//! don't. Nothing here knows about GPUI or workers.

use crate::layout::{Layout, Rect};
use folio_engine::{Region, RenderSpec};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Preview { page: u32, w: u32, h: u32 },
    Sharp { page: u32, w: u32, h: u32 },
    Tile { page: u32, page_w: u32, page_h: u32, col: u16, row: u16 },
}

impl Key {
    pub fn page(&self) -> u32 {
        match *self {
            Key::Preview { page, .. } | Key::Sharp { page, .. } | Key::Tile { page, .. } => page,
        }
    }

    pub fn tier(&self) -> Tier {
        match self {
            Key::Preview { .. } => Tier::Preview,
            Key::Sharp { .. } => Tier::Sharp,
            Key::Tile { .. } => Tier::Tile,
        }
    }

    /// What to ask a worker for; `tile` is the tile edge in pixels
    pub fn spec(&self, tile: u32) -> RenderSpec {
        match *self {
            Key::Preview { page, w, h } | Key::Sharp { page, w, h } => {
                RenderSpec { page, page_w: w, page_h: h, region: Region::Full, night: false, rotation: 0 }
            }
            Key::Tile { page, page_w, page_h, col, row } => {
                let (x, y) = (col as u32 * tile, row as u32 * tile);
                let region = Region::Tile { x: x as i32, y: y as i32, w: tile.min(page_w - x), h: tile.min(page_h - y) };
                RenderSpec { page, page_w, page_h, region, night: false, rotation: 0 }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    Preview,
    Sharp,
    Tile,
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Preview width in pixels (the long side is capped at `preview_max`)
    pub preview_w: u32,
    pub preview_max: u32,
    /// Pages each side of the reader that keep previews
    pub window: usize,
    /// Previews asked for first in the direction of travel
    pub ahead: usize,
    pub tile: u32,
    /// A page bigger than this (pixels) is tiled
    pub sharp_max_px: u64,
    /// The whole-page render under the tiles, at most this many pixels
    pub base_px: u64,
    /// Tiles this far outside the view (logical px) are fetched too
    pub tile_margin: f64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            preview_w: 192,
            preview_max: 320,
            window: 500,
            ahead: 24,
            tile: 512,
            sharp_max_px: 8 << 20,
            base_px: 3 << 20,
            tile_margin: 256.,
        }
    }
}

/// What the reader sees
#[derive(Clone, Copy, Debug)]
pub struct View {
    /// The visible part of the column, in content coordinates
    pub rect: Rect,
    pub content_w: f64,
    /// Device pixels per logical pixel
    pub scale: f64,
    /// +1 down, -1 up, 0 still
    pub dir: i8,
    /// A fling or a zoom gesture: previews first, no tiles
    pub fast: bool,
    /// So fast that a page is on screen for less than a sharp render takes to arrive: previews
    /// only (a sharp page would be uploaded to the GPU after it has gone)
    pub hurry: bool,
    /// A zoom gesture is under way: the bitmaps on screen stretch, and nothing but a missing
    /// preview is rendered until it ends (every step would change the sizes wanted)
    pub zooming: bool,
    /// The pages the thumbnail sidebar shows (`start..end`), if it's open: they get previews
    /// right after the previews ahead, and keep them, wherever the reader is
    pub thumbs: Option<(usize, usize)>,
}

/// How a visible page is drawn sharp
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sharp {
    Full { w: u32, h: u32 },
    /// Too big for one bitmap: a `base` render under tiles of the `page`-sized raster
    Tiled { base: (u32, u32), page: (u32, u32) },
}

pub fn preview_size(layout: &Layout, page: usize, cfg: &Config) -> (u32, u32) {
    let (w, h) = layout.size_pt(page);
    let mut s = cfg.preview_w as f64 / w;
    if h * s > cfg.preview_max as f64 {
        s = cfg.preview_max as f64 / h;
    }
    (((w * s).round() as u32).max(1), ((h * s).round() as u32).max(1))
}

pub fn sharp_for(layout: &Layout, page: usize, scale: f64, cfg: &Config) -> Sharp {
    let (w, h) = layout.page_px(page, scale);
    let px = w as u64 * h as u64;
    if px <= cfg.sharp_max_px {
        return Sharp::Full { w, h };
    }
    let k = (cfg.base_px as f64 / px as f64).sqrt();
    let base = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
    Sharp::Tiled { base, page: (w, h) }
}

pub struct Planner<'a> {
    pub layout: &'a Layout,
    pub view: View,
    pub cfg: &'a Config,
    visible: Range<usize>,
    /// Visible pages, the one nearest the view's centre first
    order: Vec<usize>,
    center: usize,
}

impl<'a> Planner<'a> {
    pub fn new(layout: &'a Layout, view: View, cfg: &'a Config) -> Self {
        let visible = layout.visible(view.rect.y, view.rect.bottom());
        let cy = view.rect.y + view.rect.h / 2.;
        let mut order: Vec<usize> = visible.clone().collect();
        let dist = |p: usize| {
            let r = layout.page_rect(p, view.content_w);
            ((r.y + r.h / 2.) - cy).abs()
        };
        order.sort_by(|a, b| dist(*a).total_cmp(&dist(*b)));
        let center = if layout.is_empty() { 0 } else { layout.page_at(cy) };
        Planner { layout, view, cfg, visible, order, center }
    }

    pub fn visible(&self) -> Range<usize> {
        self.visible.clone()
    }

    /// The page at the middle of the view
    pub fn center(&self) -> usize {
        self.center
    }

    pub fn preview_key(&self, p: usize) -> Key {
        let (w, h) = preview_size(self.layout, p, self.cfg);
        Key::Preview { page: p as u32, w, h }
    }

    pub fn sharp(&self, p: usize) -> Sharp {
        sharp_for(self.layout, p, self.view.scale, self.cfg)
    }

    fn sharp_key(&self, p: usize) -> Key {
        match self.sharp(p) {
            Sharp::Full { w, h } => Key::Sharp { page: p as u32, w, h },
            Sharp::Tiled { base: (w, h), .. } => Key::Sharp { page: p as u32, w, h },
        }
    }

    /// The tiles of page `p` that meet the view grown by `margin`, nearest the view's centre first
    pub fn tiles(&self, p: usize, margin: f64) -> Vec<Key> {
        let Sharp::Tiled { page: (pw, ph), .. } = self.sharp(p) else { return Vec::new() };
        let r = self.layout.page_rect(p, self.view.content_w);
        let v = &self.view.rect;
        let grown = Rect::new(v.x - margin, v.y - margin, v.w + 2. * margin, v.h + 2. * margin);
        let Some(seen) = r.intersect(&grown) else { return Vec::new() };
        let s = self.view.scale;
        let t = self.cfg.tile as f64;
        let (cols, rows) = (pw.div_ceil(self.cfg.tile), ph.div_ceil(self.cfg.tile));
        let c0 = (((seen.x - r.x) * s) / t).floor().max(0.) as u32;
        let c1 = ((((seen.right() - r.x) * s) / t).ceil() as u32).min(cols);
        let r0 = (((seen.y - r.y) * s) / t).floor().max(0.) as u32;
        let r1 = ((((seen.bottom() - r.y) * s) / t).ceil() as u32).min(rows);
        let (cx, cy) = ((v.x + v.w / 2. - r.x) * s, (v.y + v.h / 2. - r.y) * s);
        let mut out = Vec::new();
        for row in r0..r1 {
            for col in c0..c1 {
                out.push(Key::Tile { page: p as u32, page_w: pw, page_h: ph, col: col as u16, row: row as u16 });
            }
        }
        let d = |k: &Key| match *k {
            Key::Tile { col, row, .. } => {
                let (x, y) = ((col as f64 + 0.5) * t, (row as f64 + 0.5) * t);
                (x - cx).powi(2) + (y - cy).powi(2)
            }
            _ => 0.,
        };
        out.sort_by(|a, b| d(a).total_cmp(&d(b)));
        out
    }

    /// Up to `limit` requests, most urgent first. `have` is true for anything cached or already
    /// being rendered; `any_picture` for a page with a preview or a sharp render of any size.
    pub fn plan(&self, limit: usize, have: impl Fn(&Key) -> bool, any_picture: impl Fn(usize) -> bool) -> Vec<Key> {
        let mut out: Vec<Key> = Vec::new();
        let n = self.layout.len();
        if n == 0 || limit == 0 {
            return out;
        }
        let mut push = |k: Key, out: &mut Vec<Key>| {
            if out.len() < limit && !have(&k) && !out.contains(&k) {
                out.push(k);
            }
            out.len() >= limit
        };
        // 1. Nothing on screen may be blank
        for &p in &self.order {
            if !any_picture(p) && push(self.preview_key(p), &mut out) {
                return out;
            }
        }
        if self.view.zooming {
            return out;
        }
        let sharp_visible = |out: &mut Vec<Key>, push: &mut dyn FnMut(Key, &mut Vec<Key>) -> bool| {
            for &p in &self.order {
                if push(self.sharp_key(p), out) {
                    return true;
                }
            }
            false
        };
        if !self.view.fast {
            if sharp_visible(&mut out, &mut push) {
                return out;
            }
            for margin in [0., self.cfg.tile_margin] {
                for &p in &self.order {
                    for k in self.tiles(p, margin) {
                        if push(k, &mut out) {
                            return out;
                        }
                    }
                }
            }
        }
        // 2. Previews ahead in the direction of travel, a few behind
        let dir: i64 = if self.view.dir < 0 { -1 } else { 1 };
        let (first, last) = (self.visible.start as i64, self.visible.end as i64 - 1);
        let page_at = |k: i64, forward: bool| -> Option<usize> {
            let p = if forward == (dir > 0) { last + k } else { first - k };
            (0..n as i64).contains(&p).then_some(p as usize)
        };
        for k in 1..=self.cfg.ahead as i64 {
            if let Some(p) = page_at(k, true) {
                if push(self.preview_key(p), &mut out) {
                    return out;
                }
            }
        }
        for k in 1..=(self.cfg.ahead as i64 / 4).max(1) {
            if let Some(p) = page_at(k, false) {
                if push(self.preview_key(p), &mut out) {
                    return out;
                }
            }
        }
        // The thumbnails in sight
        for p in self.thumbs() {
            if push(self.preview_key(p), &mut out) {
                return out;
            }
        }
        if self.view.fast {
            if !self.view.hurry && sharp_visible(&mut out, &mut push) {
                return out;
            }
        } else {
            // 3. The pages next to the view, sharp, so a short scroll lands on sharp text
            for p in [page_at(1, true), page_at(1, false)].into_iter().flatten() {
                if matches!(self.sharp(p), Sharp::Full { .. }) && push(self.sharp_key(p), &mut out) {
                    return out;
                }
            }
        }
        // The visible pages' own previews (a page that went straight to sharp has none: it's
        // what shows when the zoom changes, and the thumbnail of it)
        for &p in &self.order {
            if push(self.preview_key(p), &mut out) {
                return out;
            }
        }
        // 4. Previews out through the window, two ahead for each one behind
        let (mut a, mut b) = (1i64, 1i64);
        let reach = self.cfg.window as i64;
        let window = self.window();
        let in_window = |p: usize| window.contains(&p);
        loop {
            let mut any = false;
            for _ in 0..2 {
                if let Some(p) = page_at(a, true) {
                    any = true;
                    if in_window(p) && push(self.preview_key(p), &mut out) {
                        return out;
                    }
                }
                a += 1;
            }
            if let Some(p) = page_at(b, false) {
                any = true;
                if in_window(p) && push(self.preview_key(p), &mut out) {
                    return out;
                }
            }
            b += 1;
            if !any || (a > reach + 2 && b > reach + 2) {
                break;
            }
        }
        out
    }

    /// The pages that keep previews
    pub fn window(&self) -> Range<usize> {
        let n = self.layout.len();
        self.center.saturating_sub(self.cfg.window)..(self.center + self.cfg.window + 1).min(n)
    }

    /// The pages the thumbnail sidebar shows (empty when it's closed)
    pub fn thumbs(&self) -> Range<usize> {
        match self.view.thumbs {
            Some((s, e)) => s.min(self.layout.len())..e.min(self.layout.len()),
            None => 0..0,
        }
    }

    /// Whether page `p` keeps its preview: it's in the window around the reader, or a thumbnail
    /// in sight
    pub fn keeps_preview(&self, p: usize) -> bool {
        self.window().contains(&p) || self.thumbs().contains(&p)
    }

    /// Whether a request (in flight or cached) still matters for this view
    pub fn wants(&self, key: &Key) -> bool {
        let p = key.page() as usize;
        if p >= self.layout.len() {
            return false;
        }
        match *key {
            Key::Preview { .. } => self.keeps_preview(p),
            Key::Sharp { w, h, .. } => {
                let near = self.visible.start.saturating_sub(1)..self.visible.end + 1;
                near.contains(&p) && self.sharp_key(p) == Key::Sharp { page: p as u32, w, h }
            }
            Key::Tile { page_w, page_h, .. } => {
                self.visible.contains(&p)
                    && matches!(self.sharp(p), Sharp::Tiled { page, .. } if page == (page_w, page_h))
                    && self.tiles(p, self.cfg.tile_margin * 2.).contains(key)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const LETTER: (f32, f32) = (612., 792.);

    fn doc(pages: usize) -> Layout {
        let mut l = Layout::new(pages, LETTER);
        l.zoom = 1.0;
        l.gap = 10.;
        l.pad_y = 10.;
        l
    }

    /// A 1000 x 900 view whose top is at page `p`'s top (it sees the top of the next page too)
    fn view_at(l: &Layout, p: usize, dir: i8, fast: bool) -> View {
        let (cw, _) = l.content_size(1000.);
        View { rect: Rect::new(0., l.page_top(p), 1000., 900.), content_w: cw, scale: 2., dir, fast, hurry: false, zooming: false, thumbs: None }
    }

    fn none(_: &Key) -> bool {
        false
    }

    #[test]
    fn a_blank_view_gets_previews_first_then_sharp_centre_first() {
        let l = doc(100);
        let cfg = Config::default();
        let p = Planner::new(&l, view_at(&l, 10, 0, false), &cfg);
        assert_eq!(p.visible(), 10..12);
        let plan = p.plan(6, none, |_| false);
        // Page 10 fills most of the view, so it's the centre
        assert_eq!(plan[0], p.preview_key(10));
        assert_eq!(plan[1], p.preview_key(11));
        assert_eq!(plan[2], Key::Sharp { page: 10, w: 1224, h: 1584 });
        assert_eq!(plan[3], Key::Sharp { page: 11, w: 1224, h: 1584 });
        // Then previews ahead (down by default)
        assert_eq!(plan[4], p.preview_key(12));
        assert_eq!(plan.len(), 6);
    }

    #[test]
    fn pages_with_a_picture_skip_the_blank_pass() {
        let l = doc(100);
        let cfg = Config::default();
        let p = Planner::new(&l, view_at(&l, 10, 0, false), &cfg);
        let plan = p.plan(2, none, |_| true);
        assert!(matches!(plan[0], Key::Sharp { page: 10, .. }));
    }

    #[test]
    fn a_fling_wants_previews_ahead_before_sharp_and_follows_direction() {
        let l = doc(200);
        let cfg = Config { ahead: 8, ..Config::default() };
        let p = Planner::new(&l, view_at(&l, 100, -1, true), &cfg);
        let plan = p.plan(30, none, |_| true);
        let first_sharp = plan.iter().position(|k| matches!(k, Key::Sharp { .. })).unwrap();
        // 8 ahead (upwards: 99, 98, ...) and 2 behind before any sharp render
        assert_eq!(first_sharp, 10);
        assert_eq!(plan[0], p.preview_key(99));
        assert_eq!(plan[7], p.preview_key(92));
        assert_eq!(plan[8], p.preview_key(102));
        assert!(!plan.iter().any(|k| matches!(k, Key::Tile { .. })));
    }

    #[test]
    fn what_we_have_or_are_rendering_is_not_asked_for_again() {
        let l = doc(50);
        let cfg = Config::default();
        let p = Planner::new(&l, view_at(&l, 0, 1, false), &cfg);
        let have: HashSet<Key> = p.plan(10, none, |_| true).into_iter().collect();
        let next = p.plan(10, |k| have.contains(k), |_| true);
        assert!(next.iter().all(|k| !have.contains(k)));
        assert_eq!(next.len(), 10);
    }

    #[test]
    fn the_window_bounds_previews_and_the_plan_ends_when_its_full() {
        let l = doc(1000);
        let cfg = Config { window: 20, ahead: 5, ..Config::default() };
        let p = Planner::new(&l, view_at(&l, 500, 1, false), &cfg);
        let plan = p.plan(10_000, none, |_| true);
        let previews: Vec<u32> =
            plan.iter().filter_map(|k| if let Key::Preview { page, .. } = k { Some(*page) } else { None }).collect();
        assert!(previews.iter().all(|&pg| (480..=521).contains(&pg)), "{previews:?}");
        // Every page in the window, the visible ones too (after their sharp renders)
        assert_eq!(previews.len(), 41);
        assert!(p.wants(&p.preview_key(480)));
        assert!(!p.wants(&p.preview_key(479)));
    }

    #[test]
    fn zoomed_far_in_a_page_is_tiled_over_a_base_and_only_seen_tiles_are_asked_for() {
        let mut l = doc(10);
        l.zoom = 6.; // letter at 6x, 2x scale: 7344 x 9504 px
        let cfg = Config::default();
        let (cw, _) = l.content_size(1000.);
        let r = l.page_rect(3, cw);
        // A 1000 x 800 view on the page's middle
        let view = View { rect: Rect::new(r.x + 1000., r.y + 2000., 1000., 800.), content_w: cw, scale: 2., dir: 0, fast: false, hurry: false, zooming: false, thumbs: None };
        let p = Planner::new(&l, view, &cfg);
        let Sharp::Tiled { base, page } = p.sharp(3) else { panic!("not tiled") };
        assert_eq!(page, (7344, 9504));
        assert!((base.0 as u64 * base.1 as u64) <= cfg.base_px + 10_000);
        let plan = p.plan(1000, none, |_| true);
        assert_eq!(plan[0], Key::Sharp { page: 3, w: base.0, h: base.1 }, "the base first");
        let tiles: Vec<&Key> = plan.iter().filter(|k| matches!(k, Key::Tile { .. })).collect();
        // The view is 2000 x 1600 device px: 4-5 columns x 4-5 rows, plus the margin ring
        let strict = p.tiles(3, 0.);
        assert!((16..=25).contains(&strict.len()), "{}", strict.len());
        assert_eq!(&tiles[..strict.len()], strict.iter().collect::<Vec<_>>().as_slice());
        // The first tile is the one under the view's centre
        let Key::Tile { col, row, .. } = strict[0] else { unreachable!() };
        assert_eq!((col, row), ((2000 + 1000) / 512, (4000 + 800) / 512));
        // A tile far away isn't wanted; a seen one is
        assert!(p.wants(&strict[0]));
        assert!(!p.wants(&Key::Tile { page: 3, page_w: 7344, page_h: 9504, col: 0, row: 0 }));
    }

    #[test]
    fn tiles_at_the_edge_are_clipped_to_the_page() {
        let k = Key::Tile { page: 0, page_w: 1100, page_h: 600, col: 2, row: 1 };
        let s = k.spec(512);
        assert_eq!(s.region, Region::Tile { x: 1024, y: 512, w: 76, h: 88 });
    }

    #[test]
    fn a_zoom_change_makes_old_sharp_renders_unwanted() {
        let mut l = doc(10);
        let cfg = Config::default();
        let p = Planner::new(&l, view_at(&l, 2, 0, false), &cfg);
        let old = p.plan(10, none, |_| true)[0];
        assert!(p.wants(&old));
        l.zoom = 1.5;
        let p = Planner::new(&l, view_at(&l, 2, 0, false), &cfg);
        assert!(!p.wants(&old));
        // Far pages' sharp renders aren't wanted either
        assert!(!p.wants(&Key::Sharp { page: 9, w: 1836, h: 2376 }));
    }

    #[test]
    fn previews_keep_the_page_shape_and_cap_the_long_side() {
        let mut l = Layout::new(2, LETTER);
        l.set_sizes(1, &[(100., 2000.)]);
        let cfg = Config::default();
        assert_eq!(preview_size(&l, 0, &cfg), (192, 248));
        assert_eq!(preview_size(&l, 1, &cfg), (16, 320));
    }

    #[test]
    fn an_empty_document_plans_nothing() {
        let l = doc(0);
        let cfg = Config::default();
        let view = View { rect: Rect::new(0., 0., 100., 100.), content_w: 100., scale: 1., dir: 0, fast: false, hurry: false, zooming: false, thumbs: None };
        assert!(Planner::new(&l, view, &cfg).plan(10, none, |_| false).is_empty());
    }

    #[test]
    fn during_a_zoom_gesture_only_blank_pages_get_anything() {
        let l = Layout::new(50, LETTER);
        let cfg = Config::default();
        let mut view = view_at(&l, 10, 1, true);
        view.zooming = true;
        let p = Planner::new(&l, view, &cfg);
        let none_have = p.plan(16, |_| false, |_| false);
        assert!(!none_have.is_empty() && none_have.iter().all(|k| k.tier() == Tier::Preview && p.visible().contains(&(k.page() as usize))));
        // With a picture on every page, nothing at all until the gesture ends
        assert!(p.plan(16, |_| false, |_| true).is_empty());
    }

    #[test]
    fn in_a_hurry_a_fling_asks_for_previews_only() {
        let l = Layout::new(500, LETTER);
        let cfg = Config::default();
        let fast = Planner::new(&l, view_at(&l, 100, 1, true), &cfg);
        assert!(fast.plan(64, none, |_| true).iter().any(|k| k.tier() == Tier::Sharp), "a fling still sharpens what it can");
        let mut view = view_at(&l, 100, 1, true);
        view.hurry = true;
        let hurry = Planner::new(&l, view, &cfg);
        let plan = hurry.plan(64, none, |_| true);
        assert!(!plan.is_empty() && plan.iter().all(|k| k.tier() == Tier::Preview), "{plan:?}");
    }

    #[test]
    fn thumbnails_in_sight_get_previews_and_keep_them_far_from_the_reader() {
        let l = doc(5000);
        let cfg = Config { window: 50, ..Config::default() };
        let mut view = view_at(&l, 10, 0, false);
        view.thumbs = Some((3000, 3006));
        let p = Planner::new(&l, view, &cfg);
        // Sharp for what the reader sees comes first, then the thumbnails before previews further out
        let plan = p.plan(64, none, |_| true);
        let first_thumb = plan.iter().position(|k| k.page() >= 3000).expect("thumbnails asked for");
        let last_sharp = plan.iter().rposition(|k| k.tier() == Tier::Sharp && (10..=11).contains(&k.page())).unwrap();
        assert!(last_sharp < first_thumb, "{plan:?}");
        assert_eq!((3000..3006).filter(|&t| plan.contains(&p.preview_key(t))).count(), 6);
        let far = plan.iter().rposition(|k| k.tier() == Tier::Preview && k.page() < 3000 && k.page() > 40);
        assert!(far.is_none_or(|f| f > first_thumb));
        assert!(p.wants(&p.preview_key(3003)) && p.keeps_preview(3005));
        assert!(!p.wants(&p.preview_key(3006)) && !p.keeps_preview(2000));
        // Closed, they are not wanted
        let p = Planner::new(&l, view_at(&l, 10, 0, false), &cfg);
        assert!(!p.wants(&p.preview_key(3003)));
    }
}
