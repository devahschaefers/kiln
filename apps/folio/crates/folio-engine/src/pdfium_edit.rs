//! Marking up with pdfium (docs/EDITING.md §3–5): each edit is a standard annotation (a Stamp
//! for text boxes and signatures; Highlight, Underline, StrikeOut, Ink, Square, Circle and Text
//! for the rest) with an appearance Folio makes: pdfium builds it from page objects appended to
//! the annotation (Stamp, Ink), or Folio writes it as content (the others). The same code draws
//! the reader's edits into a worker's copy of the document and writes them into a saved file;
//! only what happens to the file's own annotations differs (hidden in a worker's copy, removed
//! in a save). Other apps' annotations are only ever touched when the reader took one off.

use crate::finish::{self, Fault, Healed, Made};
use crate::secret::Password;
use crate::seen::{Differs, Seen};
use crate::markup::{
    appearance, content_map, quad, swap_rb, user_rect, Affine, AnnotKey, Lifted, PageMarks, PathCmd, Rgba, SaveError, Saved, Stamp, Theirs, NM_PREFIX,
    THEIRS,
};
use std::collections::BTreeSet;
use pdfium_render::prelude::*;
use std::io::Write;
use std::path::Path;

const POPUP: i32 = 16;
const FLAG_HIDDEN: i32 = 2;
const FLAG_PRINT: i32 = 4;
const FLAG_NOVIEW: i32 = 32;
/// FPDFANNOT_COLORTYPE_*
const COLOR: u32 = 0;
const INTERIOR: u32 = 1;
/// FPDF_ANNOT_APPEARANCEMODE_NORMAL
const AP_NORMAL: i32 = 0;
const OBJ_IMAGE: i32 = 3;
const FILL_WINDING: i32 = 2;
const FPDF_INCREMENTAL: u32 = 1;
const FPDF_NO_INCREMENTAL: u32 = 2;
/// Which of a file's two `/ID` strings: the one it keeps through every save
const FPDF_FILEID_PERMANENT: u32 = 0;
/// The permission bit that allows annotations (ISO 32000 table 22, bit 6)
const PERM_ANNOTATE: u64 = 1 << 5;
/// Folio's description of the edit
const KEY_META: &str = "FolioEdit";
/// In a worker's copy only: made by this worker (removed when the page's edits change), or a
/// file's own edit this worker hid
const KEY_LIVE: &str = "FolioLive";
const KEY_HID: &str = "FolioHid";
/// Device units for FPDF_DeviceToPage (it answers whole units)
const UNIT: i32 = 1_000_000;

type B = &'static dyn PdfiumLibraryBindings;

