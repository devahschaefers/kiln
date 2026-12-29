//! A body as pixels, kept in slices.
//!
//! A GPU texture is at most 16,384 pixels on a side (8,192 on some machines),
//! which a long letter passes at 2x, and the rasterizer's own limit is 65,535.
//! One buffer for the whole of a 1,500-line letter would also be some 600 MB.
//! So a body is painted a stretch at a time ([`PASS_PIXELS`]) and kept as
//! slices small enough for any texture, each packed: text packs to a few
//! hundredths of its size, and only the slices on screen need unpacking.

use anyhow::{ensure, Result};
use anyrender::recording::{GlyphRunCommand, RenderCommand, Scene};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::BaseDocument;
use kurbo::{Affine, Point};
use std::ops::Range;

/// Largest slice, in pixels
pub const SLICE_WIDTH: u32 = 4096;
pub const SLICE_HEIGHT: u32 = 1024;

/// Most pixels rasterized at once (128 MB). Mail shorter than this, nearly
/// all of it, is painted in one go.
const PASS_PIXELS: u32 = 32 << 20;

/// Most pixels a body may have: some 7,000 paragraphs at 2x, and seconds of
/// painting that hold up every other message
const MAX_PIXELS: u64 = 1 << 30;

const PACKING_LEVEL: i32 = 1;

/// One rectangle of a [`Picture`], in its pixels
pub struct Slice {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
    packed: Vec<u8>,
}

impl Slice {
    /// Its premultiplied RGBA pixels
    pub fn unpack(&self) -> Result<Vec<u8>> {
        let size = self.width as usize * self.height as usize * 4;
        let pixels = zstd::bulk::decompress(&self.packed, size)?;
        ensure!(pixels.len() == size, "a slice unpacked to {} bytes, not {size}", pixels.len());
        Ok(pixels)
    }
}

/// What a body looks like: `width × height` pixels, transparent where the
/// ground shows through
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// They cover it without gap or overlap, top to bottom, left to right
    pub slices: Vec<Slice>,
}

impl Picture {
    /// Paint a laid-out document at `scale` pixels to a CSS pixel
    pub(crate) fn of(document: &mut BaseDocument, scale: f64, width: u32, height: u32) -> Result<Picture> {
        // Whole slices, no taller than the rasterizer takes (narrow mail)
        let pass_height = (PASS_PIXELS / width.max(1) / SLICE_HEIGHT).clamp(1, u16::MAX as u32 / SLICE_HEIGHT) * SLICE_HEIGHT;
        Picture::in_passes(document, scale, width, height, pass_height)
    }

    fn in_passes(document: &mut BaseDocument, scale: f64, width: u32, height: u32, pass_height: u32) -> Result<Picture> {
        ensure!(width <= u16::MAX as u32, "{width} pixels wide is more than can be painted");
        ensure!(width as u64 * height as u64 <= MAX_PIXELS, "{width}x{height} is more than can be painted");
        let mut slices = Vec::new();
        if height <= pass_height {
            let pixels = anyrender::render_to_buffer::<VelloCpuImageRenderer, _>(
                |scene| blitz_paint::paint_scene(scene, document, scale, width, height, 0, 0),
                width,
                height,
            );
            cut(&pixels, width, 0..height, &mut slices)?;
            return Ok(Picture { width, height, slices });
        }
        let mut drawing = Scene::new();
        blitz_paint::paint_scene(&mut drawing, document, scale, width, height, 0, 0);
        for rows in spans(height, pass_height) {
            let up = Affine::translate((0.0, -(rows.start as f64)));
            let reaching = Scene { tolerance: drawing.tolerance, commands: drawing.commands.iter().filter(|c| reaches(c, &rows)).cloned().collect() };
            let pixels = anyrender::render_to_buffer::<VelloCpuImageRenderer, _>(|scene| reaching.replay(scene, up), width, rows.end - rows.start);
            cut(&pixels, width, rows, &mut slices)?;
        }
        Ok(Picture { width, height, slices })
    }

