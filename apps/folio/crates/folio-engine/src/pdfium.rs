//! pdfium through pdfium-render's raw C bindings (libpdfium loaded at run time). Only ever used
//! inside a worker process: pdfium is not thread-safe, so each worker owns one library instance
//! and parallelism comes from several workers.

use crate::backend::{Outcome, PdfBackend, PdfDocument, Target};
use crate::markup::{Lifted, PageMarks, SaveError, Saved};
use crate::secret::Password;
use crate::protocol::{Dest, Link, LinkTarget, OpenError, OutlineItem, Region, RenderSpec};
use crate::text::{Glyph, PageText, GENERATED, MAX_CHARS, ROTATED, SOFT_HYPHEN};
use pdfium_render::prelude::*;
use std::io::Read;
use std::path::Path;

const FPDF_ANNOT: i32 = 0x01;
const FPDFBITMAP_BGRA: i32 = 4;
const FPDF_RENDER_TOBECONTINUED: i32 = 1;
const FPDF_RENDER_DONE: i32 = 2;
const FPDF_ERR_FILE: u64 = 2;
const FPDF_ERR_FORMAT: u64 = 3;
const FPDF_ERR_PASSWORD: u64 = 4;
const FPDF_ERR_SECURITY: u64 = 5;
/// Loaded pages a document keeps (tiles of one page reuse its parse)
const PAGE_CACHE: usize = 6;

/// PDFium reads objects lazily. A compiler rewriting the file in place can leave
/// the old cross-reference table pointing into unrelated bytes on a later render.
/// Keep small documents intact, but don't read an entire textbook per worker.
const SNAPSHOT_LIMIT: u64 = 8 << 20;

fn snapshot(path: &Path) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || !(1..=SNAPSHOT_LIMIT).contains(&meta.len()) {
        return None;
    }
    // Bound the read even if the file grows between metadata and read.
    let mut bytes = vec![0; meta.len() as usize];
    file.read_exact(&mut bytes).ok()?;
    let after = file.metadata().ok()?;
    (meta.len() == after.len() && meta.modified().ok() == after.modified().ok()).then_some(bytes)
}

pub struct Pdfium {
    b: &'static dyn PdfiumLibraryBindings,
}

impl Pdfium {
    /// Load the library at `path` and initialise it (once per process)
    pub fn load(path: &Path) -> Result<Pdfium, String> {
        let bindings = Pdfium::bind(path)?;
        // The worker lives as long as the library: leak it to a 'static
        let b: &'static dyn PdfiumLibraryBindings = Box::leak(bindings);
        unsafe { b.FPDF_InitLibrary() };
        Ok(Pdfium { b })
    }

    fn bind(path: &Path) -> Result<Box<dyn PdfiumLibraryBindings>, String> {
        pdfium_render::prelude::Pdfium::bind_to_library(path).map_err(|e| format!("can't load {}: {e}", path.display()))
    }
}

impl PdfBackend for Pdfium {
    fn open(&self, path: &str, password: Option<&Password>) -> Result<Box<dyn PdfDocument>, (OpenError, String)> {
        let b = self.b;
        let bytes = snapshot(Path::new(path));
        let password = password.map(Password::expose);
        let doc = match &bytes {
            // SAFETY: Doc owns the allocation until after Drop closes the PDFium document.
            Some(data) => unsafe { b.FPDF_LoadMemDocument64(data, password) },
            None => unsafe { b.FPDF_LoadDocument(path, password) },
        };
        if doc.is_null() {
            let code = unsafe { b.FPDF_GetLastError() };
            let e = match code {
                FPDF_ERR_FILE => {
                    if Path::new(path).exists() {
                        OpenError::Other
                    } else {
                        OpenError::NotFound
                    }
                }
                FPDF_ERR_FORMAT => OpenError::NotPdf,
                FPDF_ERR_PASSWORD => OpenError::Password,
                FPDF_ERR_SECURITY => OpenError::Security,
                _ => OpenError::Other,
            };
            return Err((e, format!("pdfium error {code}")));
        }
        let pages = unsafe { b.FPDF_GetPageCount(doc) }.max(0) as u32;
        Ok(Box::new(Doc { b, doc, _bytes: bytes, pages, loaded: Vec::new(), walk: None }))
    }