/// Null-terminated UTF-16 (pdfium's FPDF_WIDESTRING)
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn get_str(b: B, annot: FPDF_ANNOTATION, key: &str) -> String {
    let n = unsafe { b.FPDFAnnot_GetStringValue(annot, key, std::ptr::null_mut(), 0) } as usize;
    if n <= 2 || n > 16 << 20 {
        return String::new();
    }
    let mut buf = vec![0u16; n / 2];
    unsafe { b.FPDFAnnot_GetStringValue(annot, key, buf.as_mut_ptr(), n as _) };
    let end = buf.iter().position(|u| *u == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn set_str(b: B, annot: FPDF_ANNOTATION, key: &str, value: &str) -> bool {
    let w = wide(value);
    unsafe { b.FPDFAnnot_SetStringValue(annot, key, w.as_ptr()) != 0 }
}

/// Page fractions (as shown: rotation applied, top-left origin) to the page's user space
pub(crate) fn to_user(b: B, page: FPDF_PAGE) -> Affine {
    let p = |dx: i32, dy: i32| {
        let (mut x, mut y) = (0f64, 0f64);
        unsafe { b.FPDF_DeviceToPage(page, 0, 0, UNIT, UNIT, 0, dx, dy, &mut x, &mut y) };
        (x, y)
    };
    Affine::from_points(p(0, 0), p(UNIT, 0), p(0, UNIT))
}

/// An annotation on a page, as far as Folio cares
struct Found {
    index: i32,
    subtype: i32,
    /// Its `/Rect` as the file has it: left, bottom, right, top
    rect: [f32; 4],
    /// One of Folio's edits (its kind and name say so)
    folio: bool,
    /// Made by this worker (a worker's copy only)
    live: bool,
    /// Hidden by this worker (a worker's copy only)
    hid: bool,
    /// Hidden or not to be shown by its own flags
    unseen: bool,
}

/// Every annotation on a page, in index order
fn scan(b: B, page: FPDF_PAGE) -> Vec<Found> {
    let n = unsafe { b.FPDFPage_GetAnnotCount(page) };
    let mut out = Vec::new();
    for i in 0..n {
        let a = unsafe { b.FPDFPage_GetAnnot(page, i) };
        if a.is_null() {
            continue;
        }
        let subtype = unsafe { b.FPDFAnnot_GetSubtype(a) };
        let mut r = FS_RECTF { left: 0., top: 0., right: 0., bottom: 0. };
        unsafe { b.FPDFAnnot_GetRect(a, &mut r) };
        let hid = !get_str(b, a, KEY_HID).is_empty();
        let flags = unsafe { b.FPDFAnnot_GetFlags(a) };
        out.push(Found {
            index: i,
            subtype,
            rect: [r.left, r.bottom, r.right, r.top],
            folio: crate::markup::Sub::of_subtype(subtype).is_some() && get_str(b, a, "NM").starts_with(NM_PREFIX),
            live: !get_str(b, a, KEY_LIVE).is_empty(),
            hid,
            // (What this worker hid counts as shown: it's the file's)
            unseen: !hid && flags & (FLAG_HIDDEN | FLAG_NOVIEW) != 0,
        });
        unsafe { b.FPDFPage_CloseAnnot(a) };
    }
    out
}

/// Folio's annotations on a page, in index order
fn mine(b: B, page: FPDF_PAGE) -> Vec<Found> {
    scan(b, page).into_iter().filter(|f| f.folio).collect()
}

/// Another app's annotation Folio lists, and may take off
fn is_theirs(f: &Found) -> bool {
    !f.folio && !f.live && !f.unseen && THEIRS.contains(&f.subtype)
}

fn set_hidden(b: B, page: FPDF_PAGE, index: i32, hide: bool) {
    let a = unsafe { b.FPDFPage_GetAnnot(page, index) };
    if a.is_null() {
        return;
    }
    let flags = unsafe { b.FPDFAnnot_GetFlags(a) };
    unsafe { b.FPDFAnnot_SetFlags(a, if hide { flags | FLAG_HIDDEN } else { flags & !FLAG_HIDDEN }) };
    set_str(b, a, KEY_HID, if hide { "1" } else { "" });
    unsafe { b.FPDFPage_CloseAnnot(a) };
}

/// The index of the popup an annotation has (its `/Popup`), if it's on the page
fn popup_of(b: B, page: FPDF_PAGE, index: i32) -> Option<i32> {
    let a = unsafe { b.FPDFPage_GetAnnot(page, index) };
    if a.is_null() {
        return None;
    }
    let p = unsafe { b.FPDFAnnot_GetLinkedAnnot(a, "Popup") };
    unsafe { b.FPDFPage_CloseAnnot(a) };
    if p.is_null() {
        return None;
    }
    let i = (unsafe { b.FPDFAnnot_GetSubtype(p) } == POPUP).then(|| unsafe { b.FPDFPage_GetAnnotIndex(page, p) }).filter(|&i| i >= 0);
    unsafe { b.FPDFPage_CloseAnnot(p) };
    i
}

/// Put `marks` on a page in place of the Folio edits the file has there (`None`: the file's
/// as they are). In a worker's copy (`save` false) the file's own are hidden, as are the other
/// apps' annotations `marks` drops, and what this worker made before is removed; in a save the
/// file's own and the dropped ones (with their popups) are removed. Answers how many
/// annotations the page should then have.
pub(crate) fn apply(b: B, doc: FPDF_DOCUMENT, page: FPDF_PAGE, size: (f32, f32), marks: Option<&PageMarks>, save: bool) -> Result<i32, String> {
    let found = scan(b, page);
    let mut remove: BTreeSet<i32> = BTreeSet::new();
    let mut hide: BTreeSet<i32> = BTreeSet::new();
    for f in &found {
        if f.live || (save && f.folio && marks.is_some()) {
            remove.insert(f.index);
        }
        if !save && f.folio && !f.live && marks.is_some() {
            hide.insert(f.index);
        }
    }
    for k in marks.map_or(&[][..], |m| m.drop.as_slice()) {
        match found.iter().find(|f| f.index == k.index as i32 && is_theirs(f) && k.matches(f.subtype, f.rect)) {
            Some(f) if save => {
                remove.insert(f.index);
                if let Some(p) = popup_of(b, page, f.index) {
                    remove.insert(p);
                }
            }
            Some(f) => {
                hide.insert(f.index);
            }
            // Never another annotation in its place: the save stops
            None if save => return Err(format!("an annotation to take off (#{}) isn't on the page as it was", k.index)),
            None => {}
        }
    }
    if !save {
        // Shown again: what this worker hid that's no longer to be hidden
        for f in found.iter().filter(|f| !f.live) {
            let want = hide.contains(&f.index);
            if want != f.hid {
                set_hidden(b, page, f.index, want);
            }
        }
    }
    // From the last index down, so the others' indices hold
    for &i in remove.iter().rev() {
        unsafe { b.FPDFPage_RemoveAnnot(page, i) };
    }
    let user = to_user(b, page);
    let stamps = marks.map_or(&[][..], |m| m.stamps.as_slice());
    for s in stamps {
        create(b, doc, page, size, &user, s, !save)?;
    }
    Ok(found.len() as i32 - remove.len() as i32 + stamps.len() as i32)
}

fn rgba_of(c: u32) -> (u32, u32, u32, u32) {
    (c >> 24, (c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff)
}

/// One stamp on a page whose shown size is `size` points
fn create(b: B, doc: FPDF_DOCUMENT, page: FPDF_PAGE, size: (f32, f32), user: &Affine, s: &Stamp, live: bool) -> Result<(), String> {
    if !s.nm.starts_with(NM_PREFIX) {
        return Err(format!("not a Folio name: {}", s.nm));
    }
    let r = user_rect(s.rect, user);
    let map = content_map(s.rect, size.0, size.1, user);
    let annot = unsafe { b.FPDFPage_CreateAnnot(page, s.sub.subtype()) };
    if annot.is_null() {
        return Err("pdfium couldn't make an annotation".into());
    }
    let rect = FS_RECTF { left: r[0] as f32, top: r[3] as f32, right: r[2] as f32, bottom: r[1] as f32 };
    unsafe { b.FPDFAnnot_SetRect(annot, &rect) };
    let mut ok = true;
    // What other apps read the annotation by: its colours and border, then its geometry. All
    // before its appearance (pdfium won't set a colour once there is one).
    unsafe {
        if let Some(c) = s.fill {
            let (r, g, bl, _) = rgba_of(c);
            ok &= b.FPDFAnnot_SetColor(annot, INTERIOR, r, g, bl, rgba_of(s.color).3) != 0;
        }
        if s.color != 0 {
            let (r, g, bl, a) = rgba_of(s.color);
            ok &= b.FPDFAnnot_SetColor(annot, COLOR, r, g, bl, a) != 0;
        }
        if s.width > 0. {
            ok &= b.FPDFAnnot_SetBorder(annot, 0., 0., s.width) != 0;
        }
    }
    for q in &s.quads {
        let q = quad(*q, user);
        let qp = FS_QUADPOINTSF { x1: q[0], y1: q[1], x2: q[2], y2: q[3], x3: q[4], y3: q[5], x4: q[6], y4: q[7] };
        ok &= unsafe { b.FPDFAnnot_AppendAttachmentPoints(annot, &qp) } != 0;
    }
    for stroke in s.ink.iter().filter(|k| !k.is_empty()) {
        let pts: Vec<FS_POINTF> = stroke
            .iter()
            .map(|&(x, y)| {
                let (x, y) = map.apply(f64::from(x), f64::from(y));
                FS_POINTF { x: x as f32, y: y as f32 }
            })
            .collect();
        ok &= unsafe { b.FPDFAnnot_AddInkStroke(annot, pts.as_ptr(), pts.len()) } >= 0;
    }
    if !s.sub.takes_objects() {
        // The look written as content (pdfium gives the form the annotation's rect as its box
        // and a graphics state `GS` with `/CA` when that's under 1)
        let gs = s.color != 0 && rgba_of(s.color).3 < 255;
        let ap = wide(&appearance(&s.paths, &map, gs));
        ok &= unsafe { b.FPDFAnnot_SetAP(annot, AP_NORMAL, ap.as_ptr()) } != 0;
    }
    for p in s.paths.iter().filter(|_| s.sub.takes_objects()) {
        let pt = |x: f32, y: f32| {
            let (x, y) = map.apply(f64::from(x), f64::from(y));
            (x as f32, y as f32)
        };
        let Some(PathCmd::Move(x0, y0)) = p.cmds.first().copied() else { continue };
        let (x0, y0) = pt(x0, y0);
        let obj = unsafe { b.FPDFPageObj_CreateNewPath(x0, y0) };
        if obj.is_null() {
            ok = false;
            continue;
        }
        for c in &p.cmds[1..] {
            unsafe {
                match *c {
                    PathCmd::Move(x, y) => {
                        let (x, y) = pt(x, y);
                        b.FPDFPath_MoveTo(obj, x, y);
                    }
                    PathCmd::Line(x, y) => {
                        let (x, y) = pt(x, y);
                        b.FPDFPath_LineTo(obj, x, y);
                    }
                    PathCmd::Cubic(x1, y1, x2, y2, x3, y3) => {
                        let ((x1, y1), (x2, y2), (x3, y3)) = (pt(x1, y1), pt(x2, y2), pt(x3, y3));
                        b.FPDFPath_BezierTo(obj, x1, y1, x2, y2, x3, y3);
                    }
                    PathCmd::Close => {
                        b.FPDFPath_Close(obj);
                    }
                };
            }
        }
        unsafe {
            if let Some(c) = p.fill {
                let (r, g, bl, a) = rgba_of(c);
                b.FPDFPageObj_SetFillColor(obj, r, g, bl, a);
            }
            if let Some((c, w)) = p.stroke {
                let (r, g, bl, a) = rgba_of(c);
                b.FPDFPageObj_SetStrokeColor(obj, r, g, bl, a);
                // Content is in points and the map keeps lengths (a turn at most)
                b.FPDFPageObj_SetStrokeWidth(obj, w);
                b.FPDFPageObj_SetLineCap(obj, 1);
                b.FPDFPageObj_SetLineJoin(obj, 1);
            }
            b.FPDFPath_SetDrawMode(obj, if p.fill.is_some() { FILL_WINDING } else { 0 }, i32::from(p.stroke.is_some()));
            if b.FPDFAnnot_AppendObject(annot, obj) == 0 {
                b.FPDFPageObj_Destroy(obj);
                ok = false;
            }
        }
    }
    if let Some(img) = s.image.as_ref().filter(|i| i.is_valid() && s.sub.takes_objects()) {
        ok &= add_image(b, doc, page, annot, img, s, size, &map);
    }
    unsafe { b.FPDFAnnot_SetFlags(annot, FLAG_PRINT) };
    let named = set_str(b, annot, "NM", &s.nm) && set_str(b, annot, "Contents", &s.contents) && set_str(b, annot, KEY_META, &s.meta);
    if live {
        set_str(b, annot, KEY_LIVE, "1");
    }
    unsafe { b.FPDFPage_CloseAnnot(annot) };
    if ok && named {
        Ok(())
    } else {
        Err(format!("pdfium couldn't draw all of {}", s.nm))
    }
}

/// The stamp's image, filling its rect
#[allow(clippy::too_many_arguments)]
fn add_image(b: B, doc: FPDF_DOCUMENT, mut page: FPDF_PAGE, annot: FPDF_ANNOTATION, img: &Rgba, s: &Stamp, size: (f32, f32), map: &Affine) -> bool {
    unsafe {
        let bmp = b.FPDFBitmap_Create(img.w as i32, img.h as i32, 1);
        if bmp.is_null() {
            return false;
        }
        let stride = b.FPDFBitmap_GetStride(bmp) as usize;
        let buf = b.FPDFBitmap_GetBuffer(bmp) as *mut u8;
        let row = img.w as usize * 4;
        for y in 0..img.h as usize {
            let dst = std::slice::from_raw_parts_mut(buf.add(y * stride), row);
            dst.copy_from_slice(&img.px[y * row..(y + 1) * row]);
            swap_rb(dst);
        }
        let obj = b.FPDFPageObj_NewImageObj(doc);
        let mut ok = !obj.is_null() && b.FPDFImageObj_SetBitmap(&mut page, 1, obj, bmp) != 0;
        b.FPDFBitmap_Destroy(bmp);
        if !ok {
            if !obj.is_null() {
                b.FPDFPageObj_Destroy(obj);
            }
            return false;
        }
        // The unit square (image space: y up) onto the rect (content points: y down)
        let (rw, rh) = ((s.rect[2] - s.rect[0]) * size.0, (s.rect[3] - s.rect[1]) * size.1);
        let unit = Affine { a: f64::from(rw), b: 0., c: 0., d: -f64::from(rh), e: 0., f: f64::from(rh) };
        let m = unit.then(map);
        b.FPDFPageObj_SetMatrix(obj, &FS_MATRIX { a: m.a as f32, b: m.b as f32, c: m.c as f32, d: m.d as f32, e: m.e as f32, f: m.f as f32 });
        if b.FPDFAnnot_AppendObject(annot, obj) == 0 {
            b.FPDFPageObj_Destroy(obj);
            ok = false;
        }
        ok
    }
}

/// The Folio edits a file holds on a page (not this worker's own), and the other apps'
/// annotations Folio lists (shown, of the kinds in [`THEIRS`])
pub(crate) fn lift(b: B, doc: FPDF_DOCUMENT, page: FPDF_PAGE, frac: &dyn Fn(f64, f64) -> (f32, f32)) -> Vec<Lifted> {
    let mut out = Vec::new();
    for f in scan(b, page).into_iter().filter(|f| (f.folio && !f.live) || is_theirs(f)) {
        let a = unsafe { b.FPDFPage_GetAnnot(page, f.index) };
        if a.is_null() {
            continue;
        }
        let r = f.rect;
        let (ax, ay) = frac(f64::from(r[0]), f64::from(r[3]));
        let (bx, by) = frac(f64::from(r[2]), f64::from(r[1]));
        let rect = [ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)];
        let item = if f.folio {
            let image = if f.subtype == crate::markup::Sub::Stamp.subtype() { image_of(b, doc, page, a) } else { None };
            let mut meta = get_str(b, a, KEY_META);
            // Other editors update the standard note text without knowing Folio's metadata.
            if f.subtype == crate::markup::Sub::Note.subtype() {
                if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&meta) {
                    if value["kind"] == "note" && value["v"] == 1 && value["text"].is_string() {
                        value["text"] = get_str(b, a, "Contents").into();
                        meta = value.to_string();
                    }
                }
            }
            Lifted { nm: get_str(b, a, "NM"), rect, meta, image, theirs: None }
        } else {
            let key = AnnotKey { index: f.index as u32, subtype: f.subtype, rect: f.rect };
            Lifted { nm: String::new(), rect, meta: String::new(), image: None, theirs: Some(Theirs { key, contents: get_str(b, a, "Contents") }) }
        };
        unsafe { b.FPDFPage_CloseAnnot(a) };
        out.push(item);
    }
    out
}

/// A stamp's image at its own resolution, alpha kept
fn image_of(b: B, doc: FPDF_DOCUMENT, page: FPDF_PAGE, annot: FPDF_ANNOTATION) -> Option<Rgba> {
    unsafe {
        let n = b.FPDFAnnot_GetObjectCount(annot);
        let obj = (0..n).map(|i| b.FPDFAnnot_GetObject(annot, i)).find(|o| !o.is_null() && b.FPDFPageObj_GetType(*o) == OBJ_IMAGE)?;
        let (mut pw, mut ph) = (0u32, 0u32);
        if b.FPDFImageObj_GetImagePixelSize(obj, &mut pw, &mut ph) == 0 || pw == 0 || ph == 0 || pw > 8192 || ph > 8192 {
            return None;
        }
        // Rendered with its mask at one pixel per image pixel (the rendering follows the
        // object's matrix: set to the pixel size for the read, then put back; the annotation's
        // appearance isn't rewritten)
        let mut keep = FS_MATRIX { a: 0., b: 0., c: 0., d: 0., e: 0., f: 0. };
        b.FPDFPageObj_GetMatrix(obj, &mut keep);
        b.FPDFPageObj_SetMatrix(obj, &FS_MATRIX { a: pw as f32, b: 0., c: 0., d: ph as f32, e: 0., f: 0. });
        let bmp = b.FPDFImageObj_GetRenderedBitmap(doc, page, obj);
        b.FPDFPageObj_SetMatrix(obj, &keep);
        if bmp.is_null() {
            return None;
        }
        let (w, h) = (b.FPDFBitmap_GetWidth(bmp).max(0) as u32, b.FPDFBitmap_GetHeight(bmp).max(0) as u32);
        let stride = b.FPDFBitmap_GetStride(bmp) as usize;
        let fmt = b.FPDFBitmap_GetFormat(bmp);
        let src = b.FPDFBitmap_GetBuffer(bmp) as *const u8;
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        if fmt == 4 && !src.is_null() {
            for y in 0..h as usize {
                let row = std::slice::from_raw_parts(src.add(y * stride), w as usize * 4);
                px.extend_from_slice(row);
            }
            swap_rb(&mut px);
        }
        b.FPDFBitmap_Destroy(bmp);
        let r = Rgba { w, h, px: std::sync::Arc::new(px) };
        r.is_valid().then_some(r)
    }
}

/// Whether a document allows annotations: unencrypted, or its permissions say so
// (`c_ulong`: 32 bits on Windows, 64 elsewhere)
#[allow(clippy::unnecessary_cast)]
pub(crate) fn editable(b: B, doc: FPDF_DOCUMENT) -> bool {
    unsafe { b.FPDF_GetSecurityHandlerRevision(doc) == -1 || (b.FPDF_GetDocPermissions(doc) as u64) & PERM_ANNOTATE != 0 }
}

/// A damaged file bigger than this is written by way of the disk
const MOST_IN_MEMORY: usize = 256 << 20;

/// Where pdfium's own copy goes until it's put right
enum Raw {
    /// Memory, always so for a protected file: pdfium leaves its metadata open, which is never to
    /// lie on a disk
    Memory(Vec<u8>),
    /// Beside the document, where the saved file goes too
    File(std::fs::File),
}

/// pdfium's file-writing interface over a `Raw`. `repr(C)` with the interface first, so
/// pdfium's pointer to the interface is a pointer to this.
#[repr(C)]
struct Writer<'a> {
    iface: FPDF_FILEWRITE,
    /// What an update starts with, not kept: the original's own bytes
    base: &'a [u8],
    seen: usize,
    to: Raw,
    failed: Option<Fault>,
}