    /// All its pixels in one buffer, premultiplied RGBA (for tests and tools:
    /// a long body takes hundreds of megabytes)
    pub fn whole(&self) -> Result<Vec<u8>> {
        let row = self.width as usize * 4;
        let mut whole = vec![0; row * self.height as usize];
        for slice in &self.slices {
            let slice_row = slice.width as usize * 4;
            for (y, pixels) in slice.unpack()?.chunks_exact(slice_row).enumerate() {
                let start = (slice.top as usize + y) * row + slice.left as usize * 4;
                whole[start..start + slice_row].copy_from_slice(pixels);
            }
        }
        Ok(whole)
    }
}

/// `0..length` in spans of `most`, the last one shorter
fn spans(length: u32, most: u32) -> impl Iterator<Item = Range<u32>> {
    (0..length).step_by(most as usize).map(move |start| start..(start + most).min(length))
}

/// Cut painted rows of a body into slices
fn cut(pixels: &[u8], width: u32, rows: Range<u32>, slices: &mut Vec<Slice>) -> Result<()> {
    let row = width as usize * 4;
    for down in spans(rows.end - rows.start, SLICE_HEIGHT) {
        let band = &pixels[down.start as usize * row..down.end as usize * row];
        for across in spans(width, SLICE_WIDTH) {
            let packed = if across.end - across.start == width {
                zstd::bulk::compress(band, PACKING_LEVEL)?
            } else {
                let columns = across.start as usize * 4..across.end as usize * 4;
                let slice: Vec<u8> = band.chunks_exact(row).flat_map(|r| &r[columns.clone()]).copied().collect();
                zstd::bulk::compress(&slice, PACKING_LEVEL)?
            };
            slices.push(Slice { left: across.start, top: rows.start + down.start, width: across.end - across.start, height: down.end - down.start, packed });
        }
    }
    Ok(())
}

/// Whether a drawing command may touch some of these rows. Only text is
/// checked: it is nearly all of a long letter, and the rasterizer shapes
/// every glyph it is handed, seen or not.
fn reaches(command: &RenderCommand, rows: &Range<u32>) -> bool {
    let RenderCommand::GlyphRun(run) = command else { return true };
    let reach = glyph_reach(run);
    run.glyphs.iter().any(|g| {
        let y = (run.transform * Point::new(g.x as f64, g.y as f64)).y;
        y + reach >= rows.start as f64 && y - reach <= rows.end as f64
    })
}

