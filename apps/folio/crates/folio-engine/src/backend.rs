//! What a render worker needs from a PDF engine. pdfium implements it today ([`crate::pdfium`]);
//! another engine (hayro, once it has a text API) can replace it without touching the pool,
//! the protocol or the app.

use crate::markup::{Lifted, PageMarks, SaveError, Saved};
use crate::protocol::{Link, OpenError, OutlineItem, RenderSpec};
use crate::secret::Password;
use crate::text::PageText;

/// Where a render goes: BGRA, `stride` bytes per row
pub struct Target {
    pub ptr: *mut u8,
    pub w: u32,
    pub h: u32,
    pub stride: u32,
}

/// How a render ended
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Cancelled,
}

pub trait PdfBackend {
    /// Open `path`; `password` if the reader gave one ([`OpenError::Password`]: it needs one, or
    /// another)
    fn open(&self, path: &str, password: Option<&Password>) -> Result<Box<dyn PdfDocument>, (OpenError, String)>;
    /// Open `src` afresh, put each listed page's stamps in place of the Folio edits there (and
    /// take off the other apps' annotations it drops), write the result to `out` (which mustn't
    /// exist yet), and read it back to check it: as well protected as `src` was, or an error
    fn save(&self, src: &std::path::Path, out: &std::path::Path, password: Option<&Password>, pages: &[(u32, PageMarks)]) -> Result<Saved, (SaveError, String)> {
        let _ = (src, out, password, pages);
        Err((SaveError::Other, "this engine can't save".into()))
    }
}

pub trait PdfDocument {
    fn page_count(&self) -> u32;
    /// The title the document gives itself (its metadata), tidied; empty if none or useless
    fn title(&self) -> String {
        String::new()
    }
    /// Width and height in points, rotation applied
    fn page_size(&self, page: u32) -> Option<(f32, f32)>;
    /// Draw `spec` into `target` (already the region's size), on white. `cancelled` is polled
    /// while drawing; once it says yes the render stops and returns [`Outcome::Cancelled`].
    fn render(&mut self, spec: &RenderSpec, target: &Target, cancelled: &dyn Fn() -> bool) -> Result<Outcome, String>;
    /// Read the outline (bookmarks), depth first, at most `budget` bytes of titles, for up to
    /// `slice`: the whole outline once it's read, else `None` and the next call carries on (a
    /// big outline takes a second or more; the worker renders and answers cancels in between)
    fn outline_step(&mut self, budget: usize, slice: std::time::Duration) -> Option<Vec<OutlineItem>>;
    /// The links on `page`
    fn links(&mut self, page: u32) -> Vec<Link>;
    /// The text on `page`, laid out for reading (empty for a scanned page)
    fn text(&mut self, page: u32) -> PageText;
    /// The characters on `page` as drawn (at most `MAX_CHARS` of them, and how many more there
    /// were), with the page's size: what `text` is laid out from
    fn glyphs(&mut self, page: u32) -> Option<(f32, f32, Vec<crate::text::Glyph>, u32)>;
    /// Whether the document's permissions allow annotations to be added
    fn editable(&self) -> bool {
        true
    }
    /// Draw `marks` on `page` in place of the file's own Folio edits there, hiding the other
    /// apps' annotations it drops (`None`: the page as the file has it). Only this copy of the
    /// document changes.
    fn set_markup(&mut self, page: u32, marks: Option<&PageMarks>) -> Result<(), String> {
        let _ = (page, marks);
        Ok(())
    }
    /// The Folio edits the file holds on `page`, and other apps' annotations of those kinds
    fn lift(&mut self, page: u32) -> Vec<Lifted> {
        let _ = page;
        Vec::new()
    }
}
