//! M2's edits (docs/EDITING.md): words marked on a text selection (highlight, underline,
//! strike-out), freehand ink, shapes (rectangle, oval, line, arrow) and notes. What each looks
//! like (paths in points from its box's top-left corner, y down, as `Stamp`s carry them) and the
//! geometry other readers need (`/QuadPoints`, `/InkList`). No GPUI, no pdfium.

use folio_engine::markup::{PathCmd, VPath};

/// What a mark on words is
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkKind {
    Highlight,
    Underline,
    Strike,
}

impl MarkKind {
    pub const ALL: [MarkKind; 3] = [MarkKind::Highlight, MarkKind::Underline, MarkKind::Strike];

    pub fn name(self) -> &'static str {
        match self {
            MarkKind::Highlight => "highlight",
            MarkKind::Underline => "underline",
            MarkKind::Strike => "strike",
        }
    }

    pub fn parse(s: &str) -> Option<MarkKind> {
        MarkKind::ALL.into_iter().find(|k| k.name() == s)
    }
}

/// What a shape is
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    Rect,
    Oval,
    Line,
    Arrow,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 4] = [ShapeKind::Rect, ShapeKind::Oval, ShapeKind::Line, ShapeKind::Arrow];

    pub fn name(self) -> &'static str {
        match self {
            ShapeKind::Rect => "rect",
            ShapeKind::Oval => "oval",
            ShapeKind::Line => "line",
            ShapeKind::Arrow => "arrow",
        }
    }

    pub fn parse(s: &str) -> Option<ShapeKind> {
        ShapeKind::ALL.into_iter().find(|k| k.name() == s)
    }

    /// Drawn between two points (else a box)
    pub fn is_line(self) -> bool {
        matches!(self, ShapeKind::Line | ShapeKind::Arrow)
    }
}

/// Colours words are marked in (0xRRGGBBAA, opaque; a highlight is drawn see-through):
/// yellow, green, blue, pink, red
pub const MARK_COLORS: [u32; 5] = [0xFFCC_00FF, 0x34C7_59FF, 0x3D8B_F2FF, 0xFF5F_A2FF, 0xE535_2BFF];
pub const MARK_COLOR_NAMES: [&str; 5] = ["Yellow", "Green", "Blue", "Pink", "Red"];
/// A highlight's opacity: the words under it still read, in every reader (see DECISIONS.md)
pub const HIGHLIGHT_ALPHA: u32 = 0x66;
/// Pen and shape line widths on offer, points
pub const WIDTHS: [f32; 3] = [1., 2., 4.];
pub const DEFAULT_WIDTH: f32 = 2.;
/// A note's icon, points square
pub const NOTE_SIZE: f32 = 20.;
/// Note colours: as the marks'
pub const NOTE_COLORS: [u32; 5] = MARK_COLORS;

/// A highlight's colour as drawn
pub fn highlight_color(c: u32) -> u32 {
    (c & 0xFFFF_FF00) | HIGHLIGHT_ALPHA
}

/// A mark's look over its lines' boxes (`quads`, fractions of the page) inside `rect`
pub fn mark_paths(kind: MarkKind, color: u32, quads: &[[f32; 4]], rect: [f32; 4], page_pt: (f32, f32)) -> Vec<VPath> {
    let mut cmds = Vec::new();
    for q in quads {
        let (x0, y0) = ((q[0] - rect[0]) * page_pt.0, (q[1] - rect[1]) * page_pt.1);
        let (x1, y1) = ((q[2] - rect[0]) * page_pt.0, (q[3] - rect[1]) * page_pt.1);
        let h = y1 - y0;
        // A line's box runs from its descent to its ascent: an underline sits just under the
        // letters, a strike-out through the middle of the small letters
        let t = (h * 0.07).clamp(0.5, 3.);
        let (a, b) = match kind {
            MarkKind::Highlight => (y0, y1),
            MarkKind::Underline => (y0 + h * 0.86 - t / 2., y0 + h * 0.86 + t / 2.),
            MarkKind::Strike => (y0 + h * 0.56 - t / 2., y0 + h * 0.56 + t / 2.),
        };
        cmds.extend([PathCmd::Move(x0, a), PathCmd::Line(x1, a), PathCmd::Line(x1, b), PathCmd::Line(x0, b), PathCmd::Close]);
    }
    let fill = if kind == MarkKind::Highlight { highlight_color(color) } else { color | 0xFF };
    vec![VPath { cmds, fill: Some(fill), stroke: None }]
}

/// Freehand ink: strokes in points from its box's corner at its natural size `w` x `h`, drawn
/// `width` thick (in those points); placed, it's scaled to its box (proportions kept)
#[derive(Clone, Debug, PartialEq)]
pub struct InkArt {
    pub w: f32,
    pub h: f32,
    pub strokes: Vec<Vec<(f32, f32)>>,
    pub color: u32,
    pub width: f32,
}

