//! What the app asks the workers to put on a page when the reader marks it up (docs/EDITING.md),
//! and what a worker reads back from a file. The engine knows nothing of text boxes or
//! signatures: each edit reaches it as a [`Stamp`], pictures (vector paths, an image) to draw in
//! a rectangle of the page, with the strings to keep in the annotation. Folio's own data about
//! the edit (`meta`) is opaque here: the app wrote it and the app reads it back.

use std::sync::Arc;

/// Annotation names Folio gives its own edits (`/NM`); anything else on a page isn't Folio's
pub const NM_PREFIX: &str = "folio-";

/// One step of a path, in points from the stamp's top-left corner, y down (as on screen)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    Move(f32, f32),
    Line(f32, f32),
    /// Two control points, then the end
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// A path and how it's painted. Colours are 0xRRGGBBAA.
#[derive(Clone, Debug, PartialEq)]
pub struct VPath {
    pub cmds: Vec<PathCmd>,
    /// Filled (nonzero winding), in this colour
    pub fill: Option<u32>,
    /// Stroked with round caps and joins: colour, width in points
    pub stroke: Option<(u32, f32)>,
}

/// Straight RGBA pixels (not premultiplied), rows `w * 4` bytes apart
#[derive(Clone, Debug, PartialEq)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub px: Arc<Vec<u8>>,
}

impl Rgba {
    pub fn is_valid(&self) -> bool {
        self.w > 0 && self.h > 0 && self.px.len() == self.w as usize * self.h as usize * 4
    }
}

/// What kind of annotation an edit is written as. Its look is always `paths` (and `image`); the
/// kind says which standard annotation carries it, so other apps list and treat it as one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sub {
    /// Text boxes and signatures (M1)
    #[default]
    Stamp,
    Highlight,
    Underline,
    StrikeOut,
    /// Freehand drawing, and lines and arrows (pdfium can't make Line annotations)
    Ink,
    Square,
    Circle,
    /// A sticky note (a Text annotation): its words in `contents`
    Note,
}

const SUBS: [Sub; 8] = [Sub::Stamp, Sub::Highlight, Sub::Underline, Sub::StrikeOut, Sub::Ink, Sub::Square, Sub::Circle, Sub::Note];

impl Sub {
    /// pdfium's (and PDF's) annotation subtype number
    pub fn subtype(self) -> i32 {
        match self {
            Sub::Stamp => 13,
            Sub::Highlight => 9,
            Sub::Underline => 10,
            Sub::StrikeOut => 12,
            Sub::Ink => 15,
            Sub::Square => 5,
            Sub::Circle => 6,
            Sub::Note => 1,
        }
    }

    pub fn of_subtype(n: i32) -> Option<Sub> {
        SUBS.into_iter().find(|s| s.subtype() == n)
    }

    pub(crate) fn code(self) -> u8 {
        SUBS.iter().position(|s| *s == self).unwrap_or(0) as u8
    }

    pub(crate) fn from_code(c: u8) -> Option<Sub> {
        SUBS.get(usize::from(c)).copied()
    }

    /// pdfium draws these from page objects appended to the annotation; the others get an
    /// appearance stream written as content
    pub fn takes_objects(self) -> bool {
        matches!(self, Sub::Stamp | Sub::Ink)
    }
}

/// One edit as the workers draw and save it: an annotation over `rect` of kind `sub`, its
/// appearance made of `paths` and `image` (the image fills the rect)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stamp {
    /// The annotation's name (`/NM`), starting with [`NM_PREFIX`]
    pub nm: String,
    /// Fractions of the page as shown (its own rotation applied, top-left origin): x0, y0, x1, y1
    pub rect: [f32; 4],
    /// The annotation's `/Contents`: its words, for other apps' lists of comments
    pub contents: String,
    /// The app's own description of the edit (`/FolioEdit`), to edit it again later
    pub meta: String,
    pub paths: Vec<VPath>,
    pub image: Option<Rgba>,
    pub sub: Sub,
    /// Highlight, underline, strike-out: the lines' boxes (`/QuadPoints`), fractions of the page
    /// as shown, x0, y0, x1, y1
    pub quads: Vec<[f32; 4]>,
    /// Ink: the strokes' points (`/InkList`), points from the rect's top-left, y down
    pub ink: Vec<Vec<(f32, f32)>>,
    /// The annotation's colour (`/C`, its alpha `/CA`), 0xRRGGBBAA; 0: none
    pub color: u32,
    /// Square and circle: the inside's colour (`/IC`)
    pub fill: Option<u32>,
    /// The border's or stroke's width in points (`/Border`); 0: none
    pub width: f32,
}

