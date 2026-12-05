//! Album art, the one ornament, and the wash a cover lends its page.
//!
//! [`dominant_color`] picks a cover's character color from its pixels.
//! [`art_tint`] turns it into a [`Tint`]: the color is desaturated, darkened
//! and laid over Flint's ink ([`BG`]) faintly enough that the ground still
//! reads as ink and text keeps its contrast. The wash fades into `BG` over a
//! page header and goes no further. Controls stay blue.

use crate::theme::*;
use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::Arc;

/// How tall the header wash is before it has faded into `BG`
pub const TINT_HEIGHT: f32 = 380.;

/// Contrast `BODY` text must keep against the brightest point of a wash
/// (WCAG AAA for normal text)
pub const MIN_BODY_CONTRAST: f32 = 7.0;
/// Contrast the faint meta text (`META`) must keep: WCAG AA for large text
pub const MIN_META_CONTRAST: f32 = 3.0;

/// The wash a cover lends its page and the now-playing bar
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tint {
    /// The header's color at its top edge (fades to `BG` below)
    pub top: u32,
    /// The now-playing bar's flat ground: fainter than the header
    pub bar: u32,
}

impl Default for Tint {
    fn default() -> Self {
        Tint { top: BG, bar: BG }
    }
}

impl Tint {
    /// The header's fade from the wash into `BG`
    pub fn header_fade(&self) -> Background {
        linear_gradient(180., linear_color_stop(c(self.top), 0.), linear_color_stop(c(BG), 1.))
    }

    /// The bar's fade, from the wash at the art into `BG` at the far edge
    pub fn bar_fade(&self) -> Background {
        linear_gradient(90., linear_color_stop(c(self.bar), 0.), linear_color_stop(c(BG), 0.7))
    }
}

/// The page wash for a cover whose dominant color is `color` (0xRRGGBB)
pub fn art_tint(color: u32) -> Tint {
    let (h, s, _) = rgb_to_hsl(color);
    // Muted and dark: the hue survives, the saturation and brightness don't
    let s = (s * 0.55).min(0.38);
    let wash = hsl_to_rgb(h, s, 0.34);
    let fit = |mut amount: f32| {
        loop {
            let top = mix(BG, wash, amount);
            if amount <= 0.0
                || (contrast(BODY, top) >= MIN_BODY_CONTRAST && contrast(META, top) >= MIN_META_CONTRAST)
            {
                return top;
            }
            amount -= 0.01;
        }
    };
    Tint { top: fit(0.42), bar: fit(0.16) }
}

/// The cover's character color, from RGBA pixels: the most common color
/// bucket, weighted toward saturated colors so a red cover on a white
/// background reads as red. Near-black and near-white count only when the
/// cover has nothing else. `None` for an empty image.
pub fn dominant_color(rgba: &[u8]) -> Option<u32> {
    const BITS: u32 = 4;
    let mut buckets = vec![(0f32, [0f32; 3]); 1 << (3 * BITS)];
    let mut plain = (0f32, [0f32; 3]);
    let pixels = rgba.len() / 4;
    if pixels == 0 {
        return None;
    }
    // About 4,000 samples whatever the size
    let step = (pixels / 4096).max(1);
    for px in rgba.as_chunks::<4>().0.iter().step_by(step) {
        if px[3] < 128 {
            continue;
        }
        let rgb = [px[0] as f32, px[1] as f32, px[2] as f32];
        let color = ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | px[2] as u32;
        let (_, s, l) = rgb_to_hsl(color);
        plain.0 += 1.;
        for (sum, v) in plain.1.iter_mut().zip(rgb) {
            *sum += v;
        }
        if !(0.08..=0.92).contains(&l) {
            continue;
        }
        let key = ((px[0] as u32 >> (8 - BITS)) << (2 * BITS))
            | ((px[1] as u32 >> (8 - BITS)) << BITS)
            | (px[2] as u32 >> (8 - BITS));
        let weight = 1.0 + 3.0 * s * (1.0 - (2.0 * l - 1.0).abs());
        let b = &mut buckets[key as usize];
        b.0 += weight;
        for (sum, v) in b.1.iter_mut().zip(rgb) {
            *sum += v * weight;
        }
    }
    let best = buckets.iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    let (weight, sum) = if best.0 > 0.0 { *best } else { plain };
    if weight <= 0.0 {
        return None;
    }
    let ch = |v: f32| ((v / weight).round().clamp(0., 255.)) as u32;
    Some((ch(sum[0]) << 16) | (ch(sum[1]) << 8) | ch(sum[2]))
}

