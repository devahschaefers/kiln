//! The reader's edits to a document (docs/EDITING.md): text boxes and signatures, each page's
//! list of them, and undo. No GPUI here: the app draws and drives these, the workers get each
//! changed page as [`Stamp`]s.
//!
//! Positions are fractions of the page as shown (its own rotation applied, top-left origin), so
//! zoom never touches the model. Sizes in points are the page's points.

use folio_engine::markup::{Lifted, PathCmd, Rgba, Stamp, VPath, NM_PREFIX};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

/// Text sizes on offer, points
pub const TEXT_SIZES: [f32; 5] = [9., 11., 14., 18., 24.];
pub const DEFAULT_SIZE: f32 = 11.;
/// Ink colours on offer (0xRRGGBBAA): near-black, blue, red, green, grey
pub const COLORS: [u32; 5] = [0x1A1A_1AFF, 0x1F4F_C8FF, 0xC02A_22FF, 0x1F7A_3AFF, 0x6E6E_6EFF];
/// What a signature can be inked in
pub const SIGN_COLORS: [u32; 2] = [0x1A1A_1AFF, 0x1F3F_A8FF];
/// A text box's line height, in ems
pub const LINE: f32 = 1.25;
/// Room around a text box's words, in ems
pub const PAD: f32 = 0.2;
/// Smallest and largest text a box can be scaled to, points
pub const MIN_SIZE: f32 = 4.;
pub const MAX_SIZE: f32 = 144.;
/// A signature's height when first placed, points
pub const SIGN_HEIGHT: f32 = 40.;
/// Most pixels an imported signature keeps along its longer side
const IMAGE_MAX: u32 = 1200;
/// Version of the saved description
const META_V: i64 = 1;

// --- fonts ------------------------------------------------------------------------------------

static INTER: &[u8] = include_bytes!("../../folio/assets/fonts/Inter-Regular.ttf");
static SCRIPT: &[u8] = include_bytes!("../fonts/DancingScript.ttf");

/// The face text boxes are written in (the app's own Inter, so editing looks as saved)
pub fn text_face() -> &'static ttf_parser::Face<'static> {
    static F: OnceLock<ttf_parser::Face<'static>> = OnceLock::new();
    F.get_or_init(|| ttf_parser::Face::parse(INTER, 0).expect("Inter ships with Folio"))
}

/// The face typed signatures are drawn in (Dancing Script, SIL Open Font License)
pub fn script_face() -> &'static ttf_parser::Face<'static> {
    static F: OnceLock<ttf_parser::Face<'static>> = OnceLock::new();
    F.get_or_init(|| ttf_parser::Face::parse(SCRIPT, 0).expect("Dancing Script ships with Folio"))
}

/// The script font's bytes (the app registers it to draw the name as it's typed)
pub fn script_font_bytes() -> &'static [u8] {
    SCRIPT
}

/// Glyph outlines into path commands: font units scaled by `s`, y turned down, from (x, y)
struct Pen<'a> {
    out: &'a mut Vec<PathCmd>,
    x: f32,
    y: f32,
    s: f32,
    at: (f32, f32),
}

impl Pen<'_> {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.s, self.y - y * self.s)
    }
}

impl ttf_parser::OutlineBuilder for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.out.push(PathCmd::Move(p.0, p.1));
        self.at = p;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.out.push(PathCmd::Line(p.0, p.1));
        self.at = p;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        // A quadratic as the cubic it equals
        let (q, p) = (self.p(x1, y1), self.p(x, y));
        let c1 = (self.at.0 + (q.0 - self.at.0) * 2. / 3., self.at.1 + (q.1 - self.at.1) * 2. / 3.);
        let c2 = (p.0 + (q.0 - p.0) * 2. / 3., p.1 + (q.1 - p.1) * 2. / 3.);
        self.out.push(PathCmd::Cubic(c1.0, c1.1, c2.0, c2.1, p.0, p.1));
        self.at = p;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, p) = (self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        self.out.push(PathCmd::Cubic(a.0, a.1, b.0, b.1, p.0, p.1));
        self.at = p;
    }
    fn close(&mut self) {
        self.out.push(PathCmd::Close);
    }
}

fn glyph(face: &ttf_parser::Face, c: char) -> ttf_parser::GlyphId {
    face.glyph_index(c).or_else(|| face.glyph_index('?')).unwrap_or_default()
}

/// How far a line of text advances at `size` points (no kerning: as the outlines are drawn)
pub fn line_width(face: &ttf_parser::Face, line: &str, size: f32) -> f32 {
    let s = size / f32::from(face.units_per_em());
    line.chars().filter(|c| !c.is_control()).map(|c| f32::from(face.glyph_hor_advance(glyph(face, c)).unwrap_or(0)) * s).sum()
}

/// A text box laid out: its size in points and its words as one path, from its top-left
#[derive(Clone, Debug)]
pub struct TextLayout {
    pub w: f32,
    pub h: f32,
    pub path: Vec<PathCmd>,
}

/// A text box's size in points (what [`layout_text`] gives, without the outlines)
pub fn text_size(text: &str, size: f32) -> (f32, f32) {
    let face = text_face();
    let lines: Vec<&str> = text.split('\n').collect();
    let widest = lines.iter().map(|l| line_width(face, l, size)).fold(0f32, f32::max);
    let pad = PAD * size;
    // An empty box keeps room for a caret and a letter or two
    (widest.max(size * 0.6) + 2. * pad, lines.len() as f32 * LINE * size + 2. * pad)
}

/// A text box's words as outlines. Lines are as typed (no wrapping); each sits in a line box
/// `LINE` ems tall with the font's ascent and descent centred in it, as the app's editor sets it.
pub fn layout_text(text: &str, size: f32) -> TextLayout {
    let face = text_face();
    let s = size / f32::from(face.units_per_em());
    let (w, h) = text_size(text, size);
    let pad = PAD * size;
    let (asc, desc) = (f32::from(face.ascender()) * s, -f32::from(face.descender()) * s);
    let lead = (LINE * size - asc - desc) / 2.;
    let mut path = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let base = pad + i as f32 * LINE * size + lead + asc;
        let mut x = pad;
        for c in line.chars().filter(|c| !c.is_control()) {
            let g = glyph(face, c);
            let mut pen = Pen { out: &mut path, x, y: base, s, at: (x, base) };
            face.outline_glyph(g, &mut pen);
            x += f32::from(face.glyph_hor_advance(g).unwrap_or(0)) * s;
        }
    }
    TextLayout { w, h, path }
}