/// Another app's annotation on a page, as the file has it: where it is in the page's list and
/// what it is, so it can be found again (and only it) to be hidden or removed
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnnotKey {
    /// Its index in the page's `/Annots` as the file has them
    pub index: u32,
    /// Its subtype (pdfium's number)
    pub subtype: i32,
    /// Its `/Rect` in the page's user space: left, bottom, right, top
    pub rect: [f32; 4],
}

impl AnnotKey {
    /// The same annotation: same kind, same place (to a hundredth of a point)
    pub fn matches(&self, subtype: i32, rect: [f32; 4]) -> bool {
        self.subtype == subtype && self.rect.iter().zip(rect).all(|(a, b)| (a - b).abs() < 0.01)
    }
}

/// A page's edits as the workers draw and save them: Folio's own (`stamps`, in place of what the
/// file has of Folio's there) and other apps' annotations taken off (`drop`)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageMarks {
    pub stamps: Vec<Stamp>,
    pub drop: Vec<AnnotKey>,
}

/// An annotation another app made (read back with Folio's own, so it can be selected and
/// removed): its key, and its words if it has any
#[derive(Clone, Debug, PartialEq)]
pub struct Theirs {
    pub key: AnnotKey,
    pub contents: String,
}

/// A page's Folio edits as a file holds them (read back by `ToWorker::Lift`), and other apps'
/// annotations of the kinds Folio makes (`theirs`)
#[derive(Clone, Debug, PartialEq)]
pub struct Lifted {
    pub nm: String,
    pub rect: [f32; 4],
    pub meta: String,
    /// The stamp's image at its own resolution, alpha kept
    pub image: Option<Rgba>,
    /// Not Folio's: another app's annotation
    pub theirs: Option<Theirs>,
}

/// Other apps' annotations Folio lists (and can remove): the kinds it makes, and their kin
/// (Text, FreeText, Line, Square, Circle, Polygon, PolyLine, Highlight, Underline, Squiggly,
/// StrikeOut, Stamp, Ink). Links, form fields, popups, files and the rest are never touched.
pub const THEIRS: [i32; 13] = [1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15];

/// How a save went wrong
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// The source couldn't be opened again
    Open,
    /// The document's permissions don't allow changes
    Forbidden,
    /// The output couldn't be written (disk full, permissions, …)
    Write,
    /// What was written didn't read back as it should
    Verify,
    /// The document is protected, and what would be written wouldn't be, or not the same way
    Protected,
    /// The document is signed, and can't be saved without breaking its signatures
    Signed,
    Other,
}

impl SaveError {
    pub(crate) fn code(self) -> u8 {
        match self {
            SaveError::Open => 1,
            SaveError::Forbidden => 2,
            SaveError::Write => 3,
            SaveError::Verify => 4,
            SaveError::Other => 5,
            SaveError::Protected => 6,
            SaveError::Signed => 7,
        }
    }

    pub(crate) fn from_code(c: u8) -> SaveError {
        match c {
            1 => SaveError::Open,
            2 => SaveError::Forbidden,
            3 => SaveError::Write,
            4 => SaveError::Verify,
            6 => SaveError::Protected,
            7 => SaveError::Signed,
            _ => SaveError::Other,
        }
    }
}

/// A finished save: whether it was written as an update to the file (the original bytes kept),
/// and how big the result is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saved {
    pub incremental: bool,
    pub bytes: u64,
}

/// A 2-D affine map: (x, y) → (a x + c y + e, b x + d y + f), as PDF writes matrices
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Affine {
    /// The map taking (0, 0), (1, 0), (0, 1) to `o`, `x` and `y`
    pub fn from_points(o: (f64, f64), x: (f64, f64), y: (f64, f64)) -> Affine {
        Affine { a: x.0 - o.0, b: x.1 - o.1, c: y.0 - o.0, d: y.1 - o.1, e: o.0, f: o.1 }
    }

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// First `self`, then `then`
    pub fn then(&self, then: &Affine) -> Affine {
        let (a, b, c, d) = (
            then.a * self.a + then.c * self.b,
            then.b * self.a + then.d * self.b,
            then.a * self.c + then.c * self.d,
            then.b * self.c + then.d * self.d,
        );
        let (e, f) = then.apply(self.e, self.f);
        Affine { a, b, c, d, e, f }
    }
}

/// Where a stamp's content goes in the page's own space (PDF user space): `to_user` maps the
/// page as shown, as fractions (top-left origin), to user space; `w` × `h` is the page as shown
/// in points. Content points are points from the rect's top-left, y down.
pub fn content_map(rect: [f32; 4], w: f32, h: f32, to_user: &Affine) -> Affine {
    let (w, h) = (f64::from(w.max(1e-3)), f64::from(h.max(1e-3)));
    // Content points → fractions of the page as shown
    let local = Affine { a: 1. / w, b: 0., c: 0., d: 1. / h, e: f64::from(rect[0]), f: f64::from(rect[1]) };
    local.then(to_user)
}