    fn save(&self, src: &Path, out: &Path, password: Option<&Password>, pages: &[(u32, PageMarks)]) -> Result<Saved, (SaveError, String)> {
        crate::pdfium_edit::save(self.b, src, out, password, pages)
    }
}

struct Doc {
    b: &'static dyn PdfiumLibraryBindings,
    doc: FPDF_DOCUMENT,
    _bytes: Option<Vec<u8>>,
    pages: u32,
    /// Most recently used last
    loaded: Vec<(u32, FPDF_PAGE)>,
    /// An outline being read, a slice at a time
    walk: Option<Walk>,
}

/// Where reading the outline has got to: what's left (bookmark, level), depth first
struct Walk {
    stack: Vec<(FPDF_BOOKMARK, u16)>,
    out: Vec<OutlineItem>,
    seen: std::collections::HashSet<usize>,
    bytes: usize,
}

impl Doc {
    fn page(&mut self, i: u32) -> Option<FPDF_PAGE> {
        if let Some(pos) = self.loaded.iter().position(|(p, _)| *p == i) {
            let e = self.loaded.remove(pos);
            self.loaded.push(e);
            return Some(e.1);
        }
        let p = unsafe { self.b.FPDF_LoadPage(self.doc, i as i32) };
        if p.is_null() {
            return None;
        }
        if self.loaded.len() >= PAGE_CACHE {
            let (_, old) = self.loaded.remove(0);
            unsafe { self.b.FPDF_ClosePage(old) };
        }
        self.loaded.push((i, p));
        Some(p)
    }
}

/// Device units per page side for FPDF_PageToDevice (it answers in whole units): page
/// fractions to 1e-5
const UNIT: i32 = 100_000;
const OUTLINE_DEPTH: u16 = 32;
const OUTLINE_ITEMS: usize = 50_000;
const PDFACTION_GOTO: u64 = 1;
const PDFACTION_URI: u64 = 3;

impl Doc {
    /// A point in page space as fractions of the page (top-left origin, rotation applied)
    fn to_fraction(&self, page: FPDF_PAGE, x: f64, y: f64) -> (f32, f32) {
        let (mut dx, mut dy) = (0, 0);
        unsafe { self.b.FPDF_PageToDevice(page, 0, 0, UNIT, UNIT, 0, x, y, &mut dx, &mut dy) };
        (dx as f32 / UNIT as f32, dy as f32 / UNIT as f32)
    }

    fn dest(&self, dest: FPDF_DEST) -> Option<Dest> {
        if dest.is_null() {
            return None;
        }
        let b = self.b;
        let page = unsafe { b.FPDFDest_GetDestPageIndex(self.doc, dest) };
        if page < 0 || page as u32 >= self.pages {
            return None;
        }
        let page = page as u32;
        let (mut hx, mut hy, mut hz) = (0, 0, 0);
        let (mut x, mut y, mut z) = (0f32, 0f32, 0f32);
        let ok = unsafe { b.FPDFDest_GetLocationInPage(dest, &mut hx, &mut hy, &mut hz, &mut x, &mut y, &mut z) };
        let y = (ok != 0 && hy != 0).then(|| {
            // Exact if the page is loaded; else as if its box started at 0 and it weren't rotated
            match self.loaded.iter().find(|(p, _)| *p == page) {
                Some(&(_, p)) => self.to_fraction(p, f64::from(x), f64::from(y)).1,
                None => self.page_size(page).map_or(0., |(_, h)| 1. - y / h.max(1.)),
            }
            .clamp(0., 1.)
        });
        Some(Dest { page, y })
    }

    fn action_target(&self, action: FPDF_ACTION) -> Option<LinkTarget> {
        if action.is_null() {
            return None;
        }
        let b = self.b;
        match unsafe { b.FPDFAction_GetType(action) } {
            PDFACTION_GOTO => self.dest(unsafe { b.FPDFAction_GetDest(self.doc, action) }).map(LinkTarget::Page),
            PDFACTION_URI => {
                let n = unsafe { b.FPDFAction_GetURIPath(self.doc, action, std::ptr::null_mut(), 0) } as usize;
                if n <= 1 || n > 64 << 10 {
                    return None;
                }
                let mut buf = vec![0u8; n];
                unsafe { b.FPDFAction_GetURIPath(self.doc, action, buf.as_mut_ptr().cast(), n as _) };
                let uri = String::from_utf8_lossy(&buf).trim_end_matches('\0').trim().to_string();
                (!uri.is_empty()).then_some(LinkTarget::Uri(uri))
            }
            _ => None,
        }
    }