/// What a cover slot shows: the image (fading in for `.1` of 0..1 while it
/// arrives), nothing yet (still loading: a flat tile, no glyph, so the
/// glyph doesn't flash before the art), or no art at all (a faint glyph)
#[derive(Clone)]
pub enum Cover {
    Ready(Arc<RenderImage>, f32),
    Pending,
    Missing,
}

impl From<Option<Arc<RenderImage>>> for Cover {
    fn from(image: Option<Arc<RenderImage>>) -> Cover {
        match image {
            Some(i) => Cover::Ready(i, 1.),
            None => Cover::Missing,
        }
    }
}

fn cover_tile(cover: Cover, fallback: Option<u32>, size: f32, round: bool, glyph: &'static str) -> Div {
    let radius = if round { px(size / 2.) } else { px(art_radius(size)) };
    let ground = c(fallback.map(|f| mix(BG, f, 0.5)).unwrap_or(HOVER_STRONG));
    let tile = div().flex_none().size(px(size)).rounded(radius).overflow_hidden();
    match cover {
        // The ground stays under a fading image, so it never blinks to black
        Cover::Ready(image, fade) => tile
            .when(fade < 1., |d| d.bg(ground))
            .child(img(image).size(px(size)).rounded(radius).object_fit(ObjectFit::Cover).opacity(fade.clamp(0., 1.))),
        Cover::Pending => tile.bg(ground),
        Cover::Missing => tile
            .bg(ground)
            .flex()
            .items_center()
            .justify_center()
            .child(svg().path(glyph).size(px((size * 0.34).max(12.))).text_color(c(HINT))),
    }
}

/// Square cover art: the image when there is one, else a flat tile in the
/// cover's own color (or a quiet ground), with a faint note glyph when
/// there's no art at all
pub fn artwork(cover: impl Into<Cover>, fallback: Option<u32>, size: f32) -> Div {
    cover_tile(cover.into(), fallback, size, false, "icons/music.svg")
}

/// A round artist picture (the one place art isn't square)
pub fn artist_picture(cover: impl Into<Cover>, fallback: Option<u32>, size: f32) -> Div {
    cover_tile(cover.into(), fallback, size, true, "icons/user.svg")
}

// Color math (0xRRGGBB in, 0xRRGGBB out)

fn channels(color: u32) -> [f32; 3] {
    [((color >> 16) & 0xff) as f32 / 255., ((color >> 8) & 0xff) as f32 / 255., (color & 0xff) as f32 / 255.]
}

fn pack(rgb: [f32; 3]) -> u32 {
    let ch = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    (ch(rgb[0]) << 16) | (ch(rgb[1]) << 8) | ch(rgb[2])
}

/// `over` laid on `under` at `amount` (0 = `under`, 1 = `over`)
pub fn mix(under: u32, over: u32, amount: f32) -> u32 {
    let (a, b) = (channels(under), channels(over));
    let t = amount.clamp(0., 1.);
    pack([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t])
}

