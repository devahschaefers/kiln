//! pdfium through pdfium-render's raw C bindings (libpdfium loaded at run time). Only ever used
//! inside a worker process: pdfium is not thread-safe, so each worker owns one library instance
//! and parallelism comes from several workers.

use crate::backend::{Outcome, PdfBackend, PdfDocument, Target};
use crate::protocol::{OpenError, Region, RenderSpec};
use pdfium_render::prelude::*;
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
    fn open(&self, path: &str) -> Result<Box<dyn PdfDocument>, (OpenError, String)> {
        let b = self.b;
        let doc = unsafe { b.FPDF_LoadDocument(path, None) };
        if doc.is_null() {
            let code = unsafe { b.FPDF_GetLastError() } as u64;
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
        Ok(Box::new(Doc { b, doc, pages, loaded: Vec::new() }))
    }
}

struct Doc {
    b: &'static dyn PdfiumLibraryBindings,
    doc: FPDF_DOCUMENT,
    pages: u32,
    /// Most recently used last
    loaded: Vec<(u32, FPDF_PAGE)>,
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
    fn page_count(&self) -> u32 {
        self.pages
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
                0,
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
}
