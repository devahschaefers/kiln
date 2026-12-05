//! The lyrics page's ground: the cover, blurred until only its colors are
//! left, darkened toward Flint's ink, and set drifting.
//!
//! The blur is done once per cover on a small copy (GPUI has no blur for
//! images), and the GPU stretches the result over the window. Three copies
//! of it (two of them turned) sit over each other, each larger than the
//! window and each moving along its own slow path, so the colors wander
//! without any per-frame image work.

use gpui_kit::*;
use image::{imageops, Rgb, Rgb32FImage, Rgba, RgbaImage};
use std::sync::Arc;

/// The cover is reduced to this many pixels a side before blurring: enough
/// to keep which color sits where, too few to keep any shape
const COLOR_GRID: u32 = 20;
/// The blur is done at this size
const BLUR_SIDE: u32 = 256;
/// Side of the finished texture the GPU stretches
const TEXTURE: u32 = 640;
/// No part of the ground is brighter than this (relative luminance). White
/// text on it has a contrast of at least 1.05 / (0.075 + 0.05) ≈ 8.4.
pub const MAX_LUMINANCE: f32 = 0.075;
/// ... and none is darker than Flint's ink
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

/// Relative luminance of an sRGB color (0..=1 per channel)
#[cfg(test)]
pub fn luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * srgb_to_linear(rgb[0]) + 0.7152 * srgb_to_linear(rgb[1]) + 0.0722 * srgb_to_linear(rgb[2])
}

/// One cover color as it appears in the ground: its hue kept and made a
/// little richer, its brightness brought down under the ceiling, and lifted
/// off black so the ground never drops below the ink
pub fn tone(rgb: [f32; 3]) -> [f32; 3] {
    let lin = [srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2])];
    let lum = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
    // Richer: push each channel away from the gray of the same luminance
    let rich = lin.map(|c| (lum + (c - lum) * 1.45).max(0.0));
    let rich_lum = (0.2126 * rich[0] + 0.7152 * rich[1] + 0.0722 * rich[2]).max(1e-5);
    // Bright covers land near the ceiling, dark ones stay dark but colored
    let target = MAX_LUMINANCE * (0.34 + 0.66 * lum.sqrt()).min(1.0) * 0.92;
    let scaled = rich.map(|c| c * target / rich_lum);
    // Over the ink, so black art still gives Flint's ground
    let ink = INK.map(srgb_to_linear);
    let mut out = [0.0; 3];
    for i in 0..3 {
        out[i] = scaled[i].max(0.0) + ink[i] * 0.55;
    }
    // Saturated blues and reds carry little luminance and can clip a
    // channel; pull those back toward their own gray instead of clipping
    let peak = out.iter().cloned().fold(0.0f32, f32::max);
    let limit = 0.42;
    if peak > limit {
        let l = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
        let k = ((limit - l) / (peak - l)).clamp(0.0, 1.0);
        out = out.map(|c| l + (c - l) * k);
    }
    let l = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
    let ceiling = MAX_LUMINANCE;
    if l > ceiling {
        out = out.map(|c| c * ceiling / l);
    }
    out.map(|c| linear_to_srgb(c).clamp(0.0, 1.0))
}

