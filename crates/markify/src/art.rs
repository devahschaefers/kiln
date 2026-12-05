//! Cover art for the views: decoded once per size bucket, off the UI thread,
//! and kept in memory. Each cover's dominant color is kept too, for the wash
//! its page gets (`hearth::art::art_tint`).
//!
//! Fixture covers are drawn from their seed. Real covers come through the
//! fetcher the session installs (the disk cache in `markify_core::artcache`).

use gpui_kit::*;
use markify_core::Art;
use std::collections::HashMap;
use std::sync::Arc;

/// Fetches a cover's bytes by URL (blocking; called off the UI thread)
pub type Fetch = Arc<dyn Fn(&str) -> anyhow::Result<Vec<u8>> + Send + Sync>;

enum Entry {
    Loading,
    Ready(Arc<RenderImage>),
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
    /// The image if it's ready; `true` in the second place if a load should start
    pub fn lookup(&mut self, art: &Art, size: f32) -> (Option<Arc<RenderImage>>, bool) {
        if art.is_none() {
            return (None, false);
        }
        let key = (art.clone(), bucket(size));
        match self.entries.get(&key) {
            Some(Entry::Ready(img)) => (Some(img.clone()), false),
            Some(_) => (None, false),
            None => {
                self.entries.insert(key, Entry::Loading);
                (None, true)
            }
        }
    }

    pub fn color(&self, art: &Art) -> Option<u32> {
        self.colors.get(art).copied()
    }

    pub fn loading(&self) -> usize {
        self.entries.values().filter(|e| matches!(e, Entry::Loading)).count()
    }

    pub fn finish(&mut self, art: Art, px: u32, decoded: Decoded) {
        if let Some(color) = decoded.color {
            self.colors.insert(art.clone(), color);
        }
        let entry = match decoded.image {
            Some(img) => Entry::Ready(img),
            None => Entry::Failed,
        };
        self.entries.insert((art, px), entry);
    }
}

/// Draw or fetch and decode `art` at `px`×`px` (blocking)
pub fn decode(art: &Art, px: u32, fetch: Option<&Fetch>) -> Decoded {
    let rgba = match art {
        Art::Generated(seed) => Some(markify_core::fixture::cover(*seed, px)),
        Art::Urls(_) => art.url_for(px).and_then(|url| {
            let bytes = fetch?(url).map_err(|e| log::warn!("art {url}: {e:#}")).ok()?;
            let img = image::load_from_memory(&bytes).map_err(|e| log::warn!("art {url}: {e}")).ok()?;
            Some(img.resize_to_fill(px, px, image::imageops::FilterType::Lanczos3).to_rgba8())
        }),
        Art::None => None,
    };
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
    fn buckets() {
        assert_eq!(super::bucket(26.), 64);
        assert_eq!(super::bucket(40.), 128);
        assert_eq!(super::bucket(56.), 128);
        assert_eq!(super::bucket(200.), 512);
        assert_eq!(super::bucket(1000.), 640);
    }
}