impl Writer<'_> {
    fn take(&mut self, mut bytes: &[u8]) -> Result<(), Fault> {
        let still = &self.base[self.seen..];
        if !still.is_empty() {
            let (same, rest) = bytes.split_at(bytes.len().min(still.len()));
            if !still.starts_with(same) {
                return Err(Fault::Update("what pdfium wrote doesn't start with the original".into()));
            }
            self.seen += same.len();
            bytes = rest;
        }
        let io = |e: String| Fault::Io(e);
        match &mut self.to {
            Raw::Memory(v) => {
                v.try_reserve(bytes.len()).map_err(|e| io(e.to_string()))?;
                v.extend_from_slice(bytes);
            }
            Raw::File(f) => f.write_all(bytes).map_err(|e| io(e.to_string()))?,
        }
        Ok(())
    }
}

unsafe extern "C" fn write_block(this: *mut FPDF_FILEWRITE, data: *const std::ffi::c_void, size: std::ffi::c_ulong) -> std::ffi::c_int {
    // SAFETY: `this` is the `iface` field of a live `Writer` (write() below)
    let w = &mut *(this as *mut Writer);
    if size == 0 {
        return 1;
    }
    match w.take(std::slice::from_raw_parts(data as *const u8, size as usize)) {
        Ok(()) => 1,
        Err(e) => {
            w.failed = Some(e);
            0
        }
    }
}

