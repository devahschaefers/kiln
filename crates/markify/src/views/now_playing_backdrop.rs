//! The Now Playing view's ground: the cover reduced to its colors, blurred
//! past any shape, toned down into Flint's ink, and set drifting.
//!
//! GPUI has no image blur, so the work happens once per cover, off the UI
//! thread, on a small copy; the GPU then stretches the finished texture far
//! past the window. Two copies of it (one turned upside down and mirrored)
//! wander along slow, mutually out-of-step paths, so the colors move and mix
//! without any per-frame image work.
//!
//! Toning works in linear light: each color keeps its hue (a little richer),
//! its brightness is mapped under a hard ceiling, and it sits over the ink so
//! a black cover gives Flint's own ground. Text keeps its contrast anywhere
//! on it (see the tests).

use gpui_kit::*;
use hearth::theme::BG;
use image::{imageops, Rgb, Rgb32FImage, Rgba, RgbaImage};
use std::sync::Arc;

/// The cover is cut down to this many pixels a side first: which color sits
/// where survives, no shape does
const GRID: u32 = 12;
/// The blur runs at this size
const BLUR: u32 = 192;
/// Side of the texture the GPU stretches
const TEXTURE: u32 = 512;
/// No point of the ground is brighter than this (relative luminance). White
/// on it keeps 1.05 / 0.1 = 10.5:1, and `BODY` 6.5:1 before the view's shade.
pub const CEILING: f32 = 0.05;

pub fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn lum(lin: [f32; 3]) -> f32 {
    0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
}

/// Relative luminance of an sRGB color (channels 0..=1)
#[cfg(test)]
pub fn luminance(rgb: [f32; 3]) -> f32 {
    lum(rgb.map(to_linear))
}

fn ink() -> [f32; 3] {
    let ch = |shift: u32| to_linear(((BG >> shift) & 0xff) as f32 / 255.);
    [ch(16), ch(8), ch(0)]
}

/// One cover color as it lands in the ground (sRGB in, sRGB out)
pub fn tone(rgb: [f32; 3]) -> [f32; 3] {
    let lin = rgb.map(to_linear);
    let l = lum(lin);
    // A little richer: away from the gray of the same luminance (only a
    // little: past this, a green cover makes a green room, not tinted ink)
    let rich = lin.map(|c| (l + (c - l) * 1.2).max(0.0));
    let rich_l = lum(rich).max(1e-5);
    // Brightness compressed under the ceiling: a white cover lands near it,
    // a dark one stays dark but keeps its color
    let target = CEILING * 0.56 * (0.25 + 0.75 * l.sqrt());
    let ink = ink();
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        out[i] = rich[i] * target / rich_l + ink[i] * 0.6;
    }
    // Saturated blues and reds carry little luminance and would blow out a
    // channel; pull such colors toward their own gray instead of clipping
    let peak = out.iter().copied().fold(0.0f32, f32::max);
    const PEAK: f32 = 0.2;
    if peak > PEAK {
        let g = lum(out);
        let k = ((PEAK - g) / (peak - g)).clamp(0.0, 1.0);
        out = out.map(|c| g + (c - g) * k);
    }
    let l = lum(out);
    if l > CEILING {
        out = out.map(|c| c * CEILING / l);
    }
    out.map(|c| to_srgb(c).clamp(0.0, 1.0))
}