    fn title(&self, bm: FPDF_BOOKMARK) -> String {
        let b = self.b;
        let n = unsafe { b.FPDFBookmark_GetTitle(bm, std::ptr::null_mut(), 0) } as usize;
        if !(2..=64 << 10).contains(&n) {
            return String::new();
        }
        let mut buf = vec![0u8; n];
        unsafe { b.FPDFBookmark_GetTitle(bm, buf.as_mut_ptr().cast(), n as _) };
        let units: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|u| *u != 0).collect();
        // Titles often carry line breaks and runs of spaces from how they were typed
        String::from_utf16_lossy(&units).split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        for (_, p) in self.loaded.drain(..) {
            unsafe { self.b.FPDF_ClosePage(p) };
        }
        unsafe { self.b.FPDF_CloseDocument(self.doc) };
    }
}

/// pdfium's pause interface with our check behind it. `repr(C)` with the interface first, so
/// pdfium's pointer to the interface is a pointer to this.
#[repr(C)]
struct Pause<'a> {
    iface: IFSDK_PAUSE,
    check: &'a dyn Fn() -> bool,
}

unsafe extern "C" fn need_to_pause(this: *mut IFSDK_PAUSE) -> FPDF_BOOL {
    // SAFETY: `this` is the `iface` field of a live `Pause` (render() below)
    let p = &*(this as *const Pause);
    (p.check)() as FPDF_BOOL
}

