//! Colour maths on packed `0xRRGGBB` values: mixing, WCAG luminance and
//! contrast, and HSL conversion. Moved from Markify's `hearth::art`.

/// The red, green and blue channels of `0xRRGGBB`, each 0..=1
pub fn channels(color: u32) -> [f32; 3] {
    [((color >> 16) & 0xff) as f32 / 255., ((color >> 8) & 0xff) as f32 / 255., (color & 0xff) as f32 / 255.]
}

/// Channels 0..=1 (clamped) packed back into `0xRRGGBB`
pub fn pack(rgb: [f32; 3]) -> u32 {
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
    use super::{channels, contrast, hsl_to_rgb, rgb_to_hsl};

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
}
