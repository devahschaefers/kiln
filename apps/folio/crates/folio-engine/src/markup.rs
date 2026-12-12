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

/// One edit as the workers draw and save it: a Stamp annotation over `rect`, its appearance
/// made of `paths` and `image` (the image fills the rect)
#[derive(Clone, Debug, PartialEq)]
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
}

/// A page's Folio edits as a file holds them (read back by `ToWorker::Lift`)
#[derive(Clone, Debug, PartialEq)]
pub struct Lifted {
    pub nm: String,
    pub rect: [f32; 4],
    pub meta: String,
    /// The stamp's image at its own resolution, alpha kept
    pub image: Option<Rgba>,
}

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
        }
    }

    pub(crate) fn from_code(c: u8) -> SaveError {
        match c {
            1 => SaveError::Open,
            2 => SaveError::Forbidden,
            3 => SaveError::Write,
            4 => SaveError::Verify,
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
    fn rgba_swaps_to_bgra_and_back() {
        let mut px = vec![1, 2, 3, 4, 5, 6, 7, 8];
        swap_rb(&mut px);
        assert_eq!(px, vec![3, 2, 1, 4, 7, 6, 5, 8]);
        swap_rb(&mut px);
        assert_eq!(px, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(Rgba { w: 1, h: 2, px: Arc::new(px) }.is_valid());
    }
}