// --- signatures --------------------------------------------------------------------------------

/// A signature's picture: paths and/or an image in a `w` x `h` box (points at its natural size).
/// Placed, it's scaled to its rectangle (its proportions kept).
#[derive(Clone, Debug, PartialEq)]
pub struct Art {
    pub w: f32,
    pub h: f32,
    pub paths: Vec<VPath>,
    pub image: Option<Rgba>,
}

impl Art {
    /// A name written in the script font
    pub fn typed(name: &str, color: u32) -> Option<Art> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let face = script_face();
        let size = 48.;
        let s = size / f32::from(face.units_per_em());
        let mut path = Vec::new();
        let (mut x, base) = (0f32, size);
        let mut bounds: Option<[f32; 4]> = None;
        for c in name.chars().filter(|c| !c.is_control()) {
            let g = glyph(face, c);
            let mut pen = Pen { out: &mut path, x, y: base, s, at: (x, base) };
            if let Some(r) = face.outline_glyph(g, &mut pen) {
                let b = [x + f32::from(r.x_min) * s, base - f32::from(r.y_max) * s, x + f32::from(r.x_max) * s, base - f32::from(r.y_min) * s];
                bounds = Some(bounds.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]));
            }
            x += f32::from(face.glyph_hor_advance(g).unwrap_or(0)) * s;
        }
        let b = bounds?;
        let m = size * 0.08;
        let path = translate(&path, m - b[0], m - b[1]);
        let paths = vec![VPath { cmds: path, fill: Some(color), stroke: None }];
        Some(Art { w: b[2] - b[0] + 2. * m, h: b[3] - b[1] + 2. * m, paths, image: None }.at_height(SIGN_HEIGHT))
    }

    /// Strokes drawn by hand (each a list of points, any unit, y down), smoothed, `width` thick
    /// in the same unit
    pub fn drawn(strokes: &[Vec<(f32, f32)>], color: u32, width: f32) -> Option<Art> {
        let pts = strokes.iter().flatten();
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in pts {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        if x0 > x1 {
            return None;
        }
        let m = width;
        let mut path = signature_path(strokes, color, width);
        path.cmds = translate(&path.cmds, m - x0, m - y0);
        let paths = vec![path];
        Some(Art { w: (x1 - x0) + 2. * m, h: (y1 - y0) + 2. * m, paths, image: None }.at_height(SIGN_HEIGHT))
    }

    /// A picture of a signature (a scan, a photo): paper made clear, cropped to the ink
    pub fn image(img: &Rgba) -> Option<Art> {
        let img = clear_paper(img)?;
        let h = SIGN_HEIGHT;
        Some(Art { w: h * img.w as f32 / img.h as f32, h, paths: Vec::new(), image: Some(img) })
    }

    /// The same art scaled to `h` points tall
    fn at_height(self, h: f32) -> Art {
        let k = h / self.h.max(1e-3);
        Art { w: self.w * k, h, paths: self.paths.iter().map(|p| scale_path(p, k)).collect(), image: self.image }
    }

    /// How the store keeps it: its description (as an edit's) and its picture as PNG
    pub fn to_saved(&self) -> (String, Option<Vec<u8>>) {
        (art_json(self).to_string(), self.image.as_ref().and_then(encode_png))
    }

    /// As the store kept it
    pub fn from_saved(meta: &str, png: Option<&[u8]>) -> Option<Art> {
        let v: Value = serde_json::from_str(meta).ok()?;
        match parse_art(&v, png.and_then(decode_png))? {
            Body::Sign(a) => Some(a),
            _ => None,
        }
    }

    /// The paths scaled by `k` (stroke widths too)
    pub fn scaled_paths(&self, k: f32) -> Vec<VPath> {
        self.paths.iter().map(|p| scale_path(p, k)).collect()
    }
}

fn translate(cmds: &[PathCmd], dx: f32, dy: f32) -> Vec<PathCmd> {
    cmds.iter()
        .map(|c| match *c {
            PathCmd::Move(x, y) => PathCmd::Move(x + dx, y + dy),
            PathCmd::Line(x, y) => PathCmd::Line(x + dx, y + dy),
            PathCmd::Cubic(a, b, c, d, e, f) => PathCmd::Cubic(a + dx, b + dy, c + dx, d + dy, e + dx, f + dy),
            PathCmd::Close => PathCmd::Close,
        })
        .collect()
}

fn scale_path(p: &VPath, k: f32) -> VPath {
    let cmds = p
        .cmds
        .iter()
        .map(|c| match *c {
            PathCmd::Move(x, y) => PathCmd::Move(x * k, y * k),
            PathCmd::Line(x, y) => PathCmd::Line(x * k, y * k),
            PathCmd::Cubic(a, b, c, d, e, f) => PathCmd::Cubic(a * k, b * k, c * k, d * k, e * k, f * k),
            PathCmd::Close => PathCmd::Close,
        })
        .collect();
    VPath { cmds, fill: p.fill, stroke: p.stroke.map(|(c, w)| (c, w * k)) }
}

/// The same ink in pad coordinates for the live preview and the saved signature.
pub fn signature_path(strokes: &[Vec<(f32, f32)>], color: u32, width: f32) -> VPath {
    let mut cmds = Vec::new();
    for stroke in strokes {
        smooth(stroke, &mut cmds);
    }
    VPath { cmds, fill: None, stroke: Some((color, width)) }
}