/// The rectangle's corners in user space, as a bounding box: left, bottom, right, top
pub fn user_rect(rect: [f32; 4], to_user: &Affine) -> [f64; 4] {
    let pts = [
        to_user.apply(f64::from(rect[0]), f64::from(rect[1])),
        to_user.apply(f64::from(rect[2]), f64::from(rect[1])),
        to_user.apply(f64::from(rect[0]), f64::from(rect[3])),
        to_user.apply(f64::from(rect[2]), f64::from(rect[3])),
    ];
    let (mut l, mut b, mut r, mut t) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y) in pts {
        l = l.min(x);
        r = r.max(x);
        b = b.min(y);
        t = t.max(y);
    }
    [l, b, r, t]
}

/// A box of the page as shown (fractions) as a quadrilateral in user space, in the order viewers
/// read `/QuadPoints`: top-left, top-right, bottom-left, bottom-right as the reader sees them
/// (so an underline goes under the words on a turned page too)
pub fn quad(r: [f32; 4], to_user: &Affine) -> [f32; 8] {
    let p = |x: f32, y: f32| to_user.apply(f64::from(x), f64::from(y));
    let (a, b, c, d) = (p(r[0], r[1]), p(r[2], r[1]), p(r[0], r[3]), p(r[2], r[3]));
    [a.0 as f32, a.1 as f32, b.0 as f32, b.1 as f32, c.0 as f32, c.1 as f32, d.0 as f32, d.1 as f32]
}

/// A number for a content stream: at most 3 decimals, no exponent, no "-0"
fn num(s: &mut String, v: f64) {
    use std::fmt::Write;
    let r = (v * 1000.).round() / 1000.;
    let r = if r == 0. || !r.is_finite() { 0. } else { r };
    let _ = write!(s, "{r} ");
}

/// An appearance stream's content drawing `paths` (content points, mapped by `map` into user
/// space, where the appearance's form lives: pdfium gives it the annotation's rect as its box
/// and no matrix). Colours' alpha is left to the annotation's `/CA`, set in the graphics state
/// named `GS` (`gs`: pdfium adds it when `/CA` is under 1).
pub fn appearance(paths: &[VPath], map: &Affine, gs: bool) -> String {
    let mut s = String::new();
    if gs {
        s.push_str("/GS gs\n");
    }
    let rgb = |s: &mut String, c: u32| {
        for k in [24, 16, 8] {
            num(s, f64::from((c >> k) & 0xff) / 255.);
        }
    };
    for p in paths {
        if p.cmds.is_empty() || (p.fill.is_none() && p.stroke.is_none()) {
            continue;
        }
        s.push_str("q ");
        if let Some(c) = p.fill {
            rgb(&mut s, c);
            s.push_str("rg ");
        }
        if let Some((c, w)) = p.stroke {
            rgb(&mut s, c);
            s.push_str("RG ");
            // Lengths are kept by the map (a turn at most)
            num(&mut s, f64::from(w));
            s.push_str("w 1 J 1 j ");
        }
        let pt = |s: &mut String, x: f32, y: f32| {
            let (x, y) = map.apply(f64::from(x), f64::from(y));
            num(s, x);
            num(s, y);
        };
        for c in &p.cmds {
            match *c {
                PathCmd::Move(x, y) => {
                    pt(&mut s, x, y);
                    s.push_str("m ");
                }
                PathCmd::Line(x, y) => {
                    pt(&mut s, x, y);
                    s.push_str("l ");
                }
                PathCmd::Cubic(a, b, c, d, e, f) => {
                    pt(&mut s, a, b);
                    pt(&mut s, c, d);
                    pt(&mut s, e, f);
                    s.push_str("c ");
                }
                PathCmd::Close => s.push_str("h "),
            }
        }
        s.push_str(match (p.fill.is_some(), p.stroke.is_some()) {
            (true, true) => "B",
            (true, false) => "f",
            _ => "S",
        });
        s.push_str(" Q\n");
    }
    s
}