/// WCAG relative luminance
pub fn luminance(color: u32) -> f32 {
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let [r, g, b] = channels(color);
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// WCAG contrast ratio, 1..=21
pub fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Hue in degrees, saturation and lightness 0..=1
pub fn rgb_to_hsl(color: u32) -> (f32, f32, f32) {
    let [r, g, b] = channels(color);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.;
    if max == min {
        return (0., 0., l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2. - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6. } else { 0. }
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    (h * 60., s, l)
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> u32 {
    if s <= 0. {
        return pack([l, l, l]);
    }
    let q = if l < 0.5 { l * (1. + s) } else { l + s - l * s };
    let p = 2. * l - q;
    let hue = |mut t: f32| {
        if t < 0. {
            t += 1.;
        }
        if t > 1. {
            t -= 1.;
        }
        if t < 1. / 6. {
            p + (q - p) * 6. * t
        } else if t < 0.5 {
            q
        } else if t < 2. / 3. {
            p + (q - p) * (2. / 3. - t) * 6.
        } else {
            p
        }
    };
    let h = (h / 360.).rem_euclid(1.);
    pack([hue(h + 1. / 3.), hue(h), hue(h - 1. / 3.)])
}

#[cfg(test)]
mod tests {
    use super::{art_tint, channels, MIN_BODY_CONTRAST, MIN_META_CONTRAST, contrast, dominant_color, hsl_to_rgb, luminance, rgb_to_hsl};
    use crate::theme::*;

    /// Every corner of the color cube, the primaries' neighbours and a few
    /// real covers' colors
    fn swatches() -> Vec<u32> {
        let mut out = vec![0xffffff, 0x000000, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff];
        out.extend([0xf5d90a, 0xe8b04c, 0x1db954, 0x6f9df0, 0xd62d20, 0xfafafa, 0x0b0b0b, 0x7f7f7f, 0xc0ffee]);
        for h in (0..360).step_by(15) {
            for l in [0.2, 0.5, 0.8] {
                out.push(hsl_to_rgb(h as f32, 1.0, l));
            }
        }
        out
    }

    #[test]
    fn body_text_stays_readable_on_every_wash() {
        for color in swatches() {
            let tint = art_tint(color);
            for ground in [tint.top, tint.bar] {
                assert!(contrast(BODY, ground) >= MIN_BODY_CONTRAST, "{color:06x} → {ground:06x}: {}", contrast(BODY, ground));
                assert!(contrast(META, ground) >= MIN_META_CONTRAST, "{color:06x} → {ground:06x}");
                assert!(contrast(INK, ground) >= MIN_BODY_CONTRAST);
            }
        }
    }

    #[test]
    fn the_ground_still_reads_as_ink() {
        for color in swatches() {
            let tint = art_tint(color);
            // Dark: well under a mid grey, and close to BG
            assert!(luminance(tint.top) < 0.05, "{color:06x} → {:06x}", tint.top);
            let (_, s, l) = rgb_to_hsl(tint.top);
            assert!(l < 0.2 && s < 0.4, "{color:06x} → {:06x} s={s} l={l}", tint.top);
            assert!(luminance(tint.bar) <= luminance(tint.top) + 1e-6);
        }
    }

    #[test]
    fn the_hue_survives() {
        let red = art_tint(0xd62d20).top;
        let blue = art_tint(0x2050d0).top;
        let [rr, _, rb] = channels(red);
        let [br, _, bb] = channels(blue);
        assert!(rr > rb, "a red cover washes red: {red:06x}");
        assert!(bb > br, "a blue cover washes blue: {blue:06x}");
        // Grey covers stay neutral
        let grey = art_tint(0x808080).top;
        let (_, s, _) = rgb_to_hsl(grey);
        assert!(s < 0.01);
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((contrast(0xffffff, 0x000000) - 21.0).abs() < 0.01);
        assert!((contrast(0x777777, 0xffffff) - 4.48).abs() < 0.02);
        assert_eq!(contrast(0x123456, 0x123456), 1.0);
    }

    #[test]
    fn hsl_round_trips() {
        for color in swatches() {
            let (h, s, l) = rgb_to_hsl(color);
            let back = hsl_to_rgb(h, s, l);
            let diff = channels(color).iter().zip(channels(back)).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(diff < 0.01, "{color:06x} → {back:06x}");
        }
    }

    #[test]
    fn dominant_color_prefers_the_colorful_part() {
        // 70% white background, 30% red
        let mut pixels = Vec::new();
        for i in 0..1000 {
            let p: [u8; 4] = if i % 10 < 7 { [250, 250, 250, 255] } else { [200, 30, 30, 255] };
            pixels.extend(p);
        }
        let color = dominant_color(&pixels).unwrap();
        let [r, g, b] = channels(color);
        assert!(r > 0.6 && g < 0.3 && b < 0.3, "{color:06x}");
    }

    #[test]
    fn dominant_color_of_plain_covers() {
        let black: Vec<u8> = [0u8, 0, 0, 255].repeat(500);
        assert_eq!(dominant_color(&black), Some(0x000000));
        let grey: Vec<u8> = [120u8, 120, 120, 255].repeat(500);
        assert_eq!(dominant_color(&grey), Some(0x787878));
        assert_eq!(dominant_color(&[]), None);
        let clear: Vec<u8> = [255u8, 0, 0, 0].repeat(10);
        assert_eq!(dominant_color(&clear), None);
    }
}
