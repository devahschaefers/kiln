//! Cover art for the views: decoded once per size bucket, off the UI thread,
//! and kept in memory. Each cover's dominant color is kept too, for the wash
//! its page gets (`hearth::art::art_tint`).
//!
//! Fixture covers are drawn from their seed. Real covers come through the
//! fetcher the session installs (live runs: `markify_core::artwork`, which
//! downloads once, keeps covers on disk and decodes at the asked size).
//!
//! A slot keeps its size from the first frame: a flat tile while the cover
//! is on its way, then the image fading in over [`FADE`], so nothing moves
//! when art streams in.

use gpui_kit::*;
use hearth::art::Cover;
use markify_core::Art;
use std::collections::HashMap;
use std::sync::Arc;

/// Asks for a cover decoded at `px`×`px` without waiting: the image now if
/// it's in memory, else `None` and `done` gets it later (from any thread, or
/// at once with `None` when there's no art). The shape of
/// `markify_core::artwork::Artwork::get`.
pub type Fetch = Arc<dyn Fn(&Art, u32, Done) -> Option<Arc<image::RgbaImage>> + Send + Sync>;
pub type Done = Box<dyn FnOnce(Option<Arc<image::RgbaImage>>) + Send>;

/// How long a cover takes to fade in once it arrives
pub const FADE: std::time::Duration = std::time::Duration::from_millis(160);

enum Entry {
    Loading,
    /// The image, and when it arrived (`None`: there from the start, no fade)
    Ready(Arc<RenderImage>, Option<std::time::Instant>),
    Failed,
}

#[derive(Default)]
pub struct ArtStore {
    entries: HashMap<(Art, u32), Entry>,
    colors: HashMap<Art, u32>,
    pub fetch: Option<Fetch>,
}

/// What a load produced
pub struct Decoded {
    pub image: Option<Arc<RenderImage>>,
    pub color: Option<u32>,
}

/// Pixel sizes covers are decoded at: the display size at 2× rounded up
pub fn bucket(size: f32) -> u32 {
    let want = (size * 2.).ceil() as u32;
    [64, 128, 256, 512, 640].into_iter().find(|b| *b >= want).unwrap_or(640)
}

impl ArtStore {
    pub fn with_fetch(fetch: Option<Fetch>) -> ArtStore {
        ArtStore { fetch, ..Default::default() }
    }

    /// What the slot shows now; `true` in the second place if a load should start
    pub fn lookup(&mut self, art: &Art, size: f32) -> (Cover, bool) {
        if art.is_none() {
            return (Cover::Missing, false);
        }
        let key = (art.clone(), bucket(size));
        match self.entries.get(&key) {
            Some(Entry::Ready(img, arrived)) => {
                let fade = arrived.map_or(1., |at| (at.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.));
                (Cover::Ready(img.clone(), fade), false)
            }
            Some(Entry::Loading) => (Cover::Pending, false),
            Some(Entry::Failed) => (Cover::Missing, false),
            None => {
                self.entries.insert(key, Entry::Loading);
                (Cover::Pending, true)
            }
        }
    }

    /// The image if it's decoded already (never starts a load)
    pub fn peek(&self, art: &Art, size: f32) -> Option<Arc<RenderImage>> {
        match self.entries.get(&(art.clone(), bucket(size)))? {
            Entry::Ready(img, _) => Some(img.clone()),
            _ => None,
        }
    }

    /// True while some cover is still fading in (the app keeps drawing)
    pub fn fading(&self) -> bool {
        self.entries.values().any(|e| matches!(e, Entry::Ready(_, Some(at)) if at.elapsed() < FADE))
    }

    pub fn color(&self, art: &Art) -> Option<u32> {
        self.colors.get(art).copied()
    }

    pub fn loading(&self) -> usize {
        self.entries.values().filter(|e| matches!(e, Entry::Loading)).count()
    }

    /// A load finished. `fade`: it took long enough that the slot was
    /// drawn empty first, so the image fades in rather than pops.
    pub fn finish(&mut self, art: Art, px: u32, decoded: Decoded, fade: bool) {
        if let Some(color) = decoded.color {
            self.colors.insert(art.clone(), color);
        }
        let entry = match decoded.image {
            Some(img) => Entry::Ready(img, fade.then(std::time::Instant::now)),
            None => Entry::Failed,
        };
        self.entries.insert((art, px), entry);
    }
}

/// Draw a generated (fixture) cover at `px`×`px`
pub fn generated(art: &Art, px: u32) -> Option<image::RgbaImage> {
    match art {
        Art::Generated(seed) => Some(markify_core::fixture::cover(*seed, px)),
        _ => None,
    }
}

/// Up to four `tiles` (each about `px / 2` square) as a 2×2 grid,
/// `px`×`px`, left to right and top to bottom. A tile that didn't load is
/// left dark; nothing loaded at all gives `None` (the slot's placeholder).
pub fn mosaic(tiles: &[Option<image::RgbaImage>], px: u32) -> Option<image::RgbaImage> {
    if tiles.iter().all(Option::is_none) {
        return None;
    }
    let half = px / 2;
    let mut out = image::RgbaImage::from_pixel(px, px, image::Rgba([40, 40, 40, 255]));
    for (i, tile) in tiles.iter().take(4).enumerate() {
        if let Some(tile) = tile {
            let (x, y) = ((i as u32 % 2) * half, (i as u32 / 2) * half);
            image::imageops::replace(&mut out, tile, i64::from(x), i64::from(y));
        }
    }
    Some(out)
}

/// A fetched cover, at exactly `px`×`px`
pub fn fitted(img: &image::RgbaImage, px: u32) -> image::RgbaImage {
    if img.dimensions() == (px, px) {
        img.clone()
    } else {
        image::DynamicImage::ImageRgba8(img.clone()).resize_to_fill(px, px, image::imageops::FilterType::Lanczos3).to_rgba8()
    }
}

/// Ready an RGBA cover for GPUI, with its dominant color (CPU only)
pub fn decode(rgba: Option<image::RgbaImage>) -> Decoded {
    let Some(rgba) = rgba else { return Decoded { image: None, color: None } };
    let color = hearth::art::dominant_color(rgba.as_raw());
    // GPUI wants BGRA
    let mut bgra = rgba;
    for p in bgra.pixels_mut() {
        p.0.swap(0, 2);
    }
    let frame = image::Frame::new(bgra);
    Decoded { image: Some(Arc::new(RenderImage::new(vec![frame]))), color }
}

#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn a_mosaic_puts_four_covers_in_a_grid() {
        let tile = |v: u8| Some(image::RgbaImage::from_pixel(5, 5, image::Rgba([v, v, v, 255])));
        let m = super::mosaic(&[tile(10), tile(20), None, tile(90)], 9).unwrap();
        assert_eq!(m.dimensions(), (9, 9));
        assert_eq!(m.get_pixel(0, 0).0[0], 10);
        assert_eq!(m.get_pixel(8, 0).0[0], 20);
        assert_eq!(m.get_pixel(0, 8).0[0], 40, "a tile that didn't load stays dark");
        assert_eq!(m.get_pixel(8, 8).0[0], 90);
        assert!(super::mosaic(&[None, None, None, None], 9).is_none());
    }

    #[::core::prelude::v1::test]
    fn buckets() {
        assert_eq!(super::bucket(26.), 64);
        assert_eq!(super::bucket(40.), 128);
        assert_eq!(super::bucket(56.), 128);
        assert_eq!(super::bucket(200.), 512);
        assert_eq!(super::bucket(1000.), 640);
    }
}
