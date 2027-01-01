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
#[derive(Clone)]
pub struct Decoded {
    pub image: Option<Arc<RenderImage>>,
    pub color: Option<u32>,
}

const BUCKETS: [u32; 5] = [64, 128, 256, 512, 640];

/// Pixel sizes covers are decoded at: the display size at 2× rounded up
pub fn bucket(size: f32) -> u32 {
    let want = (size * 2.).ceil() as u32;
    BUCKETS.into_iter().find(|b| *b >= want).unwrap_or(640)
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

    /// Draw `art` from pictures already at hand (see [`every_size`]), so it
    /// never loads
    pub fn hold(&mut self, art: &Art, sizes: &[(u32, Decoded)]) {
        for (px, decoded) in sizes {
            self.finish(art.clone(), *px, decoded.clone(), false);
        }
    }
}

/// A picture decoded for every size a cover is drawn at (CPU only)
pub fn every_size(picture: &image::RgbaImage) -> Vec<(u32, Decoded)> {
    BUCKETS.into_iter().map(|px| (px, decode(Some(fitted(picture, px))))).collect()
}

/// A cover that's made or read on this Mac, at `px`×`px` (not on the UI's
/// thread)
pub fn generated(art: &Art, px: u32) -> Option<image::RgbaImage> {
    match art {
        Art::Generated(seed) => Some(markify_core::fixture::cover(*seed, px)),
        Art::InFile(path) => markify_core::artwork::in_file(path, px).map(|picture| fitted(&picture, px)),
        Art::LocalFiles => Some(local_files_tile(px)),
        _ => None,
    }
}

/// The Local Files tile: a folder with a note in it
fn local_files_tile(px: u32) -> image::RgbaImage {
    const TOP: [f32; 3] = [62., 124., 143.];
    const BOTTOM: [f32; 3] = [29., 62., 92.];
    const FOLDER: [f32; 3] = [240., 246., 248.];
    /// Looks this often along each side of a pixel, for smooth edges
    const LOOKS: u32 = 4;
    /// Inside a rectangle with round corners (all in parts of the tile)
    fn in_round(x: f32, y: f32, [left, top, right, bottom]: [f32; 4], r: f32) -> bool {
        let dx = (left + r - x).max(x - (right - r)).max(0.);
        let dy = (top + r - y).max(y - (bottom - r)).max(0.);
        dx * dx + dy * dy <= r * r
    }
    let folder = |x: f32, y: f32| in_round(x, y, [0.25, 0.30, 0.49, 0.50], 0.035) || in_round(x, y, [0.25, 0.365, 0.75, 0.70], 0.04);
    let note = |x: f32, y: f32| {
        let (dx, dy) = ((x - 0.468) / 0.046, (y - 0.606) / 0.038);
        dx * dx + dy * dy <= 1. || in_round(x, y, [0.494, 0.445, 0.514, 0.606], 0.008) || in_round(x, y, [0.494, 0.445, 0.572, 0.482], 0.01)
    };
    image::RgbaImage::from_fn(px, px, |i, j| {
        let mut lit = 0;
        for look in 0..LOOKS * LOOKS {
            let at = |p: u32, k: u32| (p as f32 + (k as f32 + 0.5) / LOOKS as f32) / px as f32;
            let (x, y) = (at(i, look % LOOKS), at(j, look / LOOKS));
            lit += (folder(x, y) && !note(x, y)) as u32;
        }
        let (down, lit) = ((i + j) as f32 / (2 * px) as f32, lit as f32 / (LOOKS * LOOKS) as f32);
        let channel = |c: usize| {
            let ground = TOP[c] + (BOTTOM[c] - TOP[c]) * down;
            (ground + (FOLDER[c] - ground) * lit) as u8
        };
        image::Rgba([channel(0), channel(1), channel(2), 255])
    })
}

/// Four `tiles` (each about `px / 2` square) as a 2×2 grid, `px`×`px`,
/// left to right and top to bottom. `None` unless all four are here: a grid
/// with a hole in it isn't a cover (see [`compose_mosaic`] for what's drawn
/// instead).
pub fn mosaic(tiles: &[Option<image::RgbaImage>], px: u32) -> Option<image::RgbaImage> {
    if tiles.len() < 4 || tiles.iter().take(4).any(Option::is_none) {
        return None;
    }
    let half = px / 2;
    let mut out = image::RgbaImage::from_pixel(px, px, image::Rgba([40, 40, 40, 255]));
    for (i, tile) in tiles.iter().take(4).flatten().enumerate() {
        let (x, y) = ((i as u32 % 2) * half, (i as u32 / 2) * half);
        image::imageops::replace(&mut out, tile, i64::from(x), i64::from(y));
    }
    Some(out)
}

/// Ask `fetch` for `art` at `px` and wait for it (no thread blocks on the
/// network: the cache calls back)
fn request(fetch: &Fetch, art: &Art, px: u32) -> impl std::future::Future<Output = Option<Arc<image::RgbaImage>>> + use<> {
    let (tx, rx) = futures::channel::oneshot::channel();
    let done: Done = Box::new(move |img| {
        let _ = tx.send(img);
    });
    let now = fetch(art, px, done);
    async move {
        match now {
            Some(img) => Some(img),
            None => rx.await.ok().flatten(),
        }
    }
}