/// The toned, blurred texture for a cover (RGBA, any size)
pub fn blurred(cover: &RgbaImage) -> RgbaImage {
    let grid = imageops::resize(cover, GRID, GRID, imageops::FilterType::Triangle);
    // Mirror the border outward so the blur has something to read past the
    // edge: edges neither darken nor streak
    let pad = GRID / 2;
    let side = GRID + 2 * pad;
    let mirror = |v: i32| -> u32 {
        let n = GRID as i32;
        let v = if v < 0 {
            -v - 1
        } else if v >= n {
            2 * n - v - 1
        } else {
            v
        };
        v.clamp(0, n - 1) as u32
    };
    let mut padded = Rgb32FImage::new(side, side);
    for y in 0..side {
        for x in 0..side {
            let p = grid.get_pixel(mirror(x as i32 - pad as i32), mirror(y as i32 - pad as i32));
            padded.put_pixel(
                x,
                y,
                Rgb(tone([
                    p[0] as f32 / 255.,
                    p[1] as f32 / 255.,
                    p[2] as f32 / 255.,
                ])),
            );
        }
    }
    let scale = BLUR as f32 / GRID as f32;
    let big_side = (side as f32 * scale) as u32;
    let big = imageops::resize(&padded, big_side, big_side, imageops::FilterType::Triangle);
    let soft = imageops::blur(&big, scale * 1.6);
    let off = (pad as f32 * scale) as u32;
    let core = imageops::crop_imm(&soft, off, off, BLUR, BLUR).to_image();
    let fine = imageops::resize(&core, TEXTURE, TEXTURE, imageops::FilterType::Triangle);

    // Down to 8 bits with a hair of triangular noise: the ground is a very
    // dark, very smooth gradient, and plain rounding would show its steps as
    // contour lines once it's stretched over a window
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let a = (seed >> 40) as u32 & 0xfff;
        let b = (seed >> 16) as u32 & 0xfff;
        (a as f32 - b as f32) / 4096.0
    };
    let mut out = RgbaImage::new(TEXTURE, TEXTURE);
    for (x, y, p) in fine.enumerate_pixels() {
        let n = noise();
        let q = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + n).round().clamp(0.0, 255.0) as u8;
        out.put_pixel(x, y, Rgba([q(p[0]), q(p[1]), q(p[2]), 255]));
    }
    out
}

fn to_render(mut rgba: RgbaImage) -> Arc<RenderImage> {
    // GPUI wants BGRA
    for p in rgba.pixels_mut() {
        p.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
}

/// A cover's ground, ready to draw
#[derive(Clone)]
pub struct Backdrop {
    /// The texture as it is, and turned upside down and mirrored
    pub layers: [Arc<RenderImage>; 2],
}

impl Backdrop {
    /// From a decoded cover (RGBA). Blocking: call it off the UI thread.
    pub fn from_cover(cover: &RgbaImage) -> Backdrop {
        let base = blurred(cover);
        let turned = imageops::flip_horizontal(&imageops::rotate180(&base));
        Backdrop {
            layers: [to_render(base), to_render(turned)],
        }
    }

    /// From what the app's art cache holds (BGRA, any size)
    pub fn from_render(image: &RenderImage) -> Option<Backdrop> {
        let size = image.size(0);
        let (w, h) = (size.width.0 as u32, size.height.0 as u32);
        let mut rgba = RgbaImage::from_raw(w, h, image.as_bytes(0)?.to_vec())?;
        for p in rgba.pixels_mut() {
            p.0.swap(0, 2);
        }
        Some(Backdrop::from_cover(&rgba))
    }
}

/// Where a layer sits at time `t` (seconds): its center's offset from the
/// area's center and its side, both in units of the area's longer side, and
/// its opacity
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub dx: f32,
    pub dy: f32,
    pub side: f32,
    pub opacity: f32,
}

/// The two layers at `t`. Periods are long and out of step with each other,
/// so the picture never visibly repeats; the fastest point moves about ten
/// points a second on a 1440-point window.
pub fn poses(t: f64) -> [Pose; 2] {
    let s = |period: f64, phase: f64| ((t / period + phase) * std::f64::consts::TAU).sin() as f32;
    [
        // The bed: opaque, always covering the window
        Pose {
            dx: 0.09 * s(101.0, 0.0),
            dy: 0.07 * s(77.0, 0.3),
            side: 1.5 + 0.07 * s(131.0, 0.15),
            opacity: 1.0,
        },
        // Its turned twin, drifting the other way and breathing
        Pose {
            dx: -0.16 * s(83.0, 0.55),
            dy: 0.13 * s(59.0, 0.8),
            side: 1.85 + 0.1 * s(97.0, 0.4),
            opacity: 0.46 + 0.14 * s(43.0, 0.2),
        },
    ]
}