/// The blurred, toned texture for a cover (RGBA in, RGBA out, `TEXTURE` a
/// side). Worked in floating point and dithered at the end: the result is a
/// very smooth, very dark gradient, and plain rounding to 8 bits would show
/// its steps as contour lines once the GPU stretches it over a window.
pub fn blurred(cover: &RgbaImage) -> RgbaImage {
    // Colors by region
    let grid = imageops::resize(cover, COLOR_GRID, COLOR_GRID, imageops::FilterType::Triangle);
    // Mirror the edges outward before blurring, so the blur has something to
    // read beyond the border and the edges don't darken or streak
    let pad = COLOR_GRID / 2;
    let side = COLOR_GRID + pad * 2;
    let mirror = |v: i32| -> u32 {
        let n = COLOR_GRID as i32;
        let v = if v < 0 { -v - 1 } else if v >= n { 2 * n - v - 1 } else { v };
        v.clamp(0, n - 1) as u32
    };
    let mut padded = Rgb32FImage::new(side, side);
    for y in 0..side {
        for x in 0..side {
            let p = grid.get_pixel(mirror(x as i32 - pad as i32), mirror(y as i32 - pad as i32));
            padded.put_pixel(x, y, Rgb(tone([p[0] as f32 / 255., p[1] as f32 / 255., p[2] as f32 / 255.])));
        }
    }
    let scale = BLUR_SIDE as f32 / COLOR_GRID as f32;
    let big_side = (side as f32 * scale) as u32;
    let big = imageops::resize(&padded, big_side, big_side, imageops::FilterType::CatmullRom);
    let soft = imageops::blur(&big, scale * 1.9);
    let off = (pad as f32 * scale) as u32;
    let core = imageops::crop_imm(&soft, off, off, BLUR_SIDE, BLUR_SIDE).to_image();
    let fine = imageops::resize(&core, TEXTURE, TEXTURE, imageops::FilterType::CatmullRom);

    // To 8 bits with a little triangular noise (at most one step either way)
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let a = (seed >> 40) as u32 & 0xfff;
        let b = (seed >> 20) as u32 & 0xfff;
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
    /// The same blurred texture three ways: as it is, a quarter turn, and
    /// upside down and mirrored
    pub layers: [Arc<RenderImage>; 3],
}

impl Backdrop {
    /// From a decoded cover (RGBA). Blocking: call off the UI thread.
    pub fn from_cover(cover: &RgbaImage) -> Backdrop {
        let base = blurred(cover);
        let turned = imageops::rotate90(&base);
        let flipped = imageops::flip_horizontal(&imageops::rotate180(&base));
        Backdrop { layers: [to_render(base), to_render(turned), to_render(flipped)] }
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
        self.layers.iter().cloned()
    }
}

/// Where one layer sits at time `t` (seconds): a square in the area's
/// coordinates (origin and side, as fractions of the area's longer side
/// around its center) and its opacity
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerPose {
    /// Center offset from the area's center, in units of its longer side
    pub dx: f32,
    pub dy: f32,
    /// Side of the square, in units of the area's longer side
    pub side: f32,
    pub opacity: f32,
}

/// The three layers' poses. Periods are long and mutually out of step, so
/// the picture never visibly repeats.
pub fn poses(t: f64) -> [LayerPose; 3] {
    let s = |period: f64, phase: f64| ((t / period + phase) * std::f64::consts::TAU).sin() as f32;
    [
        // The bed: always fully there
        LayerPose { dx: 0.10 * s(97.0, 0.0), dy: 0.08 * s(71.0, 0.25), side: 1.55 + 0.08 * s(113.0, 0.1), opacity: 1.0 },
        LayerPose { dx: 0.22 * s(61.0, 0.4), dy: 0.16 * s(83.0, 0.7), side: 1.95 + 0.12 * s(89.0, 0.6), opacity: 0.50 + 0.14 * s(47.0, 0.2) },
        LayerPose { dx: 0.26 * s(73.0, 0.9), dy: 0.20 * s(53.0, 0.15), side: 2.35 + 0.15 * s(67.0, 0.35), opacity: 0.38 + 0.14 * s(59.0, 0.8) },
    ]
}