/// An [`Art::Mosaic`] at `px`×`px`: its four covers fetched at half size
/// and put together once every one has arrived or failed (a slow cover
/// holds the picture back rather than being left out of it). If a cover
/// didn't load, the first one that did is drawn alone at full size, as for
/// a playlist with fewer than four albums, rather than a grid with a hole.
pub async fn compose_mosaic(fetch: Fetch, urls: Vec<String>, px: u32) -> Option<image::RgbaImage> {
    let tile_px = px.div_ceil(2);
    let one = |url: &String| Art::Urls(vec![(url.clone(), 0)]);
    let asked: Vec<_> = urls.iter().take(4).map(|url| request(&fetch, &one(url), tile_px)).collect();
    let mut tiles = Vec::with_capacity(asked.len());
    for tile in asked {
        tiles.push(tile.await.map(|img| fitted(&img, tile_px)));
    }
    if let Some(grid) = mosaic(&tiles, px) {
        return Some(grid);
    }
    let first = tiles.iter().position(Option::is_some)?;
    match request(&fetch, &one(&urls[first]), px).await {
        Some(img) => Some(fitted(&img, px)),
        None => tiles[first].as_ref().map(|tile| fitted(tile, px)),
    }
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
        let m = super::mosaic(&[tile(10), tile(20), tile(60), tile(90)], 9).unwrap();
        assert_eq!(m.dimensions(), (9, 9));
        assert_eq!(m.get_pixel(0, 0).0[0], 10);
        assert_eq!(m.get_pixel(8, 0).0[0], 20, "the second cover is top right, not under the first");
        assert_eq!(m.get_pixel(0, 8).0[0], 60);
        assert_eq!(m.get_pixel(8, 8).0[0], 90);
        assert!(super::mosaic(&[tile(10), tile(20), None, tile(90)], 9).is_none(), "no grid with a hole");
        assert!(super::mosaic(&[tile(10), tile(20), tile(60)], 9).is_none());
        assert!(super::mosaic(&[None, None, None, None], 9).is_none());
    }

    /// A fake cover cache: each URL is a gray level; `"late:<v>"` arrives
    /// from another thread after a while, `"fail"` never loads. Records what
    /// was asked for.
    fn fake_fetch(asked: std::sync::Arc<std::sync::Mutex<Vec<(String, u32)>>>) -> super::Fetch {
        std::sync::Arc::new(move |art: &markify_core::Art, px: u32, done: super::Done| {
            let markify_core::Art::Urls(urls) = art else { panic!("tiles are fetched one URL at a time") };
            let url = urls[0].0.clone();
            asked.lock().unwrap().push((url.clone(), px));
            let gray = |v: &str| std::sync::Arc::new(image::RgbaImage::from_pixel(px, px, image::Rgba([v.parse().unwrap(), 0, 0, 255])));
            if url == "fail" {
                done(None);
                None
            } else if let Some(v) = url.strip_prefix("late:") {
                let img = gray(v);
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(40));
                    done(Some(img));
                });
                None
            } else {
                Some(gray(&url))
            }
        })
    }

    fn urls(of: &[&str]) -> Vec<String> {
        of.iter().map(|s| s.to_string()).collect()
    }

    #[::core::prelude::v1::test]
    fn a_mosaic_waits_for_a_cover_that_arrives_late() {
        let asked = Default::default();
        let m = futures::executor::block_on(super::compose_mosaic(fake_fetch(asked), urls(&["10", "late:20", "60", "late:90"]), 64)).unwrap();
        assert_eq!(m.dimensions(), (64, 64));
        let at = |x, y| m.get_pixel(x, y).0[0];
        assert_eq!((at(0, 0), at(63, 0), at(0, 63), at(63, 63)), (10, 20, 60, 90), "every cover in its quadrant");
    }

    #[::core::prelude::v1::test]
    fn a_mosaic_with_a_cover_that_fails_shows_the_first_cover_whole() {
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let m = futures::executor::block_on(super::compose_mosaic(fake_fetch(asked.clone()), urls(&["fail", "late:20", "60", "fail"]), 64)).unwrap();
        assert_eq!(m.dimensions(), (64, 64));
        assert!(m.pixels().all(|p| p.0[0] == 20), "the first cover that loaded fills the square: no dark hole");
        let asked = asked.lock().unwrap();
        assert_eq!(asked[..4].iter().map(|(_, px)| *px).collect::<Vec<_>>(), [32; 4], "tiles come at half size");
        assert_eq!(asked[4], ("late:20".to_string(), 64), "the stand-in is fetched at full size, not blown up");
        // No cover at all: the slot's placeholder
        let none = futures::executor::block_on(super::compose_mosaic(fake_fetch(Default::default()), urls(&["fail"; 4]), 64));
        assert!(none.is_none());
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