impl InkArt {
    /// Strokes in page points: the art, and where its box's top-left is (page points)
    pub fn new(strokes: &[Vec<(f32, f32)>], color: u32, width: f32) -> Option<(InkArt, (f32, f32))> {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in strokes.iter().flatten() {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        if x0 > x1 {
            return None;
        }
        // Room for the stroke's own width all round
        let m = width.max(1.);
        let strokes: Vec<Vec<(f32, f32)>> = strokes.iter().filter(|s| !s.is_empty()).map(|s| thin(s).into_iter().map(|(x, y)| (x - x0 + m, y - y0 + m)).collect()).collect();
        Some((InkArt { w: x1 - x0 + 2. * m, h: y1 - y0 + 2. * m, strokes, color, width }, (x0 - m, y0 - m)))
    }

    /// Its strokes in page points, placed with its top-left at `at` and scaled by `k`
    pub fn page_strokes(&self, at: (f32, f32), k: f32) -> Vec<Vec<(f32, f32)>> {
        self.strokes.iter().map(|s| s.iter().map(|&(x, y)| (at.0 + x * k, at.1 + y * k)).collect()).collect()
    }

    /// Its look `k` times its natural size, and the points for `/InkList`
    pub fn look(&self, k: f32) -> (Vec<VPath>, Vec<Vec<(f32, f32)>>) {
        let mut cmds = Vec::new();
        let mut lists = Vec::new();
        for s in &self.strokes {
            let pts: Vec<(f32, f32)> = s.iter().map(|&(x, y)| (x * k, y * k)).collect();
            crate::markup::smooth(&pts, &mut cmds);
            lists.push(pts);
        }
        (vec![VPath { cmds, fill: None, stroke: Some((self.color | 0xFF, self.width * k)) }], lists)
    }
}

/// A stroke's points without the jitter of points closer than a third of a point
fn thin(s: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(s.len());
    for &p in s {
        if out.last().is_none_or(|l| (l.0 - p.0).hypot(l.1 - p.1) > 0.33) {
            out.push(p);
        }
    }
    if out.len() == 1 && s.len() > 1 {
        out.push(*s.last().unwrap());
    }
    out
}

/// An arrowhead's length for a line `width` thick, points
pub fn head_len(width: f32) -> f32 {
    6. + 3. * width
}

/// The two ends of an arrowhead's wings at `b`, for a line from `a`
pub fn wings(a: (f32, f32), b: (f32, f32), width: f32) -> [(f32, f32); 2] {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy).max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let l = head_len(width).min(len * 0.6).max(2.);
    let (c, s) = (28f32.to_radians().cos(), 28f32.to_radians().sin());
    // The direction back along the line, turned either way
    let back = (-ux, -uy);
    let w1 = (back.0 * c - back.1 * s, back.0 * s + back.1 * c);
    let w2 = (back.0 * c + back.1 * s, -back.0 * s + back.1 * c);
    [(b.0 + w1.0 * l, b.1 + w1.1 * l), (b.0 + w2.0 * l, b.1 + w2.1 * l)]
}

/// How far around its two ends a line's box reaches, points
pub fn line_pad(kind: ShapeKind, width: f32) -> f32 {
    width + 2. + if kind == ShapeKind::Arrow { head_len(width) } else { 0. }
}

/// A light tint of a colour (a filled shape's inside): opaque, mostly paper
pub fn tint(c: u32) -> u32 {
    let mix = |v: u32| (v * 30 + 255 * 70) / 100;
    (mix(c >> 24) << 24) | (mix((c >> 16) & 0xff) << 16) | (mix((c >> 8) & 0xff) << 8) | 0xFF
}

/// A shape's look in a box `w` x `h` points (`ends`: a line's two ends, points in the box);
/// and, for a line, its `/InkList` (the line, then the arrowhead)
pub fn shape_look(kind: ShapeKind, color: u32, width: f32, fill: bool, w: f32, h: f32, ends: [(f32, f32); 2]) -> (Vec<VPath>, Vec<Vec<(f32, f32)>>) {
    let color = color | 0xFF;
    let stroke = Some((color, width));
    let fill = fill.then(|| tint(color));
    // A box's border sits inside it, as other readers draw /Border
    let i = width / 2.;
    match kind {
        ShapeKind::Rect => {
            let cmds = vec![PathCmd::Move(i, i), PathCmd::Line(w - i, i), PathCmd::Line(w - i, h - i), PathCmd::Line(i, h - i), PathCmd::Close];
            (vec![VPath { cmds, fill, stroke }], Vec::new())
        }
        ShapeKind::Oval => (vec![VPath { cmds: ellipse(w / 2., h / 2., (w / 2. - i).max(0.5), (h / 2. - i).max(0.5)), fill, stroke }], Vec::new()),
        ShapeKind::Line | ShapeKind::Arrow => {
            let [a, b] = ends;
            let mut cmds = vec![PathCmd::Move(a.0, a.1), PathCmd::Line(b.0, b.1)];
            let mut lists = vec![vec![a, b]];
            if kind == ShapeKind::Arrow {
                let [w1, w2] = wings(a, b, width);
                cmds.extend([PathCmd::Move(w1.0, w1.1), PathCmd::Line(b.0, b.1), PathCmd::Line(w2.0, w2.1)]);
                lists.push(vec![w1, b, w2]);
            }
            (vec![VPath { cmds, fill: None, stroke }], lists)
        }
    }
}

