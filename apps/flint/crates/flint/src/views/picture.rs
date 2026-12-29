//! A mail body's picture on screen.
//!
//! The picture comes from flint-html in slices each small enough for a GPU
//! texture. Only those in view are drawn, and only those near it are kept
//! unpacked and in the GPU's memory, so a letter of any length costs about
//! what a few screens of it do. Neighbouring slices share an edge on a whole
//! device pixel: nothing shows where one ends and the next starts.

use anyhow::{Context as _, Result};
use flint_html::picture::{Picture, Slice, SLICE_HEIGHT};
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// Rows unpacked off the UI thread, ahead of the first draw: a tall window's worth
const READY_ROWS: u32 = 3 * SLICE_HEIGHT;

/// A painted body with the images of its first screenful, made off the UI thread
pub struct ReadyPicture {
    picture: Picture,
    images: HashMap<usize, Arc<RenderImage>>,
}

impl ReadyPicture {
    pub fn new(picture: Picture) -> Result<Self> {
        let first = picture.slices.iter().enumerate().take_while(|(_, slice)| slice.top < READY_ROWS);
        let images = first.map(|(i, slice)| Ok((i, slice_image(slice)?))).collect::<Result<_>>()?;
        Ok(ReadyPicture { picture, images })
    }
}

/// The picture a body is showing, and the images of its slices near the view
pub struct ShownPicture {
    picture: Picture,
    images: RefCell<HashMap<usize, Arc<RenderImage>>>,
    unused: UnusedImages,
}

impl ShownPicture {
    pub fn new(ready: ReadyPicture, unused: &UnusedImages) -> Self {
        ShownPicture { picture: ready.picture, images: RefCell::new(ready.images), unused: unused.clone() }
    }

    /// Draw what is in view, from `origin`, each of its pixels `pixel_size`
    /// logical pixels wide
    pub fn paint(&self, origin: Point<Pixels>, pixel_size: f32, window: &mut Window) -> Result<()> {
        let placement = Placement::new(origin, pixel_size, window.scale_factor());
        let view = window.content_mask().bounds;
        let near = view.dilate(view.size.height);
        let mut images = self.images.borrow_mut();
        for (i, slice) in self.picture.slices.iter().enumerate() {
            let bounds = placement.bounds(slice);
            if bounds.intersects(&view) {
                let image = match images.get(&i) {
                    Some(image) => image.clone(),
                    None => images.entry(i).or_insert(slice_image(slice)?).clone(),
                };
                window.paint_image(bounds, bounds, Corners::default(), image, 0, false)?;
            } else if !bounds.intersects(&near) {
                self.unused.0.borrow_mut().extend(images.remove(&i));
            }
        }
        Ok(())
    }
}

impl Drop for ShownPicture {
    fn drop(&mut self) {
        self.unused.0.borrow_mut().extend(self.images.get_mut().drain().map(|(_, image)| image));
    }
}

/// Images no longer shown. GPUI keeps an image's texture until the window is
/// told to drop it, which a body going away can't do itself.
#[derive(Clone, Default)]
pub struct UnusedImages(Rc<RefCell<Vec<Arc<RenderImage>>>>);

impl UnusedImages {
    /// Free their textures. For the start of a frame: nothing of the new one
    /// is drawn yet, and the last one is done.
    pub fn free(&self, window: &mut Window) {
        for image in self.0.take() {
            if let Err(err) = window.drop_image(image) {
                log::warn!("mail image not freed: {err:#}");
            }
        }
    }
}

/// Where a picture's pixels go in the window
struct Placement {
    origin: Point<Pixels>,
    /// Logical pixels to one of the picture's
    pixel_size: f32,
}

impl Placement {
    fn new(origin: Point<Pixels>, pixel_size: f32, device_scale: f32) -> Self {
        // Shown at the size it was painted (not stretched until its next
        // render): pixel for pixel, or text would blur
        if (pixel_size * device_scale - 1.0).abs() < 0.001 {
            let whole = |p: Pixels| px((f32::from(p) * device_scale).round() / device_scale);
            return Placement { origin: point(whole(origin.x), whole(origin.y)), pixel_size: 1.0 / device_scale };
        }
        Placement { origin, pixel_size }
    }

    fn bounds(&self, slice: &Slice) -> Bounds<Pixels> {
        let corner = |x: u32, y: u32| self.origin + point(px(x as f32 * self.pixel_size), px(y as f32 * self.pixel_size));
        Bounds::from_corners(corner(slice.left, slice.top), corner(slice.left + slice.width, slice.top + slice.height))
    }
}