impl PdfDocument for Doc {
    fn title(&self) -> String {
        let b = self.b;
        let n = unsafe { b.FPDF_GetMetaText(self.doc, "Title", std::ptr::null_mut(), 0) } as usize;
        if !(4..=8 << 10).contains(&n) {
            return String::new();
        }
        let mut buf = vec![0u8; n];
        unsafe { b.FPDF_GetMetaText(self.doc, "Title", buf.as_mut_ptr().cast(), n as _) };
        let units: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|u| *u != 0).collect();
        crate::text::tidy_title(&String::from_utf16_lossy(&units))
    }

    fn page_count(&self) -> u32 {
        self.pages
    }

    fn editable(&self) -> bool {
        crate::pdfium_edit::editable(self.b, self.doc)
    }

    fn set_markup(&mut self, page: u32, marks: Option<&PageMarks>) -> Result<(), String> {
        let size = self.page_size(page).ok_or_else(|| format!("page {} has no size", page + 1))?;
        let p = self.page(page).ok_or_else(|| format!("page {} didn't load", page + 1))?;
        let r = crate::pdfium_edit::apply(self.b, self.doc, p, size, marks, false).map(|_| ());
        // Reloaded for its next render, so nothing parsed before the change is reused
        if let Some(pos) = self.loaded.iter().position(|(i, _)| *i == page) {
            let (_, p) = self.loaded.remove(pos);
            unsafe { self.b.FPDF_ClosePage(p) };
        }
        r
    }

    fn lift(&mut self, page: u32) -> Vec<Lifted> {
        let Some(p) = self.page(page) else { return Vec::new() };
        let frac = |x: f64, y: f64| self.to_fraction(p, x, y);
        crate::pdfium_edit::lift(self.b, self.doc, p, &frac)
    }

    fn page_size(&self, page: u32) -> Option<(f32, f32)> {
        let mut s = FS_SIZEF { width: 0.0, height: 0.0 };
        let ok = unsafe { self.b.FPDF_GetPageSizeByIndexF(self.doc, page as i32, &mut s) };
        (ok != 0 && s.width > 0.0 && s.height > 0.0).then_some((s.width, s.height))
    }

    fn render(&mut self, spec: &RenderSpec, t: &Target, cancelled: &dyn Fn() -> bool) -> Result<Outcome, String> {
        let b = self.b;
        let page = self.page(spec.page).ok_or_else(|| format!("page {} didn't load", spec.page + 1))?;
        let (ox, oy) = match spec.region {
            Region::Full => (0, 0),
            Region::Tile { x, y, .. } => (x, y),
        };
        unsafe {
            let bmp = b.FPDFBitmap_CreateEx(t.w as i32, t.h as i32, FPDFBITMAP_BGRA, t.ptr as *mut _, t.stride as i32);
            if bmp.is_null() {
                return Err("couldn't make a bitmap".into());
            }
            b.FPDFBitmap_FillRect(bmp, 0, 0, t.w as i32, t.h as i32, 0xFFFF_FFFF);
            let mut pause = Pause {
                iface: IFSDK_PAUSE { version: 1, NeedToPauseNow: Some(need_to_pause), user: std::ptr::null_mut() },
                check: cancelled,
            };
            let pp = &mut pause as *mut Pause as *mut IFSDK_PAUSE;
            let flags = FPDF_ANNOT;
            let mut status = b.FPDF_RenderPageBitmap_Start(
                bmp,
                page,
                -ox,
                -oy,
                spec.page_w as i32,
                spec.page_h as i32,
                i32::from(spec.rotation % 4),
                flags,
                pp,
            );
            let mut outcome = Outcome::Done;
            while status == FPDF_RENDER_TOBECONTINUED {
                if cancelled() {
                    outcome = Outcome::Cancelled;
                    break;
                }
                status = b.FPDF_RenderPage_Continue(page, pp);
            }
            b.FPDF_RenderPage_Close(page);
            b.FPDFBitmap_Destroy(bmp);
            if outcome == Outcome::Done && status != FPDF_RENDER_DONE {
                return Err(format!("page {} didn't render (status {status})", spec.page + 1));
            }
            Ok(outcome)
        }
    }

    fn outline_step(&mut self, budget: usize, slice: std::time::Duration) -> Option<Vec<OutlineItem>> {
        let b = self.b;
        let until = std::time::Instant::now() + slice;
        let mut w = match self.walk.take() {
            Some(w) => w,
            None => {
                let first = unsafe { b.FPDFBookmark_GetFirstChild(self.doc, std::ptr::null_mut()) };
                let stack = if first.is_null() { vec![] } else { vec![(first, 0u16)] };
                Walk { stack, out: Vec::new(), seen: std::collections::HashSet::new(), bytes: 0 }
            }
        };
        let mut n = 0u32;
        while let Some((bm, level)) = w.stack.pop() {
            // A malformed outline can loop
            if !w.seen.insert(bm as usize) || w.out.len() >= OUTLINE_ITEMS {
                continue;
            }
            let title = self.title(bm);
            let mut dest = self.dest(unsafe { b.FPDFBookmark_GetDest(self.doc, bm) });
            if dest.is_none() {
                if let Some(LinkTarget::Page(d)) = self.action_target(unsafe { b.FPDFBookmark_GetAction(bm) }) {
                    dest = Some(d);
                }
            }
            w.bytes += title.len() + 16;
            if w.bytes > budget {
                w.stack.clear();
                break;
            }
            w.out.push(OutlineItem { level, title, dest });
            let next = unsafe { b.FPDFBookmark_GetNextSibling(self.doc, bm) };
            if !next.is_null() {
                w.stack.push((next, level));
            }
            let child = unsafe { b.FPDFBookmark_GetFirstChild(self.doc, bm) };
            if !child.is_null() && level + 1 < OUTLINE_DEPTH {
                w.stack.push((child, level + 1));
            }
            n += 1;
            if n.is_multiple_of(16) && std::time::Instant::now() >= until && !w.stack.is_empty() {
                self.walk = Some(w);
                return None;
            }
        }
        Some(w.out)
    }

    fn links(&mut self, page_index: u32) -> Vec<Link> {
        let b = self.b;
        let Some(page) = self.page(page_index) else { return Vec::new() };
        let mut out = Vec::new();
        let mut pos: i32 = 0;
        let mut link: FPDF_LINK = std::ptr::null_mut();
        while unsafe { b.FPDFLink_Enumerate(page, &mut pos, &mut link) } != 0 && out.len() < 5000 {
            let mut r = FS_RECTF { left: 0., top: 0., right: 0., bottom: 0. };
            if unsafe { b.FPDFLink_GetAnnotRect(link, &mut r) } == 0 {
                continue;
            }
            let target = self
                .dest(unsafe { b.FPDFLink_GetDest(self.doc, link) })
                .map(LinkTarget::Page)
                .or_else(|| self.action_target(unsafe { b.FPDFLink_GetAction(link) }));
            let Some(target) = target else { continue };
            let (ax, ay) = self.to_fraction(page, f64::from(r.left), f64::from(r.top));
            let (bx, by) = self.to_fraction(page, f64::from(r.right), f64::from(r.bottom));
            let rect = [ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)];
            if rect[2] - rect[0] > 0. && rect[3] - rect[1] > 0. {
                out.push(Link { rect, target });
            }
        }
        out
    }

    fn text(&mut self, page_index: u32) -> PageText {
        match self.glyphs(page_index) {
            Some((w, h, glyphs, more)) => {
                let mut t = PageText::build(w, h, &glyphs);
                t.clipped += more;
                t
            }
            None => PageText::default(),
        }
    }

    fn glyphs(&mut self, page_index: u32) -> Option<(f32, f32, Vec<Glyph>, u32)> {
        let b = self.b;
        let (w, h) = self.page_size(page_index)?;
        let page = self.page(page_index)?;
        let tp = unsafe { b.FPDFText_LoadPage(page) };
        if tp.is_null() {
            return Some((w, h, Vec::new(), 0));
        }
        let rotation = unsafe { b.FPDFPage_GetRotation(page) }.rem_euclid(4) as f32 * std::f32::consts::FRAC_PI_2;
        let n = unsafe { b.FPDFText_CountChars(tp) }.max(0);
        let mut glyphs = Vec::with_capacity((n as usize).min(MAX_CHARS + MAX_CHARS / 4));
        let (mut drawn, mut more) = (0usize, 0u32);
        for i in 0..n {
            let u = unsafe { b.FPDFText_GetUnicode(tp, i) };
            if drawn >= MAX_CHARS {
                // Past the most a page holds: only counted, so the reader can be told
                more += u32::from(char::from_u32(u).is_some_and(|c| !c.is_whitespace()));
                continue;
            }
            // pdfium marks a hyphen it found breaking a word as 2
            let c = if u == 2 { Some('-') } else { char::from_u32(u) };
            let Some(c) = c else { continue };
            if c.is_whitespace() {
                // A space or line break, real or one pdfium inferred from a gap: it only marks
                // where words part
                let generated = unsafe { b.FPDFText_IsGenerated(tp, i) } == 1;
                glyphs.push(Glyph { c: ' ', r: [0.; 4], flags: if generated { GENERATED } else { 0 } });
                continue;
            }
            let mut r = FS_RECTF { left: 0., top: 0., right: 0., bottom: 0. };
            if unsafe { b.FPDFText_GetLooseCharBox(tp, i, &mut r) } == 0 {
                continue;
            }
            let (ax, ay) = self.to_fraction(page, f64::from(r.left), f64::from(r.top));
            let (bx, by) = self.to_fraction(page, f64::from(r.right), f64::from(r.bottom));
            let rect = [ax.min(bx) * w, ay.min(by) * h, ax.max(bx) * w, ay.max(by) * h];
            // Upright on screen once the page's own rotation is applied
            let angle = unsafe { b.FPDFText_GetCharAngle(tp, i) };
            let turn = (angle + rotation).rem_euclid(std::f32::consts::TAU);
            let upright = turn < 0.2 || turn > std::f32::consts::TAU - 0.2;
            let turn_other = (angle - rotation).rem_euclid(std::f32::consts::TAU);
            let upright = upright || turn_other < 0.2 || turn_other > std::f32::consts::TAU - 0.2;
            let breaks = if u == 2 { SOFT_HYPHEN } else { 0 };
            drawn += 1;
            glyphs.push(Glyph { c, r: rect, flags: breaks | if upright || angle < 0. { 0 } else { ROTATED } });
        }
        unsafe { b.FPDFText_ClosePage(tp) };
        Some((w, h, glyphs, more))
    }
}