/// An ellipse centred on (cx, cy) as four Béziers
pub fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<PathCmd> {
    const K: f32 = 0.552_284_8;
    let (kx, ky) = (rx * K, ry * K);
    vec![
        PathCmd::Move(cx + rx, cy),
        PathCmd::Cubic(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry),
        PathCmd::Cubic(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
        PathCmd::Cubic(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry),
        PathCmd::Cubic(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy),
        PathCmd::Close,
    ]
}

/// The darker shade a note's outline and lines are drawn in
fn shade(c: u32) -> u32 {
    let d = |v: u32| v * 55 / 100;
    (d(c >> 24) << 24) | (d((c >> 16) & 0xff) << 16) | (d((c >> 8) & 0xff) << 8) | 0xFF
}

/// A note's icon in a box `s` points square: a sticky note with lines of writing
pub fn note_look(color: u32, s: f32) -> Vec<VPath> {
    let u = s / 20.;
    let (x0, y0, x1, y1, r) = (2. * u, 2.5 * u, 18. * u, 17.5 * u, 2. * u);
    let k = r * 0.45;
    let body = vec![
        PathCmd::Move(x0 + r, y0),
        PathCmd::Line(x1 - r, y0),
        PathCmd::Cubic(x1 - k, y0, x1, y0 + k, x1, y0 + r),
        PathCmd::Line(x1, y1 - r),
        PathCmd::Cubic(x1, y1 - k, x1 - k, y1, x1 - r, y1),
        PathCmd::Line(x0 + r, y1),
        PathCmd::Cubic(x0 + k, y1, x0, y1 - k, x0, y1 - r),
        PathCmd::Line(x0, y0 + r),
        PathCmd::Cubic(x0, y0 + k, x0 + k, y0, x0 + r, y0),
        PathCmd::Close,
    ];
    let mut lines = Vec::new();
    for (i, w) in [11., 11., 7.].iter().enumerate() {
        let y = (6.5 + 3. * i as f32) * u;
        lines.extend([PathCmd::Move(5. * u, y), PathCmd::Line((5. + w) * u, y)]);
    }
    vec![VPath { cmds: body, fill: Some(color | 0xFF), stroke: Some((shade(color), 0.8 * u)) }, VPath { cmds: lines, fill: None, stroke: Some((shade(color), 1.1 * u)) }]
}

/// The distance from `p` to the segment `a`–`b`
pub fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0. { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0., 1.) } else { 0. };
    (p.0 - (a.0 + t * dx)).hypot(p.1 - (a.1 + t * dy))
}