/// Open `path` (not always UTF-8) as a pdfium document
fn load(b: B, path: &Path, password: Option<&Password>) -> Result<FPDF_DOCUMENT, String> {
    use std::os::fd::AsRawFd;
    let password = password.map(Password::expose);
    let (doc, _keep) = match path.to_str() {
        Some(p) => (unsafe { b.FPDF_LoadDocument(p, password) }, None),
        None => {
            let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let dir = if cfg!(target_os = "linux") { "/proc/self/fd" } else { "/dev/fd" };
            (unsafe { b.FPDF_LoadDocument(&format!("{dir}/{}", f.as_raw_fd()), password) }, Some(f))
        }
    };
    if doc.is_null() {
        return Err(format!("pdfium error {}", unsafe { b.FPDF_GetLastError() }));
    }
    Ok(doc)
}

/// How a document is protected, to compare what was written with what it came from
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lock {
    /// The security handler's revision (-1: not encrypted)
    revision: i32,
    /// It doesn't open without a password
    asks: bool,
    /// What the password allows (a user's rights, or everything for the owner)
    permissions: u32,
}

impl Lock {
    fn of(b: B, doc: FPDF_DOCUMENT, path: &Path, password: Option<&Password>) -> Lock {
        #[allow(clippy::unnecessary_cast)]
        let permissions = unsafe { b.FPDF_GetDocPermissions(doc) } as u32;
        let revision = unsafe { b.FPDF_GetSecurityHandlerRevision(doc) };
        let asks = password.is_some()
            && match load(b, path, None) {
                Ok(open) => {
                    unsafe { b.FPDF_CloseDocument(open) };
                    false
                }
                Err(_) => true,
            };
        Lock { revision, asks, permissions }
    }
}