fn smooth(pts: &[(f32, f32)], out: &mut Vec<PathCmd>) {
    let Some(&first) = pts.first() else { return };
    // Sample by distance so slow drawing and repeated events don't weight the
    // corners of a stair-stepped pointer trace more heavily than the rest.
    const STEP: f32 = 5.;
    let mut p = vec![first];
    let mut next = STEP;
    for pair in pts.windows(2) {
        let ((x, y), (u, v)) = (pair[0], pair[1]);
        let (dx, dy) = (u - x, v - y);
        let len = dx.hypot(dy);
        while next <= len {
            let t = next / len;
            p.push((x + t * dx, y + t * dy));
            next += STEP;
        }
        next -= len;
    }
    let last = pts[pts.len() - 1];
    if p.len() > 1 && next > STEP / 2. {
        p.pop();
    }
    // A short pen flick can double back before the first regular sample.
    // Keep its tip so it doesn't collapse to a dot.
    if p.len() == 1 {
        let distance = |&(x, y): &(f32, f32)| (x - first.0).hypot(y - first.1);
        if let Some(&tip) = pts.iter().max_by(|a, b| distance(a).total_cmp(&distance(b))) {
            if distance(&tip) > distance(&last) {
                p.push(tip);
            }
        }
    }
    if p.last() != Some(&last) {
        p.push(last);
    }

    // Symmetric passes soften small steps without shifting the stroke
    // forward or pulling either end away from the pointer.
    let passes = (p.len() / 4).min(5);
    for _ in 0..passes {
        let mut prev = first;
        for i in 1..p.len() - 1 {
            let (x, y) = p[i];
            let (u, v) = p[i + 1];
            p[i] = ((prev.0 + 2. * x + u) / 4., (prev.1 + 2. * y + v) / 4.);
            prev = (x, y);
        }
    }

    // Interpolate the filtered points with Catmull–Rom cubics.
    out.push(PathCmd::Move(first.0, first.1));
    if p.len() == 1 {
        out.push(PathCmd::Line(first.0 + 0.01, first.1));
        return;
    }
    for i in 0..p.len() - 1 {
        let p0 = if i == 0 { p[0] } else { p[i - 1] };
        let (p1, p2) = (p[i], p[i + 1]);
        let p3 = if i + 2 < p.len() { p[i + 2] } else { p2 };
        let c1 = (p1.0 + (p2.0 - p0.0) / 6., p1.1 + (p2.1 - p0.1) / 6.);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6., p2.1 - (p3.1 - p1.1) / 6.);
        out.push(PathCmd::Cubic(c1.0, c1.1, c2.0, c2.1, p2.0, p2.1));
    }
}

/// An image with its paper made transparent: near-white clear, ink kept (its edges faded so
/// they stay smooth), cropped to the ink and at most [`IMAGE_MAX`] pixels along its longer side
pub fn clear_paper(img: &Rgba) -> Option<Rgba> {
    if !img.is_valid() {
        return None;
    }
    let (w, h) = (img.w as usize, img.h as usize);
    // The paper's lightness: most of a scan is paper, so a high percentile of lightness
    let mut hist = [0u32; 256];
    let light = |px: &[u8]| ((54 * u32::from(px[0]) + 183 * u32::from(px[1]) + 19 * u32::from(px[2]) + 128) >> 8) as usize;
    for px in img.px.as_chunks::<4>().0 {
        if px[3] > 0 {
            hist[light(px)] += 1;
        }
    }
    let total: u32 = hist.iter().sum();
    if total == 0 {
        return None;
    }
    let mut acc = 0;
    let mut paper = 255;
    for (l, n) in hist.iter().enumerate() {
        acc += n;
        if acc * 10 >= total * 7 {
            paper = l;
            break;
        }
    }
    // Clear at a little under the paper, opaque well below it
    let hi = (paper as f32 - 18.).max(80.);
    let lo = (hi - 90.).max(10.);
    let mut out = vec![0u8; w * h * 4];
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let px = &img.px[i..i + 4];
            let l = light(px) as f32;
            let a = (((hi - l) / (hi - lo)).clamp(0., 1.) * f32::from(px[3])) as u8;
            if a > 8 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            // Ink a little darker where it's faint, so a light pen still reads
            let k = |c: u8| (f32::from(c) * 0.85) as u8;
            out[i..i + 4].copy_from_slice(&[k(px[0]), k(px[1]), k(px[2]), a]);
        }
    }
    if x0 > x1 {
        return None;
    }
    let m = 2;
    let (x0, y0, x1, y1) = (x0.saturating_sub(m), y0.saturating_sub(m), (x1 + m).min(w - 1), (y1 + m).min(h - 1));
    let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
    let mut crop = Vec::with_capacity(cw * ch * 4);
    for y in y0..=y1 {
        crop.extend_from_slice(&out[(y * w + x0) * 4..(y * w + x1 + 1) * 4]);
    }
    Some(shrink(Rgba { w: cw as u32, h: ch as u32, px: Arc::new(crop) }, IMAGE_MAX))
}

/// At most `max` pixels along the longer side (box filter, alpha-weighted)
fn shrink(img: Rgba, max: u32) -> Rgba {
    let long = img.w.max(img.h);
    if long <= max {
        return img;
    }
    let (nw, nh) = ((img.w as u64 * max as u64 / long as u64).max(1) as u32, (img.h as u64 * max as u64 / long as u64).max(1) as u32);
    let mut px = vec![0u8; nw as usize * nh as usize * 4];
    for y in 0..nh {
        let (sy0, sy1) = (y * img.h / nh, ((y + 1) * img.h / nh).max(y * img.h / nh + 1));
        for x in 0..nw {
            let (sx0, sx1) = (x * img.w / nw, ((x + 1) * img.w / nw).max(x * img.w / nw + 1));
            let mut acc = [0u64; 4];
            let mut n = 0u64;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let i = ((sy * img.w + sx) * 4) as usize;
                    let a = u64::from(img.px[i + 3]);
                    for (c, v) in acc.iter_mut().zip(&img.px[i..i + 3]) {
                        *c += u64::from(*v) * a;
                    }
                    acc[3] += a;
                    n += 1;
                }
            }
            let o = ((y * nw + x) * 4) as usize;
            for (p, c) in px[o..o + 3].iter_mut().zip(acc) {
                *p = c.checked_div(acc[3]).unwrap_or(0) as u8;
            }
            px[o + 3] = (acc[3] / n.max(1)) as u8;
        }
    }
    Rgba { w: nw, h: nh, px: Arc::new(px) }
}

// --- items ------------------------------------------------------------------------------------

/// What an edit is
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Text { text: String, size: f32, color: u32 },
    Sign(Art),
    /// A Folio edit this version can't read (a later Folio's): kept as the file has it, and its
    /// page can't be edited
    Foreign,
}

/// One edit on a page
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub nm: String,
    pub page: u32,
    /// Fractions of the page as shown: x0, y0, x1, y1
    pub rect: [f32; 4],
    pub body: Body,
}