impl Pose {
    /// The layer's square in an area `w`×`h`: (left, top, side)
    pub fn rect(&self, w: f32, h: f32) -> (f32, f32, f32) {
        let long = w.max(h);
        let side = self.side * long;
        (
            w / 2. + self.dx * long - side / 2.,
            h / 2. + self.dy * long - side / 2.,
            side,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth::theme::{BODY, INK, META};

    fn solid(r: u8, g: u8, b: u8) -> RgbaImage {
        RgbaImage::from_pixel(48, 48, Rgba([r, g, b, 255]))
    }

    fn lum8(p: &Rgba<u8>) -> f32 {
        luminance([p[0] as f32 / 255., p[1] as f32 / 255., p[2] as f32 / 255.])
    }

    fn hex_lum(hex: u32) -> f32 {
        luminance([
            ((hex >> 16) & 0xff) as f32 / 255.,
            ((hex >> 8) & 0xff) as f32 / 255.,
            (hex & 0xff) as f32 / 255.,
        ])
    }

    fn contrast(a: f32, b: f32) -> f32 {
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    const COVERS: [(u8, u8, u8); 10] = [
        (255, 255, 255),
        (255, 230, 0),
        (0, 255, 120),
        (255, 0, 0),
        (20, 50, 255),
        (0, 0, 0),
        (128, 128, 128),
        (255, 0, 255),
        (0, 255, 255),
        (240, 200, 180),
    ];

    #[::core::prelude::v1::test]
    fn no_cover_lifts_the_ground_past_the_ceiling() {
        for (r, g, b) in COVERS {
            let out = blurred(&solid(r, g, b));
            let max = out.pixels().map(lum8).fold(0.0f32, f32::max);
            // The dither may add a hair
            assert!(max <= CEILING + 0.006, "cover {r},{g},{b}: {max}");
            // The title and the text over it stay comfortably readable
            assert!(contrast(hex_lum(INK), max) >= 9.0, "cover {r},{g},{b}");
            assert!(contrast(hex_lum(BODY), max) >= 6.0, "cover {r},{g},{b}");
            assert!(contrast(hex_lum(META), max) >= 3.0, "cover {r},{g},{b}");
        }
    }

    #[::core::prelude::v1::test]
    fn black_art_gives_flints_ink() {
        let out = blurred(&solid(0, 0, 0));
        let p = out.get_pixel(200, 300);
        for ch in &p.0[..3] {
            // BG is 0x15 = 21
            assert!((8..=26).contains(ch), "{p:?}");
        }
    }

    #[::core::prelude::v1::test]
    fn hue_survives_and_order_holds() {
        let red = tone([0.9, 0.1, 0.1]);
        assert!(red[0] > red[1] * 1.6 && red[0] > red[2] * 1.6, "{red:?}");
        let blue = tone([0.1, 0.2, 0.9]);
        assert!(blue[2] > blue[0] * 1.4, "{blue:?}");
        let gray = tone([0.5, 0.5, 0.5]);
        assert!((gray[0] - gray[1]).abs() < 0.01 && (gray[1] - gray[2]).abs() < 0.01);
        assert!(luminance(tone([0.9, 0.9, 0.9])) > luminance(tone([0.15, 0.15, 0.15])));
    }

    #[::core::prelude::v1::test]
    fn regions_keep_their_place_and_edges_stay_lit() {
        let mut cover = RgbaImage::new(64, 64);
        for (x, _, p) in cover.enumerate_pixels_mut() {
            *p = if x < 32 {
                Rgba([220, 50, 40, 255])
            } else {
                Rgba([40, 70, 220, 255])
            };
        }
        let out = blurred(&cover);
        let left = out.get_pixel(30, 256);
        let right = out.get_pixel(480, 256);
        assert!(left[0] > left[2], "{left:?}");
        assert!(right[2] > right[0], "{right:?}");
        let corner = lum8(out.get_pixel(1, 1));
        let inner = lum8(out.get_pixel(80, 80));
        assert!((corner - inner).abs() < 0.01, "{corner} vs {inner}");
        assert_eq!(out.dimensions(), (TEXTURE, TEXTURE));
    }

    #[::core::prelude::v1::test]
    fn layers_always_cover_the_window() {
        for (w, h) in [
            (1440.0f32, 900.0f32),
            (960., 600.),
            (700., 1100.),
            (2560., 1080.),
        ] {
            let mut t = 0.0;
            while t < 1200.0 {
                for (i, pose) in poses(t).iter().enumerate() {
                    let (x, y, side) = pose.rect(w, h);
                    assert!(x <= 0. && y <= 0., "layer {i} at {t} in {w}x{h}");
                    assert!(
                        x + side >= w && y + side >= h,
                        "layer {i} at {t} in {w}x{h}"
                    );
                    assert!(pose.opacity > 0.2 && pose.opacity <= 1.0);
                }
                t += 2.9;
            }
        }
    }
}