/// Whether the file says which it is (`/ID`). Without one pdfium makes one up when it writes the
/// whole file, and new keys with it, from the one password it was given.
fn identified(b: B, doc: FPDF_DOCUMENT) -> bool {
    unsafe { b.FPDF_GetFileIdentifier(doc, FPDF_FILEID_PERMANENT, std::ptr::null_mut(), 0) > 1 }
}

/// Whether the document is signed, or has a place to sign. (pdfium lists no signature that's a
/// field within a field, nor one that isn't a field: a look at the bytes finds those.)
fn signed(b: B, doc: FPDF_DOCUMENT, original: &[u8]) -> bool {
    unsafe { b.FPDF_GetSignatureCount(doc) > 0 || finish::may_be_signed(original) }
}

/// How a save is written: each is tried only if what's before it can't be a correct file
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// Folio's own objects, appended: every byte of the original stays
    Update,
    /// Whatever pdfium wrote again as well (Folio can't tell which objects its work is in)
    UpdateAll,
    /// The whole file anew
    Whole,
}

/// Why a try came to nothing, and whether another way might do
struct Failed {
    again: bool,
    /// Nothing went wrong: this file isn't for this way
    passed: bool,
    /// Metadata that lay open was newer than the encrypted copy that took its place
    newer: bool,
    error: SaveError,
    why: String,
}