/// A fresh annotation name: "folio-" and 16 random hex digits
pub fn new_nm() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 8];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        b = (t ^ u64::from(std::process::id()).rotate_left(32)).to_le_bytes();
    }
    format!("{NM_PREFIX}{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

impl Item {
    /// A text box with its top-left at (x, y) on a page `page_pt` points in size
    pub fn text(page: u32, at: (f32, f32), text: &str, size: f32, color: u32, page_pt: (f32, f32)) -> Item {
        let mut it = Item { nm: new_nm(), page, rect: [at.0, at.1, at.0, at.1], body: Body::Text { text: text.into(), size, color } };
        it.fit(page_pt);
        it
    }

    /// A signature centred on (x, y), `h` points tall
    pub fn sign(page: u32, center: (f32, f32), art: Art, h: f32, page_pt: (f32, f32)) -> Item {
        let w = h * art.w / art.h.max(1e-3);
        let (fw, fh) = (w / page_pt.0.max(1.), h / page_pt.1.max(1.));
        let x0 = (center.0 - fw / 2.).clamp(0., (1. - fw).max(0.));
        let y0 = (center.1 - fh / 2.).clamp(0., (1. - fh).max(0.));
        Item { nm: new_nm(), page, rect: [x0, y0, x0 + fw, y0 + fh], body: Body::Sign(art) }
    }

    pub fn is_text(&self) -> bool {
        matches!(self.body, Body::Text { .. })
    }

    /// A text box's rectangle made to fit its words again (top-left kept)
    pub fn fit(&mut self, page_pt: (f32, f32)) {
        if let Body::Text { text, size, .. } = &self.body {
            let (w, h) = text_size(text, *size);
            self.rect[2] = self.rect[0] + w / page_pt.0.max(1.);
            self.rect[3] = self.rect[1] + h / page_pt.1.max(1.);
        }
    }

    /// Moved by (dx, dy) of the page, kept on it
    pub fn moved(&self, dx: f32, dy: f32) -> Item {
        let (w, h) = (self.rect[2] - self.rect[0], self.rect[3] - self.rect[1]);
        let x0 = (self.rect[0] + dx).clamp(-w * 0.5, 1. - w * 0.5);
        let y0 = (self.rect[1] + dy).clamp(-h * 0.5, 1. - h * 0.5);
        Item { rect: [x0, y0, x0 + w, y0 + h], ..self.clone() }
    }

    /// Scaled by `k` around its top-left corner (text: its size; signature: its box, proportions
    /// kept), within limits
    pub fn scaled(&self, k: f32, page_pt: (f32, f32)) -> Item {
        let mut it = self.clone();
        match &mut it.body {
            Body::Text { size, .. } => {
                *size = (*size * k).clamp(MIN_SIZE, MAX_SIZE);
                it.fit(page_pt);
            }
            Body::Sign(_) => {
                let (w, h) = (self.rect[2] - self.rect[0], self.rect[3] - self.rect[1]);
                let hp = h * page_pt.1;
                let k = (k * hp).clamp(8., 600.) / hp.max(1e-3);
                it.rect = [self.rect[0], self.rect[1], self.rect[0] + w * k, self.rect[1] + h * k];
            }
            Body::Foreign => {}
        }
        it
    }

    /// As the workers draw and save it, on a page `page_pt` points in size
    pub fn stamp(&self, page_pt: (f32, f32)) -> Stamp {
        let rw = (self.rect[2] - self.rect[0]) * page_pt.0;
        let (contents, paths, image) = match &self.body {
            Body::Text { text, size, color } => {
                let l = layout_text(text, *size);
                // The box was fitted at this size; scale to the box should the page's size differ
                let k = if l.w > 0. { rw / l.w } else { 1. };
                let p = VPath { cmds: l.path, fill: Some(*color), stroke: None };
                (text.clone(), vec![if (k - 1.).abs() > 1e-3 { scale_path(&p, k) } else { p }], None)
            }
            Body::Sign(art) => ("Signature".to_string(), art.scaled_paths(rw / art.w.max(1e-3)), art.image.clone()),
            Body::Foreign => (String::new(), Vec::new(), None),
        };
        Stamp { nm: self.nm.clone(), rect: self.rect, contents, meta: self.meta(), paths, image }
    }

    /// Folio's description of the edit, kept in the annotation (`/FolioEdit`) to edit it later
    pub fn meta(&self) -> String {
        match &self.body {
            Body::Text { text, size, color } => json!({"v": META_V, "kind": "text", "text": text, "size": size, "color": hex(*color)}).to_string(),
            Body::Sign(art) => art_json(art).to_string(),
            Body::Foreign => String::new(),
        }
    }

    /// An edit read back from a file
    pub fn lifted(page: u32, l: Lifted) -> Item {
        let body = parse_meta(&l.meta, l.image).unwrap_or(Body::Foreign);
        Item { nm: l.nm, page, rect: l.rect, body }
    }
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.).round() / 100.
}

fn hex(c: u32) -> String {
    format!("{c:08x}")
}

fn art_json(art: &Art) -> Value {
    let paths: Vec<Value> = art
        .paths
        .iter()
        .map(|p| {
            let mut v = json!({"d": path_data(&p.cmds)});
            if let Some(f) = p.fill {
                v["fill"] = hex(f).into();
            }
            if let Some((c, w)) = p.stroke {
                v["stroke"] = hex(c).into();
                v["sw"] = round2(w).into();
            }
            v
        })
        .collect();
    json!({"v": META_V, "kind": "sign", "w": round2(art.w), "h": round2(art.h), "paths": paths, "image": art.image.is_some()})
}

fn parse_art(v: &Value, image: Option<Rgba>) -> Option<Body> {
    let color = |v: &Value| v.as_str().and_then(|s| u32::from_str_radix(s, 16).ok());
    let mut paths = Vec::new();
    for p in v["paths"].as_array()? {
        let cmds = parse_path_data(p["d"].as_str()?)?;
        let fill = color(&p["fill"]);
        let stroke = color(&p["stroke"]).map(|c| (c, p["sw"].as_f64().unwrap_or(1.) as f32));
        paths.push(VPath { cmds, fill, stroke });
    }
    let wants_image = v["image"].as_bool().unwrap_or(false);
    if wants_image && image.is_none() {
        return None;
    }
    let (w, h) = (v["w"].as_f64()? as f32, v["h"].as_f64()? as f32);
    (w > 0. && h > 0.).then_some(Body::Sign(Art { w, h, paths, image: image.filter(|_| wants_image) }))
}

fn encode_png(img: &Rgba) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, img.w, img.h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().ok()?.write_image_data(&img.px).ok()?;
    Some(out)
}