/// Straight RGBA to BGRA (pdfium's order), in place
pub fn swap_rb(px: &mut [u8]) {
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn an_affine_from_three_points_maps_them_and_composes_in_order() {
        let m = Affine::from_points((10., 20.), (30., 20.), (10., 60.));
        assert!(close(m.apply(0., 0.), (10., 20.)));
        assert!(close(m.apply(1., 0.), (30., 20.)));
        assert!(close(m.apply(0., 1.), (10., 60.)));
        assert!(close(m.apply(0.5, 0.5), (20., 40.)));
        let shift = Affine { a: 1., b: 0., c: 0., d: 1., e: 5., f: -5. };
        let both = m.then(&shift);
        assert!(close(both.apply(1., 1.), (35., 55.)));
    }

    /// An upright letter page: fractions (top-left origin) to user space (bottom-left origin)
    fn letter() -> Affine {
        Affine::from_points((0., 792.), (612., 792.), (0., 0.))
    }

    #[test]
    fn content_lands_in_the_rect_with_y_turned_over() {
        let to_user = letter();
        // A rect from (0.1, 0.1) to (0.5, 0.2) of the page
        let rect = [0.1, 0.1, 0.5, 0.2];
        let m = content_map(rect, 612., 792., &to_user);
        let tl = m.apply(0., 0.);
        assert!((tl.0 - 61.2).abs() < 1e-3 && (tl.1 - (792. - 79.2)).abs() < 1e-3, "{tl:?}");
        // 10 points right and down from the corner: 10 points right and down on the page
        let p = m.apply(10., 10.);
        assert!((p.0 - 71.2).abs() < 1e-3 && (p.1 - (792. - 89.2)).abs() < 1e-3, "{p:?}");
        let r = user_rect(rect, &to_user);
        assert!((r[0] - 61.2).abs() < 1e-3 && (r[2] - 306.).abs() < 1e-3);
        assert!((r[1] - (792. - 158.4)).abs() < 1e-3 && (r[3] - (792. - 79.2)).abs() < 1e-3);
    }

    #[test]
    fn quads_read_as_the_reader_sees_the_box() {
        // Upright: top-left, top-right, bottom-left, bottom-right in user space (y up)
        let q = quad([0.1, 0.1, 0.5, 0.2], &letter());
        let want = [61.2, 712.8, 306., 712.8, 61.2, 633.6, 306., 633.6];
        assert!(q.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-2), "{q:?}");
        // A page turned a quarter (as shown is the user space turned): the reader's top-left
        // is still first
        let turned = Affine::from_points((0., 0.), (0., 612.), (792., 0.));
        let q = quad([0., 0., 1., 0.1], &turned);
        assert!((q[0] - 0.).abs() < 1e-3 && (q[1] - 0.).abs() < 1e-3 && (q[3] - 612.).abs() < 1e-3, "{q:?}");
    }

    #[test]
    fn appearances_are_content_in_user_space() {
        let m = content_map([0.1, 0.1, 0.5, 0.2], 612., 792., &letter());
        let p = VPath { cmds: vec![PathCmd::Move(0., 0.), PathCmd::Line(10., 0.), PathCmd::Close], fill: Some(0xFF00_0080), stroke: None };
        let s = appearance(std::slice::from_ref(&p), &m, true);
        assert_eq!(s, "/GS gs\nq 1 0 0 rg 61.2 712.8 m 71.2 712.8 l h f Q\n");
        let st = VPath { stroke: Some((0x0000_FFFF, 2.5)), fill: None, ..p.clone() };
        let s = appearance(&[st], &m, false);
        assert!(s.starts_with("q 0 0 1 RG 2.5 w 1 J 1 j ") && s.ends_with("S Q\n"), "{s}");
        let both = VPath { stroke: Some((0, 1.)), ..p };
        assert!(appearance(&[both], &m, false).ends_with("B Q\n"));
        // Nothing to paint: nothing written
        assert_eq!(appearance(&[VPath { cmds: vec![], fill: Some(0), stroke: None }], &m, false), "");
    }

    #[test]
    fn kinds_round_trip_their_codes() {
        for c in 0..8 {
            let s = Sub::from_code(c).unwrap();
            assert_eq!(s.code(), c);
            assert_eq!(Sub::of_subtype(s.subtype()), Some(s));
        }
        assert_eq!(Sub::from_code(8), None);
        assert_eq!(Sub::of_subtype(2), None, "links aren't edits");
        let k = AnnotKey { index: 3, subtype: 9, rect: [10., 20., 30., 40.] };
        assert!(k.matches(9, [10.001, 20., 30., 40.]) && !k.matches(10, k.rect) && !k.matches(9, [11., 20., 30., 40.]));
    }

    #[test]
    fn rgba_swaps_to_bgra_and_back() {
        let mut px = vec![1, 2, 3, 4, 5, 6, 7, 8];
        swap_rb(&mut px);
        assert_eq!(px, vec![3, 2, 1, 4, 7, 6, 5, 8]);
        swap_rb(&mut px);
        assert_eq!(px, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(Rgba { w: 1, h: 2, px: Arc::new(px) }.is_valid());
    }
}