fn stop(error: SaveError, why: impl Into<String>) -> Failed {
    Failed { again: false, passed: false, newer: false, error, why: why.into() }
}

fn retry(error: SaveError, why: impl Into<String>) -> Failed {
    Failed { again: true, passed: false, newer: false, error, why: why.into() }
}

impl From<Fault> for Failed {
    fn from(f: Fault) -> Failed {
        match f {
            Fault::Protection(why) => retry(SaveError::Protected, why),
            Fault::Update(why) | Fault::Broken(why) => retry(SaveError::Verify, why),
            Fault::Io(why) => stop(SaveError::Write, why),
        }
    }
}

/// Folio's own reading and writing of a file that can hold anything at all: should it panic after
/// all, that way of saving failed, and the worker goes on
fn guarded<T>(f: impl FnOnce() -> Result<T, Fault>) -> Result<T, Fault> {
    let f = || {
        // Tests' look at that (never set in a real run)
        assert!(std::env::var_os("FOLIO_SAVE_FAULT").is_none_or(|v| v != "panic"), "asked to");
        f()
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(Fault::Broken("Folio's writer stopped".into())))
}

/// Write `src` with each listed page's stamps to `out` and check what was written
pub(crate) fn save(b: B, src: &Path, out: &Path, password: Option<&Password>, pages: &[(u32, PageMarks)]) -> Result<Saved, (SaveError, String)> {
    // Scripts' look at edits made while a save is written (never set in a real run)
    let slow = std::env::var("FOLIO_SAVE_FAULT").ok().and_then(|v| v.strip_prefix("slow").map(|ms| ms.trim_start_matches(':').parse().unwrap_or(1500)));
    if let Some(ms) = slow {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    // The first thing that went wrong is what's told
    let mut first: Option<(SaveError, String)> = None;
    let mut ways = [How::Update, How::UpdateAll, How::Whole].into_iter();
    let mut heal = true;
    let mut next = ways.next();
    while let Some(how) = next {
        // Only what this save made is ever removed
        let mut made = false;
        let e = match attempt(b, src, out, password, pages, (how, heal), &mut made) {
            Ok(saved) => return Ok(saved),
            Err(e) => e,
        };
        if made {
            let _ = std::fs::remove_file(out);
        }
        log::info!("not saved this way: {}", e.why);
        if !e.again {
            // (A file that's never to be written whole fails for what went wrong before)
            return Err(match first {
                Some(first) if e.passed => first,
                Some((_, before)) => (e.error, format!("{} (before that: {before})", e.why)),
                None => (e.error, e.why),
            });
        }
        if e.newer {
            // (Once more, leaving the metadata as it is)
            heal = false;
            continue;
        }
        next = ways.next();
        if !e.passed {
            first.get_or_insert((e.error, e.why));
        }
    }
    Err(first.unwrap_or((SaveError::Other, "there's no way to write it".into())))
}

/// What was written, to hold it against
struct Written {
    made: Made,
    /// The original from its first byte on is what the file starts with, whatever comes before
    /// its header
    from_start: bool,
    pages: i32,
    /// How many annotations each listed page should have
    expect: Vec<i32>,
    /// All that's in the document with the edits in it, and what the save did to it on purpose
    seen: Seen,
    healed: Healed,
}

fn attempt(b: B, src: &Path, out: &Path, password: Option<&Password>, pages: &[(u32, PageMarks)], (how, heal): (How, bool), made: &mut bool) -> Result<Saved, Failed> {
    let original = std::fs::File::open(src).and_then(|f| map(&f)).map_err(|e| stop(SaveError::Open, e.to_string()))?;
    let doc = load(b, src, password).map_err(|e| stop(SaveError::Open, e))?;
    let lock = Lock::of(b, doc, src, password);
    let written = write(b, doc, &original, out, pages, &lock, (how, heal), made);
    unsafe { b.FPDF_CloseDocument(doc) };
    let written = written?;
    verify(b, &original, out, password, &lock, pages, &written)?;
    // How long it is, checked again just before it's put in place (save::commit)
    match std::fs::metadata(out) {
        Ok(m) if m.len() > 0 => Ok(Saved { incremental: written.made != Made::Whole, bytes: m.len() }),
        r => Err(stop(SaveError::Verify, r.map_or_else(|e| e.to_string(), |_| "what was written is empty".into()))),
    }
}

/// A new file only its owner can read: the original's mode goes on just before the rename (a
/// private document never sits open to others, nor if this is cut short)
fn new_file(out: &Path, made: &mut bool) -> Result<std::fs::File, Failed> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(out).map_err(|e| stop(SaveError::Write, e.to_string()))?;
    *made = true;
    Ok(f)
}