fn decode_png(bytes: &[u8]) -> Option<Rgba> {
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = d.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight || info.width > 8192 || info.height > 8192 {
        return None;
    }
    buf.truncate(info.buffer_size());
    let img = Rgba { w: info.width, h: info.height, px: Arc::new(buf) };
    img.is_valid().then_some(img)
}

fn parse_meta(meta: &str, image: Option<Rgba>) -> Option<Body> {
    let v: Value = serde_json::from_str(meta).ok()?;
    if v["v"].as_i64()? > META_V {
        return None;
    }
    let color = |v: &Value| v.as_str().and_then(|s| u32::from_str_radix(s, 16).ok());
    match v["kind"].as_str()? {
        "text" => Some(Body::Text {
            text: v["text"].as_str()?.to_string(),
            size: (v["size"].as_f64()? as f32).clamp(MIN_SIZE, MAX_SIZE),
            color: color(&v["color"])?,
        }),
        "sign" => parse_art(&v, image),
        _ => None,
    }
}

/// Path commands as compact text: "M x y L x y C x y x y x y Z", numbers to 0.01
pub fn path_data(cmds: &[PathCmd]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let n = |s: &mut String, v: f32| {
        let r = (v * 100.).round() / 100.;
        let _ = write!(s, " {}", if r == 0. { 0. } else { r });
    };
    for c in cmds {
        match *c {
            PathCmd::Move(x, y) => {
                s.push('M');
                n(&mut s, x);
                n(&mut s, y);
            }
            PathCmd::Line(x, y) => {
                s.push('L');
                n(&mut s, x);
                n(&mut s, y);
            }
            PathCmd::Cubic(a, b, c, d, e, f) => {
                s.push('C');
                for v in [a, b, c, d, e, f] {
                    n(&mut s, v);
                }
            }
            PathCmd::Close => s.push('Z'),
        }
    }
    s
}

pub fn parse_path_data(d: &str) -> Option<Vec<PathCmd>> {
    let mut out = Vec::new();
    let mut toks = d.split(|c: char| c.is_whitespace() || c.is_ascii_alphabetic() && c != 'e').filter(|t| !t.is_empty());
    for op in d.chars().filter(|c| matches!(c, 'M' | 'L' | 'C' | 'Z')) {
        let mut take = |n: usize| -> Option<Vec<f32>> { (0..n).map(|_| toks.next()?.parse::<f32>().ok().filter(|v| v.is_finite())).collect() };
        out.push(match op {
            'M' => {
                let v = take(2)?;
                PathCmd::Move(v[0], v[1])
            }
            'L' => {
                let v = take(2)?;
                PathCmd::Line(v[0], v[1])
            }
            'C' => {
                let v = take(6)?;
                PathCmd::Cubic(v[0], v[1], v[2], v[3], v[4], v[5])
            }
            _ => PathCmd::Close,
        });
    }
    Some(out)
}

// --- a document's edits, with undo ---------------------------------------------------------------

/// One change: an item added (before None), removed (after None) or changed
#[derive(Clone, Debug)]
struct Step {
    id: u64,
    page: u32,
    /// Where in the page's list the item is (its stacking order)
    index: usize,
    before: Option<Item>,
    after: Option<Item>,
}

/// A document's edits: each page's items once known, and undo
#[derive(Default)]
pub struct Edits {
    pages: BTreeMap<u32, Vec<Item>>,
    /// Pages whose own Folio edits (in the file) have been read
    lifted: HashSet<u32>,
    /// Pages the workers draw from here (their file's edits hidden): every page ever changed
    touched: BTreeSet<u32>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    next: u64,
    /// The last step when the document was saved (None: none, i.e. as opened)
    saved: Option<u64>,
    /// Each page's revision, bumped on every change (pictures of an older one are stale)
    rev: HashMap<u32, u32>,
}

impl Edits {
    pub fn is_lifted(&self, page: u32) -> bool {
        self.lifted.contains(&page)
    }

    /// The file's own edits on a page, read back (the first answer counts)
    pub fn set_lifted(&mut self, page: u32, items: Vec<Item>) {
        if self.lifted.insert(page) {
            self.pages.insert(page, items);
        }
    }

    pub fn items(&self, page: u32) -> &[Item] {
        self.pages.get(&page).map_or(&[], |v| v.as_slice())
    }

    pub fn get(&self, nm: &str) -> Option<&Item> {
        self.pages.values().flatten().find(|i| i.nm == nm)
    }

    /// Whether the reader can edit on a page: its own edits are known and all readable
    pub fn editable(&self, page: u32) -> bool {
        self.lifted.contains(&page) && !self.items(page).iter().any(|i| i.body == Body::Foreign)
    }

    pub fn rev(&self, page: u32) -> u32 {
        self.rev.get(&page).copied().unwrap_or(0)
    }