impl LayerPose {
    /// The layer's rectangle inside an area of `w`×`h` at `origin`
    pub fn rect(&self, origin: Point<Pixels>, w: f32, h: f32) -> Bounds<Pixels> {
        let long = w.max(h);
        let side = self.side * long;
        let cx = w / 2.0 + self.dx * long;
        let cy = h / 2.0 + self.dy * long;
        Bounds { origin: point(origin.x + px(cx - side / 2.0), origin.y + px(cy - side / 2.0)), size: size(px(side), px(side)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> RgbaImage {
        RgbaImage::from_pixel(64, 64, Rgba([r, g, b, 255]))
    }

    fn lum_of(p: &Rgba<u8>) -> f32 {
        luminance([p[0] as f32 / 255., p[1] as f32 / 255., p[2] as f32 / 255.])
    }

    #[::core::prelude::v1::test]
    fn any_cover_stays_under_the_ceiling() {
        for (r, g, b) in [(255, 255, 255), (255, 240, 0), (0, 255, 120), (255, 0, 0), (30, 60, 255), (0, 0, 0), (128, 128, 128), (255, 0, 255), (0, 255, 255)] {
            let out = blurred(&solid(r, g, b));
            let max = out.pixels().map(lum_of).fold(0.0f32, f32::max);
            // The noise can add a hair
            assert!(max <= MAX_LUMINANCE + 0.012, "cover {r},{g},{b}: luminance {max}");
            // White text keeps a contrast well past 4.5
            assert!(1.05 / (max + 0.05) >= 6.0, "cover {r},{g},{b}");
        }
    }

    #[::core::prelude::v1::test]
    fn a_black_cover_gives_about_flints_ink() {
        let out = blurred(&solid(0, 0, 0));
        let p = out.get_pixel(100, 100);
        for c in &p.0[..3] {
            assert!((10..=30).contains(c), "{p:?}");
        }
    }

    #[::core::prelude::v1::test]
    fn color_survives_the_darkening() {
        let red = tone([0.9, 0.1, 0.1]);
        assert!(red[0] > red[1] * 1.8 && red[0] > red[2] * 1.8, "{red:?}");
        let blue = tone([0.1, 0.2, 0.9]);
        assert!(blue[2] > blue[0] * 1.5, "{blue:?}");
        // Gray stays gray
        let gray = tone([0.5, 0.5, 0.5]);
        assert!((gray[0] - gray[1]).abs() < 0.01 && (gray[1] - gray[2]).abs() < 0.01);
        // A brighter cover gives a brighter ground, in order
        assert!(luminance(tone([0.9, 0.9, 0.9])) > luminance(tone([0.2, 0.2, 0.2])));
    }

    #[::core::prelude::v1::test]
    fn regions_keep_their_colors_and_edges_dont_darken() {
        // Left half red, right half blue
        let mut cover = RgbaImage::new(64, 64);
        for (x, _, p) in cover.enumerate_pixels_mut() {
            *p = if x < 32 { Rgba([220, 40, 40, 255]) } else { Rgba([40, 60, 220, 255]) };
        }
        let out = blurred(&cover);
        let left = out.get_pixel(50, 320);
        let right = out.get_pixel(590, 320);
        assert!(left[0] > left[2], "{left:?}");
        assert!(right[2] > right[0], "{right:?}");
        // The corner is as bright as the middle of its side
        let corner = lum_of(out.get_pixel(1, 1));
        let inner = lum_of(out.get_pixel(100, 100));
        assert!((corner - inner).abs() < 0.02, "{corner} vs {inner}");
        assert_eq!(out.dimensions(), (TEXTURE, TEXTURE));
    }

    #[::core::prelude::v1::test]
    fn layers_always_cover_the_area() {
        let origin = point(px(0.), px(0.));
        for (w, h) in [(1440.0f32, 820.0f32), (900., 520.), (700., 1200.)] {
            let mut t = 0.0;
            while t < 900.0 {
                let p = poses(t);
                // The bed must cover everything, wherever it has drifted
                let r = p[0].rect(origin, w, h);
                assert!(r.origin.x <= px(0.) && r.origin.y <= px(0.), "{w}x{h} at {t}: {r:?}");
                assert!(r.origin.x + r.size.width >= px(w) && r.origin.y + r.size.height >= px(h), "{w}x{h} at {t}: {r:?}");
                for layer in &p[1..] {
                    let r = layer.rect(origin, w, h);
                    assert!(r.origin.x <= px(0.) && r.origin.x + r.size.width >= px(w));
                    assert!(r.origin.y <= px(0.) && r.origin.y + r.size.height >= px(h));
                    assert!(layer.opacity > 0.15 && layer.opacity < 0.75);
                }
                t += 3.7;
            }
        }
    }
}