/// A file's bytes, read as they're needed
fn map(f: &std::fs::File) -> std::io::Result<memmap2::Mmap> {
    // SAFETY: `out` is this save's own. The original could be cut short by another app just now:
    // that stops this worker, and the app says the save failed.
    unsafe { memmap2::Mmap::map(f) }
}

/// The edits put in and the file written
#[allow(clippy::too_many_arguments)]
fn write(b: B, doc: FPDF_DOCUMENT, original: &[u8], out: &Path, pages: &[(u32, PageMarks)], lock: &Lock, (how, heal): (How, bool), made: &mut bool) -> Result<Written, Failed> {
    if !editable(b, doc) {
        return Err(stop(SaveError::Forbidden, "the document's permissions don't allow changes"));
    }
    // An update, unless pdfium had to repair the file to read it: then the whole file. But a
    // signature holds only for the very bytes it was made for, so a signed file is never
    // written whole.
    let base = finish::from_header(original);
    let repaired = unsafe { b.FPDF_DocumentHasValidCrossReferenceTable(doc) } == 0;
    let signed = (repaired || how == How::Whole || base.len() != original.len()) && signed(b, doc, original);
    if how == How::Whole && signed {
        return Err(stop(SaveError::Signed, "it's signed, and nothing can be added to it as it is"));
    }
    if how != How::Whole && repaired && !signed {
        return Err(Failed { passed: true, ..retry(SaveError::Verify, "pdfium had to repair the file") });
    }
    if how == How::Whole && lock.revision != -1 && !identified(b, doc) {
        // The file's other password would stop working, and nothing could tell
        return Err(Failed { passed: true, ..stop(SaveError::Protected, "a damaged protected file with no identifier can't be written whole with both its passwords") });
    }
    let count = unsafe { b.FPDF_GetPageCount(doc) };
    let mut expect = Vec::with_capacity(pages.len());
    for (p, marks) in pages {
        if *p as i32 >= count {
            return Err(stop(SaveError::Other, format!("page {} isn't in the document", p + 1)));
        }
        let page = unsafe { b.FPDF_LoadPage(doc, *p as i32) };
        if page.is_null() {
            return Err(stop(SaveError::Other, format!("page {} didn't load", p + 1)));
        }
        let mut s = FS_SIZEF { width: 0., height: 0. };
        unsafe { b.FPDF_GetPageSizeByIndexF(doc, *p as i32, &mut s) };
        let r = apply(b, doc, page, (s.width, s.height), Some(marks), true);
        unsafe { b.FPDF_ClosePage(page) };
        expect.push(r.map_err(|e| stop(SaveError::Other, e))?);
    }
    let io = |e: std::io::Error| stop(SaveError::Write, e.to_string());
    let whole = how == How::Whole;
    // (A very big one that's protected still goes through memory: it's a damaged file, and rare)
    let to = if whole && lock.revision == -1 && original.len() > MOST_IN_MEMORY { Raw::File(new_file(out, made)?) } else { Raw::Memory(Vec::new()) };
    let mut w = Writer { iface: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block) }, base: if whole { &[] } else { base }, seen: 0, to, failed: None };
    let flags = if whole { FPDF_NO_INCREMENTAL } else { FPDF_INCREMENTAL };
    let ok = unsafe { b.FPDF_SaveAsCopy(doc, &mut w.iface, flags as _) } != 0;
    if let Some(e) = w.failed {
        return Err(e.into());
    }
    if !ok || w.seen != w.base.len() {
        return Err(retry(SaveError::Write, "pdfium couldn't write the document"));
    }
    let mapped;
    let theirs: &[u8] = match &w.to {
        Raw::Memory(v) => v,
        Raw::File(f) => {
            mapped = map(f).map_err(io)?;
            // It loses its name, and goes when it's been read
            std::fs::remove_file(out).map_err(io)?;
            *made = false;
            &mapped
        }
    };
    // Tests' look at what pdfium leaves: the check after has to refuse it (never set in a real run)
    let raw = std::env::var_os("FOLIO_SAVE_FAULT").is_some_and(|v| v == "raw");
    // Make a correct file of it (finish.rs)
    let from_start = !whole && signed;
    let mut file;
    let mut healed = Healed::default();
    if whole {
        file = new_file(out, made)?;
        if raw {
            file.write_all(theirs).map_err(io)?;
        } else {
            healed = guarded(|| finish::whole(base, theirs, std::io::BufWriter::new(&file), heal))?;
        }
    } else {
        let tail;
        (tail, healed) = if raw { (theirs.to_vec(), healed) } else { guarded(|| finish::update(base, theirs, repaired, how == How::UpdateAll, heal))? };
        file = new_file(out, made)?;
        file.write_all(if from_start { original } else { base }).and_then(|_| file.write_all(&tail)).map_err(io)?;
    }
    file.sync_all().map_err(io)?;
    drop(file);
    // Tests' look at the file while it's written (never set in a real run)
    if std::env::var_os("FOLIO_SAVE_FAULT").is_some_and(|v| v == "hold") {
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }
    // Scripts' look at a write gone wrong (never set in a real run)
    if std::env::var_os("FOLIO_SAVE_FAULT").is_some_and(|v| v == "truncate") {
        let len = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
        let f = std::fs::OpenOptions::new().write(true).open(out).map_err(io)?;
        let _ = f.set_len(len / 2);
    }
    let seen = Seen::of(b, doc).map_err(|e| retry(SaveError::Verify, e))?;
    Ok(Written { made: if whole { Made::Whole } else { Made::Appended { repaired } }, from_start, pages: count, expect, seen, healed })
}