/// A slice as GPUI draws it: premultiplied RGBA → one straight BGRA frame
fn slice_image(slice: &Slice) -> Result<Arc<RenderImage>> {
    let mut pixels = slice.unpack()?;
    for p in pixels.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(slice.width, slice.height, pixels).context("a slice's pixels don't fill it")?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // (what `gpui::test` expands to, not gpui-kit's)
    use flint_html::{Appearance, MailDocument, RenderOptions};

    const WIDTH: f32 = 300.0;

    fn letter(lines: usize, scale: f32) -> Picture {
        let html: String = (0..lines).map(|i| format!("<p>Line {i} of a long letter</p>")).collect();
        let opts = RenderOptions { width: WIDTH, scale, fetch: None, parts: None, appearance: Appearance::Adaptive };
        MailDocument::new(&html, &opts).unwrap().paint().unwrap().picture
    }

    #[test]
    fn neighbouring_slices_share_an_edge_on_a_whole_device_pixel() {
        // Screen scale × interface zoom, whole and not
        for (device_scale, zoom) in [(1.0f32, 1.0f32), (2.0, 1.0), (2.0, 1.1), (1.25, 1.0), (1.5, 0.9), (2.0, 1.37)] {
            let picture = letter(120, device_scale * zoom);
            assert!(picture.slices.len() > 2);
            for y in [0.0, 13.3, 100.25, -1234.56, -3000.1] {
                let placement = Placement::new(point(px(20.7), px(y)), zoom / (device_scale * zoom), device_scale);
                let device = |p: Pixels| f32::from(p) * device_scale;
                let mut last: Option<Bounds<Pixels>> = None;
                for slice in &picture.slices {
                    let bounds = placement.bounds(slice);
                    for edge in [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()].map(device) {
                        assert!((edge - edge.round()).abs() < 0.01, "an edge at {edge}, scale {device_scale}, zoom {zoom}");
                    }
                    assert_eq!(device(bounds.size.height).round() as u32, slice.height, "drawn pixel for pixel");
                    if let Some(last) = last {
                        assert_eq!(device(last.bottom()).round(), device(bounds.top()).round());
                    }
                    last = Some(bounds);
                }
            }
        }
    }

    #[test]
    fn a_stretched_picture_has_no_gaps() {
        let picture = letter(120, 2.0);
        let placement = Placement::new(point(px(20.7), px(-321.4)), 0.4321, 2.0);
        for pair in picture.slices.windows(2) {
            let (above, below) = (placement.bounds(&pair[0]), placement.bounds(&pair[1]));
            assert!((above.bottom() - below.top()).abs() < px(0.001));
        }
    }

    struct Scrolled {
        picture: Option<Rc<ShownPicture>>,
        unused: UnusedImages,
        top: Pixels,
    }

    impl Render for Scrolled {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.unused.free(window);
            let (picture, top) = (self.picture.clone(), self.top);
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    if let Some(picture) = picture {
                        picture.paint(point(px(0.), top), 1.0 / window.scale_factor(), window).unwrap();
                    }
                },
            )
            .size_full()
        }
    }

    #[::gpui::test]
    fn only_slices_near_the_view_are_held_and_all_go_with_the_body(cx: &mut TestAppContext) {
        let unused = UnusedImages::default();
        let picture = Rc::new(ShownPicture::new(ReadyPicture::new(letter(600, 2.0)).unwrap(), &unused));
        let slices = picture.picture.slices.len();
        assert!(slices > 30);
        let (view, cx) = cx.add_window_view(|_, _| Scrolled { picture: Some(picture.clone()), unused: unused.clone(), top: px(0.) });
        let mut seen: HashMap<usize, Arc<RenderImage>> = HashMap::new();
        let end = -px(picture.picture.height as f32 / 2.0 - 300.0);
        let mut top = px(0.);
        while top > end {
            view.update(cx, |v, cx| {
                v.top = top;
                cx.notify();
            });
            cx.run_until_parked();
            let images = picture.images.borrow();
            assert!(!images.is_empty() && images.len() < 12, "{} of {slices} held at {top:?}", images.len());
            seen.extend(images.iter().map(|(i, image)| (*i, image.clone())));
            top -= px(400.);
        }
        assert_eq!(seen.len(), slices, "every slice was shown on the way");
        drop(picture);
        view.update(cx, |v, cx| {
            v.picture = None;
            cx.notify();
        });
        cx.run_until_parked();
        // The body went during that frame; the next one frees its last images
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let held = cx.update(|window, _| seen.values().filter(|image| window.has_image_atlas_entry(image)).count());
        assert_eq!(held, 0, "textures left behind");
    }
}