/// How far from its origin a glyph of the run may paint, in pixels: several
/// times its size, as swashes and stacked marks leave their line
fn glyph_reach(run: &GlyphRunCommand) -> f64 {
    let stretch = |t: Affine| t.as_coeffs()[..4].iter().fold(0.0f64, |most, c| most.max(c.abs()));
    4.0 * run.font_size as f64 * stretch(run.transform) * run.glyph_transform.map_or(1.0, |t| stretch(t).max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, MailDocument, RenderOptions};

    #[test]
    fn spans_adjoin_and_cover_the_length() {
        for most in [1, 7, SLICE_HEIGHT, SLICE_WIDTH] {
            for length in [1, most - 1, most, most + 1, 3 * most, 72_013].into_iter().filter(|l| *l > 0) {
                let mut end = 0;
                for span in spans(length, most) {
                    assert_eq!(span.start, end, "no gap or overlap in {length} by {most}");
                    assert!(!span.is_empty() && span.end - span.start <= most);
                    end = span.end;
                }
                assert_eq!(end, length);
            }
        }
    }

    fn letter(lines: usize, width: f32, scale: f32) -> MailDocument {
        let html: String = (0..lines).map(|i| format!("<p>Line {i} of a long letter, <a href='https://example.com'>with a link</a></p>")).collect();
        MailDocument::new(&html, &RenderOptions { width, scale, fetch: None, parts: None, appearance: Appearance::Adaptive }).unwrap()
    }

    #[test]
    fn a_letter_longer_than_a_texture_is_painted_to_its_end() {
        // 1,500 lines at 2x: past the largest texture and the rasterizer's own limit
        let mut letter = letter(1500, 300.0, 2.0);
        let painted = letter.paint().unwrap();
        let picture = &painted.picture;
        assert!(picture.height > u16::MAX as u32, "{} pixels tall", picture.height);
        assert_eq!(picture.height, (painted.height * 2.0) as u32);
        let mut bottom = 0;
        for slice in &picture.slices {
            assert_eq!((slice.left, slice.top, slice.width), (0, bottom, picture.width));
            assert!(slice.height <= SLICE_HEIGHT);
            bottom += slice.height;
        }
        assert_eq!(bottom, picture.height);
        // A line comes every 68 pixels, so each slice has some (the last may
        // hold only the space under the last line)
        for slice in picture.slices.iter().filter(|s| s.height > 68) {
            let drawn = slice.unpack().unwrap().as_chunks::<4>().0.iter().any(|p| p[3] > 0);
            assert!(drawn, "nothing in the slice at {}", slice.top);
        }
        let packed: usize = picture.slices.iter().map(|s| s.packed.len()).sum();
        assert!(packed * 10 < picture.width as usize * picture.height as usize * 4, "packed into {packed} bytes");
    }

    #[test]
    fn a_long_letter_in_a_narrow_column_is_painted_in_passes_the_rasterizer_takes() {
        // So narrow that PASS_PIXELS alone would allow passes of 69,632 rows
        let picture = letter(1500, 240.0, 2.0).paint().unwrap().picture;
        assert!(picture.width == 480 && picture.height > 69_632, "{}x{}", picture.width, picture.height);
        assert_eq!(picture.slices.iter().map(|s| s.height).sum::<u32>(), picture.height);
        for slice in picture.slices.iter().filter(|s| s.height > 100) {
            assert!(slice.unpack().unwrap().iter().any(|v| *v > 0), "nothing in the slice at {}", slice.top);
        }
    }

    #[test]
    fn passes_paint_what_one_pass_does() {
        let html = "<body style='margin:0;background:linear-gradient(#fff,#36c)'><div style='border:3px solid #a33;border-radius:9px;padding:7px;overflow:hidden'>\
            <p style='font-size:40px;line-height:.8'>gjpq \u{c5}\u{c9}</p><p><i>slanted</i> <u>underlined</u></p><p style='opacity:.5'>faint</p></div></body>";
        for scale in [1.0, 1.5, 2.2] {
            let opts = RenderOptions { width: 300.0, scale, fetch: None, parts: None, appearance: Appearance::Original };
            let mut mail = MailDocument::new(html, &opts).unwrap();
            let (width, height) = ((300.0 * scale) as u32, (mail.height() * scale).ceil() as u32);
            let whole = Picture::in_passes(mail.base(), scale as f64, width, height, height).unwrap().whole().unwrap();
            // The body ends on a fraction of a pixel at some scales, and that
            // clipped last row is anti-aliased a little differently
            let compared = (height as usize - 1) * width as usize * 4;
            // Passes that end in the middle of glyphs, borders and the gradient
            for pass_height in [24, 37] {
                let passes = Picture::in_passes(mail.base(), scale as f64, width, height, pass_height).unwrap().whole().unwrap();
                let most = whole[..compared].iter().zip(&passes).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(most <= 3, "at {scale} in passes of {pass_height}, a channel differs by {most}");
            }
        }
    }

    #[test]
    fn mail_wider_than_a_slice_is_cut_across_too() {
        let html = "<body style='margin:0'><table width=2500 height=600 cellspacing=0 cellpadding=0><tr><td bgcolor='#ff0000'></td></tr></table></body>";
        let opts = RenderOptions { width: 400.0, scale: 2.0, fetch: None, parts: None, appearance: Appearance::Original };
        let picture = MailDocument::new(html, &opts).unwrap().paint().unwrap().picture;
        assert_eq!((picture.width, picture.height), (5000, 1200));
        let placed: Vec<_> = picture.slices.iter().map(|s| (s.left, s.top, s.width, s.height)).collect();
        assert_eq!(placed, [(0, 0, 4096, 1024), (4096, 0, 904, 1024), (0, 1024, 4096, 176), (4096, 1024, 904, 176)]);
        assert!(picture.whole().unwrap().as_chunks::<4>().0.iter().all(|p| *p == [255, 0, 0, 255]));
    }

    #[test]
    fn mail_too_large_to_paint_is_refused() {
        let html = "<div style='height:9000000px'>x</div>";
        let opts = RenderOptions { width: 1000.0, scale: 2.0, fetch: None, parts: None, appearance: Appearance::Adaptive };
        assert!(MailDocument::new(html, &opts).unwrap().paint().is_err());
    }
}