/// The distance from `p` to a polyline
pub fn poly_dist(p: (f32, f32), pts: &[(f32, f32)]) -> f32 {
    match pts {
        [] => f32::MAX,
        [a] => (p.0 - a.0).hypot(p.1 - a.1),
        _ => pts.windows(2).map(|w| seg_dist(p, w[0], w[1])).fold(f32::MAX, f32::min),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(paths: &[VPath]) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in paths {
            for c in &p.cmds {
                let pts: Vec<(f32, f32)> = match *c {
                    PathCmd::Move(x, y) | PathCmd::Line(x, y) => vec![(x, y)],
                    PathCmd::Cubic(a, b, c, d, e, f) => vec![(a, b), (c, d), (e, f)],
                    PathCmd::Close => vec![],
                };
                for (x, y) in pts {
                    b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                }
            }
        }
        b
    }

    #[test]
    fn marks_sit_where_their_kind_goes() {
        let page = (612., 792.);
        let q = [0.1, 0.1, 0.5, 0.12];
        let h = 0.02 * 792.;
        let hl = mark_paths(MarkKind::Highlight, MARK_COLORS[0], &[q], q, page);
        let b = bounds(&hl);
        assert!((b[1] - 0.).abs() < 1e-3 && (b[3] - h).abs() < 1e-3, "a highlight fills the line");
        assert_eq!(hl[0].fill, Some(0xFFCC_0066), "see-through");
        let ul = bounds(&mark_paths(MarkKind::Underline, MARK_COLORS[4], &[q], q, page));
        assert!(ul[1] > h * 0.75 && ul[3] < h, "an underline at the bottom: {ul:?}");
        let st = bounds(&mark_paths(MarkKind::Strike, MARK_COLORS[4], &[q], q, page));
        assert!(st[1] > h * 0.4 && st[3] < h * 0.7, "a strike through the middle: {st:?}");
        assert_eq!(mark_paths(MarkKind::Strike, 0xE535_2B00, &[q], q, page)[0].fill, Some(0xE535_2BFF), "opaque");
        // Two lines: two boxes, each at its own place in the mark's box
        let q2 = [0.1, 0.13, 0.3, 0.15];
        let r = [0.1, 0.1, 0.5, 0.15];
        let two = mark_paths(MarkKind::Highlight, MARK_COLORS[0], &[q, q2], r, page);
        assert_eq!(two[0].cmds.len(), 10);
        let b = bounds(&two);
        assert!((b[3] - 0.05 * 792.).abs() < 1e-2 && (b[2] - 0.4 * 612.).abs() < 1e-2);
    }

    #[test]
    fn ink_is_placed_at_its_strokes_and_scales() {
        let strokes = vec![vec![(100., 200.), (100.1, 200.), (150., 260.)], vec![(160., 210.)]];
        let (art, at) = InkArt::new(&strokes, MARK_COLORS[2], 2.).unwrap();
        assert_eq!(at, (98., 198.));
        assert!((art.w - 64.).abs() < 1e-3 && (art.h - 64.).abs() < 1e-3);
        assert_eq!(art.strokes[0].len(), 2, "jitter thinned");
        let back = art.page_strokes(at, 1.);
        assert!((back[0][1].0 - 150.).abs() < 1e-3 && (back[1][0].1 - 210.).abs() < 1e-3);
        let (paths, lists) = art.look(2.);
        assert_eq!(paths[0].stroke, Some((MARK_COLORS[2], 4.)), "width scales with it");
        assert!((lists[0][1].0 - 2. * art.strokes[0][1].0).abs() < 1e-3);
        assert!(InkArt::new(&[vec![]], 0, 1.).is_none());
    }

    #[test]
    fn shapes_keep_their_border_inside_and_arrows_point() {
        let (p, l) = shape_look(ShapeKind::Rect, 0x1F4F_C8FF, 4., true, 100., 50., [(0., 0.); 2]);
        assert_eq!(bounds(&p), [2., 2., 98., 48.]);
        assert_eq!(p[0].fill, Some(tint(0x1F4F_C8FF)));
        assert!(l.is_empty());
        let (o, _) = shape_look(ShapeKind::Oval, 0xFF, 2., false, 100., 50., [(0., 0.); 2]);
        let b = bounds(&o);
        assert!(b[0] >= 0.99 && b[2] <= 99.01 && o[0].fill.is_none());
        let (a, lists) = shape_look(ShapeKind::Arrow, 0xFF, 2., false, 120., 40., [(10., 20.), (110., 20.)]);
        assert_eq!(lists.len(), 2);
        // The wings go back from the tip, one either side
        let [w1, w2] = [lists[1][0], lists[1][2]];
        assert!(w1.0 < 110. && w2.0 < 110. && (w1.1 - 20.) * (w2.1 - 20.) < 0.);
        assert!((110. - w1.0 - head_len(2.) * 28f32.to_radians().cos()).abs() < 1e-3);
        assert_eq!(a[0].cmds.len(), 5);
        let (l, lists) = shape_look(ShapeKind::Line, 0xFF, 2., true, 120., 40., [(10., 20.), (110., 20.)]);
        assert_eq!(lists.len(), 1);
        assert!(l[0].fill.is_none(), "a line is never filled");
    }

    #[test]
    fn notes_fit_their_icon() {
        let n = note_look(NOTE_COLORS[0], NOTE_SIZE);
        let b = bounds(&n);
        assert!(b[0] > 0. && b[1] > 0. && b[2] < NOTE_SIZE && b[3] < NOTE_SIZE);
        assert_eq!(n[0].fill, Some(NOTE_COLORS[0]));
    }

    #[test]
    fn distances() {
        assert!((seg_dist((5., 3.), (0., 0.), (10., 0.)) - 3.).abs() < 1e-6);
        assert!((seg_dist((13., 4.), (0., 0.), (10., 0.)) - 5.).abs() < 1e-6);
        assert!((poly_dist((10., 5.), &[(0., 0.), (10., 0.), (10., 10.)])).abs() < 1e-6);
        assert_eq!(poly_dist((0., 0.), &[]), f32::MAX);
        assert!((tint(0x0000_00FF) >> 24) > 170);
    }
}
