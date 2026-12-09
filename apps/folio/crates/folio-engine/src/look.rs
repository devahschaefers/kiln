//! Night mode's page: paper becomes a warm dark and ink a warm light, with each colour's hue
//! kept (a colour's distance from grey is kept, its lightness turned over). Done in the worker
//! on the rendered bitmap, so it costs the app nothing; ~1 ms per megapixel.

use std::sync::OnceLock;

/// Night paper and ink as sRGB (a dark warm brown-grey, and a warm off-white)
pub const PAPER: [u8; 3] = [0x23, 0x20, 0x1c];
pub const INK: [u8; 3] = [0xe6, 0xde, 0xd0];
/// How much of a colour's distance from grey is kept (a little less: saturated colours on a
/// dark page glare)
const CHROMA: i32 = 3; // out of 4

/// Lightness is turned over along a curve, so greys keep (or gain) their contrast against the
/// page: #777 text, 4.5:1 on white, is 6.3:1 on night paper
const CURVE: f32 = 1.5;

/// For each lightness 0..=255, the night grey per channel (R, G, B)
fn ramps() -> &'static [[u8; 256]; 3] {
    static R: OnceLock<[[u8; 256]; 3]> = OnceLock::new();
    R.get_or_init(|| {
        let mut r = [[0u8; 256]; 3];
        for (c, ramp) in r.iter_mut().enumerate() {
            for (l, v) in ramp.iter_mut().enumerate() {
                let (ink, paper) = (f32::from(INK[c]), f32::from(PAPER[c]));
                *v = (ink + (paper - ink) * (l as f32 / 255.).powf(CURVE)).round() as u8;
            }
        }
        r
    })
}

/// Turn BGRA pixels (opaque) into night mode's look, in place
pub fn night(bgra: &mut [u8]) {
    let ramps = ramps();
    for px in bgra.as_chunks_mut::<4>().0 {
        let (b, g, r) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        let l = ((54 * r + 183 * g + 19 * b + 128) >> 8).clamp(0, 255);
        let li = l as usize;
        let tint = |c: i32, ch: usize| (i32::from(ramps[ch][li]) + (c - l) * CHROMA / 4).clamp(0, 255) as u8;
        px[0] = tint(b, 2);
        px[1] = tint(g, 1);
        px[2] = tint(r, 0);
    }
}

/// WCAG relative luminance of an sRGB colour
pub fn luminance(c: [u8; 3]) -> f64 {
    let lin = |v: u8| {
        let v = f64::from(v) / 255.;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG contrast ratio between two colours (1 to 21)
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(rgb: [u8; 3]) -> [u8; 3] {
        let mut px = [rgb[2], rgb[1], rgb[0], 255];
        night(&mut px);
        assert_eq!(px[3], 255);
        [px[2], px[1], px[0]]
    }

    #[test]
    fn paper_turns_dark_and_ink_light() {
        assert_eq!(one([255, 255, 255]), PAPER);
        assert_eq!(one([0, 0, 0]), INK);
        let grey = one([128, 128, 128]);
        assert!(grey[0] > PAPER[0] && grey[0] < INK[0]);
    }

    #[test]
    fn text_on_the_night_page_reads_well() {
        // WCAG AAA for body text is 7:1; plain grey text (#777 on white, 4.5:1) must stay
        // readable too
        assert!(contrast(INK, PAPER) >= 11., "{}", contrast(INK, PAPER));
        for g in [0x55, 0x77, 0x99] {
            let day = contrast([g; 3], [255; 3]);
            let night = contrast(one([g; 3]), PAPER);
            assert!(night >= day, "#{g:02x}: {night:.2} at night, {day:.2} by day");
        }
    }

    #[test]
    fn colours_keep_their_hue() {
        let red = one([200, 30, 30]);
        assert!(red[0] > red[1] + 60 && red[0] > red[2] + 60, "{red:?}");
        let blue_link = one([0, 0, 238]);
        assert!(blue_link[2] > blue_link[0] && blue_link[2] > blue_link[1], "{blue_link:?}");
    }
}
