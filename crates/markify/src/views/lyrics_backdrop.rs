//! The lyrics page's ground: three pools of the cover's own colors on a field
//! of near-ink, drifting slowly, under a vignette and a little grain.
//!
//! Nothing here is a picture of the cover. The cover gives three distinct
//! colors (clustered in OKLab), each is brought down to the same deep
//! lightness with its hue and some of its chroma kept, and each becomes one
//! soft pool: a small texture of that color whose alpha falls off to nothing.
//! The GPU stretches and moves the pools; no image work happens per frame.
//!
//! Why not a blurred copy of the cover: averaging a tan, a blue and an olive
//! gives khaki. Three separate pools stay three colors.

use gpui_kit::*;
use image::{imageops, Rgba, RgbaImage};
use std::sync::Arc;

/// No pool is lighter than this (OKLab L). Flint's ink is 0.196.
pub const MAX_L: f32 = 0.30;
/// The field between the pools
const FIELD_L: f32 = 0.205;
/// Chroma kept in a pool: at least this where the cover has color at all,
/// and never more than the cap (a saturated pool at this depth reads as a
/// colored light, more than that as a stain)
const MIN_C: f32 = 0.045;
const MAX_C: f32 = 0.095;
/// Colors with less chroma than this are gray and stay gray
const GRAY_C: f32 = 0.018;
/// Two swatches closer than this (OKLab distance × 100) are the same color
const DISTINCT: f32 = 12.0;
/// Side of a pool's texture. The falloff is smooth, so a small one stretches
/// without showing.
pub const POOL_SIDE: u32 = 96;
/// Side of the grain tile, in device pixels
pub const GRAIN_SIDE: u32 = 512;
pub const VIGNETTE_SIDE: u32 = 256;
/// Flint's ink
const INK: [f32; 3] = [21. / 255., 21. / 255., 21. / 255.];

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB (0..=1 per channel) to OKLab
pub fn oklab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(srgb_to_linear);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// OKLab to linear sRGB, which may be out of gamut
fn oklab_to_linear(lab: [f32; 3]) -> [f32; 3] {
    let l = (lab[0] + 0.396_337_78 * lab[1] + 0.215_803_76 * lab[2]).powi(3);
    let m = (lab[0] - 0.105_561_346 * lab[1] - 0.063_854_17 * lab[2]).powi(3);
    let s = (lab[0] - 0.089_484_18 * lab[1] - 1.291_485_5 * lab[2]).powi(3);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

/// A lightness, chroma and hue (radians) as sRGB, with the chroma pulled in
/// until the color exists
pub fn from_lch(l: f32, c: f32, h: f32) -> [f32; 3] {
    let at = |c: f32| oklab_to_linear([l, c * h.cos(), c * h.sin()]);
    let inside = |rgb: [f32; 3]| rgb.iter().all(|v| (-0.0005..=1.0005).contains(v));
    let mut c = c;
    if !inside(at(c)) {
        let (mut lo, mut hi) = (0.0, c);
        for _ in 0..14 {
            let mid = (lo + hi) / 2.0;
            if inside(at(mid)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        c = lo;
    }
    at(c).map(|v| linear_to_srgb(v.clamp(0.0, 1.0)))
}

fn chroma(lab: [f32; 3]) -> f32 {
    lab[1].hypot(lab[2])
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt() * 100.0
}

/// Dark yellows are olive and khaki, which read as mud. Hues between yellow
/// and yellow-green are drawn toward amber, where a dark color is bronze.
fn warm(h: f32) -> f32 {
    let deg = h.to_degrees().rem_euclid(360.0);
    let out = if (68.0..128.0).contains(&deg) { 68.0 + (deg - 68.0) * 0.3 } else { deg };
    out.to_radians()
}

/// One cover color as a pool: hue kept, lightness set by how light the color
/// was (within a narrow band under the ceiling), chroma held in the band
fn pool_color(lab: [f32; 3]) -> [f32; 3] {
    let c = chroma(lab);
    let l = (0.245 + 0.055 * lab[0]).min(MAX_L);
    if c < GRAY_C {
        return from_lch(l - 0.02, c, lab[2].atan2(lab[1]));
    }
    from_lch(l, (c * 0.8).clamp(MIN_C, MAX_C), warm(lab[2].atan2(lab[1])))
}

/// What a cover gives the page
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// The field between the pools (sRGB)
    pub field: [f32; 3],
    pub pools: [[f32; 3]; 3],
    /// The light sung words give off: the cover's liveliest color, nearly white
    pub glow: [f32; 3],
}

impl Palette {
    /// From a decoded cover. Clusters a small copy in OKLab and takes the
    /// three largest clusters that are distinct colors.
    pub fn from_cover(cover: &RgbaImage) -> Palette {
        let small = imageops::resize(cover, 24, 24, imageops::FilterType::Triangle);
        let points: Vec<[f32; 3]> = small.pixels().map(|p| oklab([p[0] as f32 / 255., p[1] as f32 / 255., p[2] as f32 / 255.])).collect();

        // k-means, seeded with points far from each other
        const K: usize = 6;
        let mut centers = vec![points[0]];
        while centers.len() < K {
            let far = points.iter().max_by(|a, b| {
                let da = centers.iter().map(|c| distance(**a, *c)).fold(f32::MAX, f32::min);
                let db = centers.iter().map(|c| distance(**b, *c)).fold(f32::MAX, f32::min);
                da.total_cmp(&db)
            });
            centers.push(*far.expect("the copy has pixels"));
        }
        let mut weights = [0.0f32; K];
        for _ in 0..8 {
            let mut sums = [[0.0f32; 3]; K];
            weights = [0.0; K];
            for p in &points {
                let k = (0..K).min_by(|a, b| distance(*p, centers[*a]).total_cmp(&distance(*p, centers[*b]))).expect("K > 0");
                for i in 0..3 {
                    sums[k][i] += p[i];
                }
                weights[k] += 1.0;
            }
            for k in 0..K {
                if weights[k] > 0.0 {
                    centers[k] = sums[k].map(|v| v / weights[k]);
                }
            }
        }

        // Large and colorful first; skip any too close to one already taken
        let mut order: Vec<usize> = (0..K).filter(|k| weights[*k] > 0.0).collect();
        let score = |k: usize| weights[k] * (0.25 + chroma(centers[k]) * 6.0);
        order.sort_by(|a, b| score(*b).total_cmp(&score(*a)));
        let mut picked: Vec<[f32; 3]> = Vec::new();
        for k in order {
            if picked.iter().all(|p| distance(*p, centers[k]) >= DISTINCT) {
                picked.push(centers[k]);
            }
            if picked.len() == 3 {
                break;
            }
        }
        // A cover of one or two colors: the rest are neighbors of the first,
        // a little lighter and darker and turned a little in hue
        let first = picked[0];
        let (c, h) = (chroma(first), first[2].atan2(first[1]));
        for turn in [0.45f32, -0.45] {
            if picked.len() < 3 {
                let (c, h) = (c.max(0.0), h + turn);
                picked.push([(first[0] + turn * 0.3).clamp(0.0, 1.0), c * h.cos(), c * h.sin()]);
            }
        }

        // The field leans toward the cover's overall color, barely
        let n = points.len() as f32;
        let mean = points.iter().fold([0.0f32; 3], |acc, p| [acc[0] + p[0] / n, acc[1] + p[1] / n, acc[2] + p[2] / n]);
        let field = from_lch(FIELD_L, chroma(mean).min(0.022), warm(mean[2].atan2(mean[1])));

        // The liveliest swatch, lifted nearly to white
        let lively = picked.iter().copied().max_by(|a, b| chroma(*a).total_cmp(&chroma(*b))).expect("three picked");
        let glow = from_lch(0.93, chroma(lively).min(0.07), lively[2].atan2(lively[1]));

        Palette { field, pools: [pool_color(picked[0]), pool_color(picked[1]), pool_color(picked[2])], glow }
    }
}

fn to_render(mut rgba: RgbaImage) -> Arc<RenderImage> {
    // GPUI wants BGRA, alpha not premultiplied
    for p in rgba.pixels_mut() {
        p.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
}

/// A small generator for dither and grain (xorshift)
struct Noise(u64);

impl Noise {
    /// Triangular noise in -1..1
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        let a = (self.0 >> 40) as u32 & 0xfff;
        let b = (self.0 >> 20) as u32 & 0xfff;
        (a as f32 - b as f32) / 4096.0
    }
}

/// One pool: `color` everywhere, alpha falling from nearly opaque at the
/// center to nothing at the rim
fn pool_texture(color: [f32; 3], seed: u64) -> RgbaImage {
    let mut noise = Noise(seed);
    let rgb = color.map(|c| (c * 255.0).round() as u8);
    let half = POOL_SIDE as f32 / 2.0;
    RgbaImage::from_fn(POOL_SIDE, POOL_SIDE, |x, y| {
        let r = ((x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half) / half).min(1.0);
        // Flat in the middle, a long soft shoulder, zero slope at the rim
        let a = (1.0 - r * r).powi(2) * 0.94;
        Rgba([rgb[0], rgb[1], rgb[2], (a * 255.0 + noise.next()).round().clamp(0.0, 255.0) as u8])
    })
}

/// A cover's ground, ready to draw
#[derive(Clone)]
pub struct Backdrop {
    pub palette: Palette,
    pub pools: [Arc<RenderImage>; 3],
}

impl Backdrop {
    /// From a decoded cover (RGBA). Blocking: call off the UI thread.
    pub fn from_cover(cover: &RgbaImage) -> Backdrop {
        let palette = Palette::from_cover(cover);
        let pool = |i: usize| to_render(pool_texture(palette.pools[i], 0x2545_f491_4f6c_dd1d + i as u64));
        Backdrop { palette, pools: [pool(0), pool(1), pool(2)] }
    }

    /// From what the app's art cache holds (BGRA at any size)
    pub fn from_render(image: &RenderImage) -> Option<Backdrop> {
        let size = image.size(0);
        let (w, h) = (size.width.0 as u32, size.height.0 as u32);
        let mut rgba = RgbaImage::from_raw(w, h, image.as_bytes(0)?.to_vec())?;
        for p in rgba.pixels_mut() {
            p.0.swap(0, 2);
        }
        Some(Backdrop::from_cover(&rgba))
    }

    pub fn images(&self) -> impl Iterator<Item = Arc<RenderImage>> + '_ {
        self.pools.iter().cloned()
    }

    pub fn field(&self) -> Hsla {
        let [r, g, b] = self.palette.field;
        gpui_kit::Rgba { r, g, b, a: 1.0 }.into()
    }
}

/// What every cover's ground shares: the vignette and the grain
pub struct Overlays {
    /// Ink, clear in the middle and thickening toward the corners
    pub vignette: Arc<RenderImage>,
    /// One tile of fine noise, drawn one texel per device pixel. A dark,
    /// smooth gradient shows its 8-bit steps as contour lines; grain a few
    /// levels deep hides them.
    pub grain: Arc<RenderImage>,
}

impl Overlays {
    pub fn new() -> Overlays {
        let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
        let ink = INK.map(|c| (c * 255.0).round() as u8);
        let half = VIGNETTE_SIDE as f32 / 2.0;
        let vignette = RgbaImage::from_fn(VIGNETTE_SIDE, VIGNETTE_SIDE, |x, y| {
            // 0 at the center, 1 at the corners
            let r = (x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half) / (half * std::f32::consts::SQRT_2);
            let t = ((r - 0.25) / 0.75).clamp(0.0, 1.0);
            let a = 0.58 * t * t * (3.0 - 2.0 * t);
            Rgba([ink[0], ink[1], ink[2], (a * 255.0 + noise.next()).round().clamp(0.0, 255.0) as u8])
        });
        let grain = RgbaImage::from_fn(GRAIN_SIDE, GRAIN_SIDE, |_, _| {
            let n = noise.next();
            // Light specks lift a dark ground far more than dark ones lower
            // it, so the dark ones are laid on thicker
            if n >= 0.0 {
                Rgba([255, 255, 255, (n * 6.0).round() as u8])
            } else {
                Rgba([0, 0, 0, (-n * 30.0).round() as u8])
            }
        });
        Overlays { vignette: to_render(vignette), grain: to_render(grain) }
    }
}

/// Where one pool sits at time `t`: its center and size as fractions of the
/// area's width and height, and its opacity
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoolPose {
    pub cx: f32,
    pub cy: f32,
    /// Width and height, in units of the area's longer side
    pub w: f32,
    pub h: f32,
    pub opacity: f32,
}

/// The three pools' poses. Each wanders around its own part of the page on
/// a path whose periods (47, 61 and 73 s) share no factor, so the picture
/// never visibly comes round again; each breathes on its own 19 s cycle.
pub fn poses(t: f64) -> [PoolPose; 3] {
    let s = |period: f64, phase: f64| ((t / period + phase) * std::f64::consts::TAU).sin() as f32;
    let breath = |phase: f64| 0.925 + 0.075 * s(19.0, phase);
    [
        // Upper left, the largest
        PoolPose { cx: 0.16 + 0.08 * s(47.0, 0.0), cy: 0.20 + 0.09 * s(47.0 * 1.5, 0.25), w: 1.30, h: 1.05, opacity: breath(0.0) },
        // Right of center
        PoolPose { cx: 0.84 + 0.07 * s(61.0, 0.4), cy: 0.52 + 0.10 * s(61.0 * 1.5, 0.7), w: 1.05, h: 1.20, opacity: breath(0.33) },
        // Low, left of center
        PoolPose { cx: 0.38 + 0.09 * s(73.0, 0.9), cy: 1.02 + 0.07 * s(73.0 * 1.5, 0.15), w: 1.15, h: 0.85, opacity: breath(0.66) },
    ]
}

impl PoolPose {
    /// The pool's rectangle inside an area of `w`×`h`
    pub fn rect(&self, w: f32, h: f32) -> Bounds<Pixels> {
        let long = w.max(h);
        let (pw, ph) = (self.w * long, self.h * long);
        Bounds { origin: point(px(self.cx * w - pw / 2.0), px(self.cy * h - ph / 2.0)), size: size(px(pw), px(ph)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> RgbaImage {
        RgbaImage::from_pixel(64, 64, Rgba([r, g, b, 255]))
    }

    fn halves(a: [u8; 3], b: [u8; 3]) -> RgbaImage {
        RgbaImage::from_fn(64, 64, |x, _| if x < 32 { Rgba([a[0], a[1], a[2], 255]) } else { Rgba([b[0], b[1], b[2], 255]) })
    }

    fn luminance(rgb: [f32; 3]) -> f32 {
        0.2126 * srgb_to_linear(rgb[0]) + 0.7152 * srgb_to_linear(rgb[1]) + 0.0722 * srgb_to_linear(rgb[2])
    }

    fn hue(rgb: [f32; 3]) -> f32 {
        let lab = oklab(rgb);
        lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0)
    }

    #[::core::prelude::v1::test]
    fn oklab_round_trips() {
        for rgb in [[1.0, 1.0, 1.0], [0.0, 0.0, 0.0], [0.9, 0.2, 0.1], [0.1, 0.5, 0.9], [0.3, 0.3, 0.3]] {
            let lab = oklab(rgb);
            let back = from_lch(lab[0], chroma(lab), lab[2].atan2(lab[1]));
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 0.004, "{rgb:?} came back as {back:?}");
            }
        }
        assert!((oklab(INK)[0] - 0.196).abs() < 0.004, "ink is L 0.196");
    }

    #[::core::prelude::v1::test]
    fn any_cover_stays_deep() {
        for (r, g, b) in [(255, 255, 255), (255, 240, 0), (0, 255, 120), (255, 0, 0), (30, 60, 255), (0, 0, 0), (128, 128, 128), (255, 0, 255), (0, 255, 255)] {
            let p = Palette::from_cover(&solid(r, g, b));
            for color in p.pools.iter().chain([&p.field]) {
                let l = oklab(*color)[0];
                assert!(l <= MAX_L + 0.006, "cover {r},{g},{b}: L {l}");
                // White text clears a contrast of 12 on every part of it
                assert!(1.05 / (luminance(*color) + 0.05) >= 12.0, "cover {r},{g},{b}");
            }
            assert!(oklab(p.field)[0] >= 0.19, "never under the ink");
            assert!(oklab(p.glow)[0] > 0.9, "the glow is light");
        }
    }

    #[::core::prelude::v1::test]
    fn a_gray_cover_stays_gray_and_a_black_one_is_about_ink() {
        let p = Palette::from_cover(&solid(128, 128, 128));
        for color in p.pools {
            assert!(chroma(oklab(color)) < 0.02, "{color:?}");
        }
        let p = Palette::from_cover(&solid(0, 0, 0));
        for c in p.field {
            assert!((c * 255.0 - 21.0).abs() <= 6.0, "{:?}", p.field);
        }
    }

    #[::core::prelude::v1::test]
    fn two_colors_give_two_distinct_pools() {
        let p = Palette::from_cover(&halves([220, 40, 40], [40, 60, 220]));
        let hues: Vec<f32> = p.pools.iter().map(|c| hue(*c)).collect();
        // One red, one blue, in either order
        assert!(hues.iter().any(|h| !(60.0..300.0).contains(h)), "{hues:?}");
        assert!(hues.iter().any(|h| (230.0..290.0).contains(h)), "{hues:?}");
        for c in &p.pools[..2] {
            assert!(chroma(oklab(*c)) >= MIN_C - 0.006, "color survives the darkening: {c:?}");
        }
    }

    #[::core::prelude::v1::test]
    fn warm_covers_go_amber_not_olive() {
        // Tan and mustard: dark versions of these hues are khaki unless turned
        for rgb in [[196, 164, 96], [200, 180, 60], [170, 170, 60]] {
            let p = Palette::from_cover(&solid(rgb[0], rgb[1], rgb[2]));
            let h = hue(p.pools[0]);
            assert!((40.0..92.0).contains(&h), "{rgb:?} gave hue {h}");
        }
    }

    #[::core::prelude::v1::test]
    fn pools_fade_to_nothing_at_the_rim() {
        let t = pool_texture([0.3, 0.1, 0.2], 7);
        assert!(t.get_pixel(POOL_SIDE / 2, POOL_SIDE / 2)[3] > 225);
        for i in 0..POOL_SIDE {
            for p in [t.get_pixel(i, 0), t.get_pixel(0, i), t.get_pixel(i, POOL_SIDE - 1), t.get_pixel(POOL_SIDE - 1, i)] {
                assert!(p[3] <= 2, "an edge would show as a seam");
            }
        }
    }

    #[::core::prelude::v1::test]
    fn pools_keep_to_their_parts_of_the_page() {
        let mut t = 0.0;
        while t < 2000.0 {
            let p = poses(t);
            assert!(p[0].cx < 0.3 && p[1].cx > 0.7 && p[2].cy > 0.9, "at {t}: {p:?}");
            for pose in p {
                assert!((0.84..=1.0).contains(&pose.opacity));
            }
            t += 3.7;
        }
    }
}