/// What was written opens, has every page, and holds exactly the stamps on each listed page
/// (and as many annotations in all as there should be: none lost, none left that was taken off)
///
/// First of all: its structure is right, for readers less forgiving than pdfium too, with nothing
/// legible that was encrypted (finish::check), and it is protected just as the source was. A copy
/// anyone can open is never left in a protected document's place.
///
/// Last: everything pdfium finds in the document with the edits in it, it finds in the saved
/// file too, the same (seen.rs, which knows nothing of how the file was written).
fn verify(b: B, original: &[u8], out: &Path, password: Option<&Password>, lock: &Lock, pages: &[(u32, PageMarks)], written: &Written) -> Result<(), Failed> {
    {
        let new = std::fs::File::open(out).and_then(|f| map(&f)).map_err(|e| retry(SaveError::Verify, e.to_string()))?;
        if written.from_start && !new.starts_with(original) {
            return Err(retry(SaveError::Verify, "the signed bytes aren't all there"));
        }
        guarded(|| finish::check(finish::from_header(&new), finish::from_header(original), written.made))?;
    }
    let doc = load(b, out, password).map_err(|e| retry(SaveError::Verify, format!("what was written doesn't open ({e})")))?;
    let now = Lock::of(b, doc, out, password);
    if now != *lock {
        unsafe { b.FPDF_CloseDocument(doc) };
        return Err(retry(SaveError::Protected, format!("what was written is protected differently ({now:?}, not {lock:?})")));
    }
    let r = (|| {
        if unsafe { b.FPDF_DocumentHasValidCrossReferenceTable(doc) } == 0 {
            return Err("pdfium had to repair what was written".into());
        }
        let n = unsafe { b.FPDF_GetPageCount(doc) };
        if n != written.pages {
            return Err(format!("what was written has {n} pages, not {}", written.pages));
        }
        for ((p, marks), want) in pages.iter().zip(&written.expect) {
            let page = unsafe { b.FPDF_LoadPage(doc, *p as i32) };
            if page.is_null() {
                return Err(format!("page {} of what was written doesn't load", p + 1));
            }
            let found = mine(b, page).len();
            let all = unsafe { b.FPDFPage_GetAnnotCount(page) };
            unsafe { b.FPDF_ClosePage(page) };
            if found != marks.stamps.len() {
                return Err(format!("page {} of what was written has {found} edits, not {}", p + 1, marks.stamps.len()));
            }
            if all != *want {
                return Err(format!("page {} of what was written has {all} annotations, not {want}", p + 1));
            }
        }
        Ok(())
    })();
    let r = r.map_err(|e: String| retry(SaveError::Verify, e)).and_then(|()| {
        let now = Seen::of(b, doc).map_err(|e| retry(SaveError::Verify, e))?;
        written.seen.same(&now, &written.healed).map_err(|d| match d {
            Differs::Metadata(why) => Failed { newer: true, ..retry(SaveError::Verify, why) },
            Differs::Other(why) => retry(SaveError::Verify, why),
        })
    });
    unsafe { b.FPDF_CloseDocument(doc) };
    r
}