    /// Pages the workers draw from here
    pub fn touched(&self) -> impl Iterator<Item = u32> + '_ {
        self.touched.iter().copied()
    }

    pub fn is_touched(&self, page: u32) -> bool {
        self.touched.contains(&page)
    }

    /// Edits not yet saved
    pub fn dirty(&self) -> bool {
        self.undo.last().map(|s| s.id) != self.saved
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Where the edits stand: the last step's id (None: as opened). A save records it when it
    /// starts and marks exactly that as saved when it's done, so edits made while it's written
    /// stay unsaved
    pub fn generation(&self) -> Option<u64> {
        self.undo.last().map(|s| s.id)
    }

    /// The document now holds what's here
    pub fn mark_saved(&mut self) {
        self.saved = self.generation();
    }

    /// The document now holds the edits as they stood at `generation` (a save's start). Step
    /// ids are never reused and a new step drops what could be redone, so a generation names
    /// one state: undo and redo walk back to it exactly
    pub fn mark_saved_at(&mut self, generation: Option<u64>) {
        self.saved = generation;
    }

    pub fn add(&mut self, item: Item) {
        let index = self.items(item.page).len();
        self.push(Step { id: 0, page: item.page, index, before: None, after: Some(item) });
    }

    /// Put `item` in place of the item of its name (nothing if it's gone or unchanged)
    pub fn change(&mut self, item: Item) {
        let Some((index, old)) = self.find(&item.nm) else { return };
        if *old == item || old.page != item.page {
            return;
        }
        let before = Some(old.clone());
        self.push(Step { id: 0, page: item.page, index, before, after: Some(item) });
    }

    pub fn remove(&mut self, nm: &str) {
        let Some((index, old)) = self.find(nm) else { return };
        let (page, before) = (old.page, Some(old.clone()));
        self.push(Step { id: 0, page, index, before, after: None });
    }

    /// Undo the last change; the page it was on
    pub fn undo(&mut self) -> Option<u32> {
        let s = self.undo.pop()?;
        self.apply(s.page, s.index, s.after.as_ref(), s.before.clone());
        let page = s.page;
        self.redo.push(s);
        Some(page)
    }

    pub fn redo(&mut self) -> Option<u32> {
        let s = self.redo.pop()?;
        self.apply(s.page, s.index, s.before.as_ref(), s.after.clone());
        let page = s.page;
        self.undo.push(s);
        Some(page)
    }

    /// What the workers draw on a page `page_pt` points in size
    pub fn stamps(&self, page: u32, page_pt: (f32, f32)) -> Vec<Stamp> {
        self.items(page).iter().map(|i| i.stamp(page_pt)).collect()
    }

    fn find(&self, nm: &str) -> Option<(usize, &Item)> {
        self.pages.values().find_map(|v| v.iter().enumerate().find(|(_, i)| i.nm == nm))
    }

    fn push(&mut self, mut s: Step) {
        self.next += 1;
        s.id = self.next;
        self.apply(s.page, s.index, s.before.as_ref(), s.after.clone());
        self.undo.push(s);
        self.redo.clear();
    }

    /// Replace `from` (by name; None: nothing) with `to` (None: nothing) at `index`
    fn apply(&mut self, page: u32, index: usize, from: Option<&Item>, to: Option<Item>) {
        let list = self.pages.entry(page).or_default();
        if let Some(f) = from {
            list.retain(|i| i.nm != f.nm);
        }
        if let Some(t) = to {
            list.insert(index.min(list.len()), t);
        }
        self.touched.insert(page);
        *self.rev.entry(page).or_default() += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: (f32, f32) = (612., 792.);

    fn bounds(cmds: &[PathCmd]) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for c in cmds {
            let pts: Vec<(f32, f32)> = match *c {
                PathCmd::Move(x, y) | PathCmd::Line(x, y) => vec![(x, y)],
                PathCmd::Cubic(a, b, c, d, e, f) => vec![(a, b), (c, d), (e, f)],
                PathCmd::Close => vec![],
            };
            for (x, y) in pts {
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        b
    }

    #[test]
    fn text_lays_out_inside_its_box() {
        let l = layout_text("Hello, world\nSecond line", 12.);
        assert!(!l.path.is_empty());
        let b = bounds(&l.path);
        assert!(b[0] >= 0. && b[1] >= 0. && b[2] <= l.w + 0.01 && b[3] <= l.h + 0.01, "{b:?} in {} x {}", l.w, l.h);
        assert!((l.h - (2. * LINE * 12. + 2. * PAD * 12.)).abs() < 1e-3);
        // Longer text is wider; size scales everything
        assert!(text_size("Hello, world!!", 12.).0 > text_size("Hello", 12.).0);
        let (w1, h1) = text_size("abc", 10.);
        let (w2, h2) = text_size("abc", 20.);
        assert!((w2 - 2. * w1).abs() < 1e-3 && (h2 - 2. * h1).abs() < 1e-3);
        // An empty box still has room for a caret
        let (w, h) = text_size("", 11.);
        assert!(w > 0. && h > 0.);
    }

    #[test]
    fn signature_softens_stairs_and_keeps_pen_lifts() {
        // Alternating horizontal and vertical moves on a six-pixel grid.
        let steps = vec![(0., 0.), (6., 0.), (6., 6.), (12., 6.), (12., 12.), (18., 12.), (18., 18.)];
        let mut held = steps.clone();
        held.splice(2..2, [(6., 0.); 20]);
        let path = signature_path(&[steps, vec![(30., 9.)]], 0, 2.);
        assert_eq!(path.cmds, signature_path(&[held, vec![(30., 9.)]], 0, 2.).cmds);
        let (stroke, dot) = path.cmds.split_at(path.cmds.len() - 2);
        assert_eq!(stroke[0], PathCmd::Move(0., 0.));
        assert!(matches!(stroke.last(), Some(PathCmd::Cubic(_, _, _, _, 18., 18.))));
        for cmd in &stroke[1..] {
            let PathCmd::Cubic(_, _, _, _, x, y) = *cmd else { panic!("expected a curve") };
            assert!((x - y).abs() < 4., "still following the steps at {x}, {y}");
        }
        assert_eq!(dot, [PathCmd::Move(30., 9.), PathCmd::Line(30.01, 9.)]);
    }

    #[test]
    fn a_short_flick_back_to_the_start_keeps_its_tip() {
        let path = signature_path(&[vec![(0., 0.), (3., 0.), (0., 0.)]], 0, 2.);
        assert!(matches!(path.cmds[1], PathCmd::Cubic(_, _, _, _, 3., 0.)));
        assert!(matches!(path.cmds[2], PathCmd::Cubic(_, _, _, _, 0., 0.)));
    }

    #[test]
    fn saved_signature_uses_the_pad_curve() {
        let strokes = [vec![(2., 2.), (6., 28.), (24., 38.), (45., 30.)]];
        // Two units of padding and a height of 40 make the transform the identity.
        let pad = signature_path(&strokes, SIGN_COLORS[1], 2.);
        let art = Art::drawn(&strokes, SIGN_COLORS[1], 2.).unwrap();
        assert_eq!(art.paths[0].cmds, pad.cmds);
    }

    #[test]
    fn typed_and_drawn_signatures_fit_their_boxes() {
        let a = Art::typed("Ada Lovelace", SIGN_COLORS[0]).unwrap();
        assert!((a.h - SIGN_HEIGHT).abs() < 1e-3 && a.w > a.h);
        let b = bounds(&a.paths[0].cmds);
        assert!(b[0] >= 0. && b[1] >= 0. && b[2] <= a.w + 0.01 && b[3] <= a.h + 0.01);
        assert!(Art::typed("   ", 0).is_none());

        let strokes = vec![vec![(100., 50.), (110., 60.), (130., 40.), (150., 70.)], vec![(160., 55.)]];
        let d = Art::drawn(&strokes, SIGN_COLORS[1], 2.).unwrap();
        assert!((d.h - SIGN_HEIGHT).abs() < 1e-3);
        let b = bounds(&d.paths[0].cmds);
        assert!(b[0] > 0. && b[2] < d.w, "kept off the edge by its width");
        assert!(d.paths[0].stroke.unwrap().1 > 2., "the stroke scales with the art");
        assert!(Art::drawn(&[], 0, 2.).is_none());
    }

    #[test]
    fn a_scanned_signature_loses_its_paper() {
        // 40 x 20 near-white paper with a dark bar in the middle
        let (w, h) = (40u32, 20u32);
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let ink = (10..30).contains(&x) && (8..12).contains(&y);
                px.extend_from_slice(if ink { &[30, 30, 60, 255] } else { &[244, 242, 238, 255] });
            }
        }
        let a = Art::image(&Rgba { w, h, px: Arc::new(px) }).unwrap();
        let img = a.image.as_ref().unwrap();
        // Cropped to the bar and a margin
        assert_eq!((img.w, img.h), (24, 8));
        let at = |x: u32, y: u32| img.px[((y * img.w + x) * 4 + 3) as usize];
        assert_eq!(at(0, 0), 0, "paper is clear");
        assert_eq!(at(12, 4), 255, "ink is opaque");
        assert!((a.w / a.h - 3.).abs() < 1e-3);
        // All paper: nothing to sign with
        assert!(Art::image(&Rgba { w: 4, h: 4, px: Arc::new(vec![250; 64]) }).is_none());
    }

    #[test]
    fn big_images_are_shrunk() {
        let (w, h) = (3000u32, 1000u32);
        let mut px = vec![255u8; (w * h * 4) as usize];
        for y in 400..600 {
            for x in 100..2900 {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let a = Art::image(&Rgba { w, h, px: Arc::new(px) }).unwrap();
        let img = a.image.unwrap();
        assert!(img.w <= IMAGE_MAX && img.h <= IMAGE_MAX && img.is_valid());
    }

    #[test]
    fn descriptions_round_trip() {
        let t = Item::text(2, (0.1, 0.2), "Paid in full\n— D.", 14., COLORS[2], LETTER);
        let back = Item::lifted(2, Lifted { nm: t.nm.clone(), rect: t.rect, meta: t.meta(), image: None });
        assert_eq!(back, t);

        let art = Art::typed("Ada", SIGN_COLORS[1]).unwrap();
        let s = Item::sign(0, (0.5, 0.5), art, SIGN_HEIGHT, LETTER);
        let back = Item::lifted(0, Lifted { nm: s.nm.clone(), rect: s.rect, meta: s.meta(), image: None });
        let (Body::Sign(a), Body::Sign(b)) = (&back.body, &s.body) else { panic!() };
        assert!((a.w - b.w).abs() < 0.01 && a.paths.len() == b.paths.len());
        assert_eq!(a.paths[0].fill, b.paths[0].fill);
        assert_eq!(a.paths[0].cmds.len(), b.paths[0].cmds.len());

        let img = Rgba { w: 2, h: 1, px: Arc::new(vec![0, 0, 0, 255, 0, 0, 0, 0]) };
        let s = Item::sign(0, (0.5, 0.5), Art { w: 20., h: 10., paths: vec![], image: Some(img.clone()) }, 10., LETTER);
        let meta = s.meta();
        assert!(matches!(Item::lifted(0, Lifted { nm: s.nm.clone(), rect: s.rect, meta: meta.clone(), image: Some(img) }).body, Body::Sign(Art { image: Some(_), .. })));
        // Its image missing, or a later version's, or not Folio's at all: kept as foreign
        assert_eq!(Item::lifted(0, Lifted { nm: s.nm.clone(), rect: s.rect, meta, image: None }).body, Body::Foreign);
        let later = r#"{"v":9,"kind":"text","text":"x","size":10,"color":"000000ff"}"#;
        assert_eq!(Item::lifted(0, Lifted { nm: "folio-1".into(), rect: [0.; 4], meta: later.into(), image: None }).body, Body::Foreign);
        assert_eq!(Item::lifted(0, Lifted { nm: "folio-1".into(), rect: [0.; 4], meta: "nonsense".into(), image: None }).body, Body::Foreign);
    }

    #[test]
    fn saved_signatures_round_trip() {
        let typed = Art::typed("Ada", SIGN_COLORS[0]).unwrap();
        let (meta, png) = typed.to_saved();
        assert!(png.is_none());
        let back = Art::from_saved(&meta, None).unwrap();
        assert_eq!(back.paths.len(), 1);
        assert!((back.w - typed.w).abs() < 0.01);
        let img = Rgba { w: 3, h: 2, px: Arc::new((0..24).map(|i| (i * 10) as u8).collect()) };
        let pic = Art { w: 60., h: 40., paths: vec![], image: Some(img.clone()) };
        let (meta, png) = pic.to_saved();
        let back = Art::from_saved(&meta, png.as_deref()).unwrap();
        assert_eq!(back.image, Some(img));
        assert!(Art::from_saved(&meta, None).is_none(), "its picture is part of it");
        assert!(Art::from_saved("{", None).is_none());
        assert!(Art::from_saved(&meta, Some(b"not a png")).is_none());
    }

    #[test]
    fn path_data_round_trips() {
        let cmds = vec![PathCmd::Move(1.5, -2.25), PathCmd::Line(3., 4.), PathCmd::Cubic(0.1, 0.2, 0.3, 0.4, 1e-4, 100.125), PathCmd::Close];
        let d = path_data(&cmds);
        let back = parse_path_data(&d).unwrap();
        assert_eq!(back.len(), 4);
        assert_eq!(back[0], PathCmd::Move(1.5, -2.25));
        assert!(matches!(back[2], PathCmd::Cubic(_, _, _, _, e, f) if e == 0. && (f - 100.13).abs() < 1e-3));
        assert!(parse_path_data("M 1").is_none());
        assert_eq!(parse_path_data("").unwrap(), vec![]);
    }

    #[test]
    fn stamps_scale_to_their_box() {
        let t = Item::text(0, (0.1, 0.1), "Hi", 11., COLORS[0], LETTER);
        let s = t.stamp(LETTER);
        assert_eq!(s.contents, "Hi");
        assert_eq!(s.paths[0].fill, Some(COLORS[0]));
        let rw = (t.rect[2] - t.rect[0]) * LETTER.0;
        assert!(bounds(&s.paths[0].cmds)[2] <= rw + 0.01);
        // A signature box twice the art's natural width draws it twice as big
        let art = Art::drawn(&[vec![(0., 0.), (10., 10.)]], 0xff, 1.).unwrap();
        let mut it = Item::sign(0, (0.5, 0.5), art.clone(), art.h, LETTER);
        it.rect[2] = it.rect[0] + (it.rect[2] - it.rect[0]) * 2.;
        let st = it.stamp(LETTER);
        assert!((st.paths[0].stroke.unwrap().1 - art.paths[0].stroke.unwrap().1 * 2.).abs() < 1e-3);
    }

    #[test]
    fn moving_and_scaling_keep_things_sane() {
        let t = Item::text(0, (0.1, 0.1), "Hello", 10., COLORS[0], LETTER);
        let big = t.scaled(2., LETTER);
        let Body::Text { size, .. } = big.body else { panic!() };
        assert_eq!(size, 20.);
        assert_eq!(big.rect[0], t.rect[0]);
        assert!(((big.rect[2] - big.rect[0]) - 2. * (t.rect[2] - t.rect[0])).abs() < 1e-4);
        let Body::Text { size, .. } = t.scaled(1000., LETTER).body else { panic!() };
        assert_eq!(size, MAX_SIZE);
        // Never dragged wholly off the page
        let far = t.moved(5., -5.);
        assert!(far.rect[0] < 1. && far.rect[3] > 0.);
        // A signature keeps its proportions
        let art = Art::typed("Ada", 0xff).unwrap();
        let s = Item::sign(0, (0.5, 0.5), art, 40., LETTER);
        let r = |i: &Item| (i.rect[2] - i.rect[0]) * LETTER.0 / ((i.rect[3] - i.rect[1]) * LETTER.1);
        assert!((r(&s.scaled(1.7, LETTER)) - r(&s)).abs() < 1e-3);
    }

    fn text(page: u32, s: &str) -> Item {
        Item::text(page, (0.1, 0.1), s, 11., COLORS[0], LETTER)
    }

    #[test]
    fn undo_and_redo_walk_every_change() {
        let mut e = Edits::default();
        e.set_lifted(0, vec![]);
        assert!(!e.dirty() && !e.can_undo());
        let a = text(0, "a");
        e.add(a.clone());
        let b = text(0, "b");
        e.add(b.clone());
        e.change(a.moved(0.1, 0.));
        e.remove(&b.nm);
        assert_eq!(e.items(0).len(), 1);
        assert!(e.dirty() && e.is_touched(0));
        assert_eq!(e.rev(0), 4);

        assert_eq!(e.undo(), Some(0));
        assert_eq!(e.items(0).len(), 2);
        assert_eq!(e.items(0)[1].nm, b.nm, "back in its place");
        e.undo();
        assert_eq!(e.get(&a.nm).unwrap().rect, a.rect);
        e.undo();
        e.undo();
        assert!(e.items(0).is_empty() && !e.can_undo() && !e.dirty());
        assert_eq!(e.undo(), None);

        e.redo();
        e.redo();
        e.redo();
        assert_eq!(e.get(&a.nm).unwrap().rect[0], a.rect[0] + 0.1);
        // A new change drops what could be redone
        e.add(text(0, "c"));
        assert!(!e.can_redo());
        assert_eq!(e.items(0).len(), 3);
    }

    #[test]
    fn saving_marks_the_point_undo_walks_from() {
        let mut e = Edits::default();
        let a = text(1, "a");
        e.add(a.clone());
        e.mark_saved();
        assert!(!e.dirty());
        e.change(a.moved(0., 0.2));
        assert!(e.dirty());
        e.undo();
        assert!(!e.dirty(), "back where it was saved");
        e.undo();
        assert!(e.dirty(), "before the save is a change too");
        e.redo();
        assert!(!e.dirty());
        // Unchanged changes aren't steps
        let before = e.can_redo();
        e.change(e.get(&a.nm).unwrap().clone());
        assert_eq!(e.can_redo(), before);
    }

    #[test]
    fn a_save_marks_what_it_wrote_not_what_came_after() {
        let mut e = Edits::default();
        let a = text(1, "a");
        let b = text(1, "b");
        e.add(a.clone());
        e.add(b.clone());
        // A save starts with both…
        let at = e.generation();
        // …and an undo lands while it's written
        e.undo();
        e.mark_saved_at(at);
        assert!(e.dirty(), "the file has b, the window doesn't");
        e.redo();
        assert!(!e.dirty(), "redo walks back to what was saved");
        // An edit while saving, then the save ends: still unsaved
        let at = e.generation();
        e.add(text(1, "c"));
        e.mark_saved_at(at);
        assert!(e.dirty());
        e.undo();
        assert!(!e.dirty());
        // Undo past the save and a new edit: that state is gone for good
        e.undo();
        e.add(text(1, "d"));
        assert!(e.dirty());
        e.undo();
        assert!(e.dirty() && e.items(1).len() == 1, "a then b is no longer the state undo reaches");
        // Nothing saved yet (as opened): None is a generation too
        let mut f = Edits::default();
        let at = f.generation();
        f.add(text(0, "x"));
        f.mark_saved_at(at);
        assert!(f.dirty());
        f.undo();
        assert!(!f.dirty());
    }

    #[test]
    fn a_files_own_edits_come_first_and_once() {
        let mut e = Edits::default();
        let mine = text(3, "from the file");
        e.set_lifted(3, vec![mine.clone()]);
        e.set_lifted(3, vec![]);
        assert_eq!(e.items(3), std::slice::from_ref(&mine));
        assert!(e.editable(3) && !e.is_touched(3) && !e.dirty());
        e.remove(&mine.nm);
        assert!(e.items(3).is_empty() && e.is_touched(3));
        e.undo();
        assert_eq!(e.items(3).len(), 1);
        // A later Folio's edit: the page can't be edited
        e.set_lifted(4, vec![Item { nm: "folio-x".into(), page: 4, rect: [0.; 4], body: Body::Foreign }]);
        assert!(!e.editable(4) && !e.editable(5));
    }

    #[test]
    fn names_are_folio_and_fresh() {
        let (a, b) = (new_nm(), new_nm());
        assert!(a.starts_with(NM_PREFIX) && a.len() == NM_PREFIX.len() + 16);
        assert_ne!(a, b);
    }
}
