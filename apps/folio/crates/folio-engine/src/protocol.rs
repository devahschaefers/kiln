//! The messages between the app and a render worker, and their wire format.
//!
//! Every message is one frame: a little-endian `u32` body length, then the body: a tag byte and
//! the fields in order (integers little-endian, floats as their bits, strings as a `u32` length
//! and UTF-8 bytes). Bitmaps never travel here: a worker renders into a slot of the shared arena
//! (see [`crate::shm`]) and says which one in [`FromWorker::Rendered`].

use crate::markup::{AnnotKey, Lifted, PageMarks, PathCmd, Rgba, SaveError, Saved, Stamp, Sub, Theirs, VPath};
use crate::secret::Password;
use crate::text::{from_grid, to_grid, PageText, TChar, TLine};
use std::io::{self, Read, Write};

/// A document as the app numbers it (each open gets a new one)
pub type DocId = u32;
/// A render request; unique for the life of the app, so a late reply can't be taken for another
pub type ReqId = u64;

/// The largest frame either side accepts (a sizes reply for 4096 pages is 32 KB; a page's
/// markup with signature images can be a few MB)
pub const MAX_FRAME: usize = 64 << 20;

/// Which part of a page to render. The page is drawn at `page_w` x `page_h` device pixels
/// (its whole box, rotation applied); `Full` returns all of it, `Tile` the rectangle at
/// (`x`, `y`) of that raster.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Region {
    Full,
    Tile { x: i32, y: i32, w: u32, h: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderSpec {
    pub page: u32,
    pub page_w: u32,
    pub page_h: u32,
    pub region: Region,
    /// Night mode's look (see [`crate::look`]) instead of the page as it is
    pub night: bool,
    /// Quarter turns clockwise (0–3); `page_w` and `page_h` are the turned page's
    pub rotation: u8,
}

impl RenderSpec {
    /// The bitmap's size in pixels
    pub fn out_size(&self) -> (u32, u32) {
        match self.region {
            Region::Full => (self.page_w, self.page_h),
            Region::Tile { w, h, .. } => (w, h),
        }
    }

    pub fn out_bytes(&self) -> usize {
        let (w, h) = self.out_size();
        w as usize * h as usize * 4
    }
}

/// App to worker
#[derive(Clone, Debug, PartialEq)]
pub enum ToWorker {
    /// Open `path` as `doc` (a worker keeps every document it has open until `Close`), with the
    /// password the reader gave, if it asked for one
    Open { doc: DocId, path: std::path::PathBuf, password: Option<Password> },
    Close { doc: DocId },
    /// Report the sizes of pages `start..end`, in chunks
    Sizes { doc: DocId, start: u32, end: u32 },
    Render { id: ReqId, doc: DocId, spec: RenderSpec },
    /// Render the first page whole at the width that fits a view `view_w` logical px wide with
    /// `pad` on each side, at `scale` device px per logical px (see [`fit_first`]); sent with
    /// the Open, before the app knows the page's size. Skipped (Cancelled) above `max_px`.
    RenderFit { id: ReqId, doc: DocId, view_w: f32, pad: f32, scale: f32, max_px: u32 },
    /// Drop the request if it hasn't started (a running one is stopped through the control block)
    Cancel { id: ReqId },
    /// Give back the arena's unused memory
    Trim,
    Shutdown,
    /// Report the document's outline (bookmarks)
    Outline { doc: DocId },
    /// Report the links on a page
    Links { doc: DocId, page: u32 },
    /// Report a page's text with its characters' boxes (after any renders waiting)
    Text { doc: DocId, page: u32 },
    /// Report the text alone of pages `start..end`, one at a time when there's nothing else to
    /// do (the background index find searches)
    Index { doc: DocId, start: u32, end: u32 },
    /// The reader's edits on a page, all of them: the file's own Folio edits there are hidden
    /// and these drawn instead, and other apps' annotations in `drop` hidden (`None`: the page
    /// as the file has it). In the worker's copy only.
    Markup { doc: DocId, page: u32, marks: Option<PageMarks> },
    /// Report the Folio edits the file itself holds on a page
    Lift { doc: DocId, page: u32 },
    /// Open `src` afresh, put `pages`' stamps in place of the Folio edits there (and take off
    /// the other apps' annotations they drop), and write the result to `out` (a new file), then
    /// read it back to check it. `password` opens `src`, and must be needed to open `out`.
    Save { id: u64, src: std::path::PathBuf, out: std::path::PathBuf, password: Option<Password>, pages: Vec<(u32, PageMarks)> },
}

/// A place in the document: a page, and how far down it (a fraction of its height from the
/// top) if the destination says
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dest {
    pub page: u32,
    pub y: Option<f32>,
}

/// One outline entry, depth first: `level` 0 is the top
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineItem {
    pub level: u16,
    pub title: String,
    pub dest: Option<Dest>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    Page(Dest),
    Uri(String),
}

/// A link on a page: its rectangle as fractions of the page (top-left origin, rotation
/// applied: x0, y0, x1, y1) and where it goes
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub rect: [f32; 4],
    pub target: LinkTarget,
}

/// The most an outline message carries (an outline bigger than a frame is cut short)
pub const OUTLINE_BYTES: usize = 3 << 20;

/// Zoom limits (logical px per point); the layout uses the same
pub const MIN_ZOOM: f64 = 0.05;
pub const MAX_ZOOM: f64 = 64.;

/// A page `page` points big drawn at fit width in a view `view_w` logical px wide with `pad`
/// each side, in device px at `scale`: the layout's own arithmetic for the first page (only
/// page sizes known so far are the first page's), so a [`ToWorker::RenderFit`] render is exactly
/// what the planner asks for once the window is up.
pub fn fit_first(page: (f32, f32), view_w: f64, pad: f64, scale: f64) -> (u32, u32) {
    let (w, h) = (f64::from(page.0), f64::from(page.1));
    let zoom = ((view_w - 2. * pad) / w.max(1.)).clamp(MIN_ZOOM, MAX_ZOOM);
    (((w * zoom * scale).round() as u32).max(1), ((h * zoom * scale).round() as u32).max(1))
}

/// Why a document didn't open (pdfium's error codes, named)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    NotFound,
    NotPdf,
    Password,
    Security,
    Other,
}

impl OpenError {
    fn code(self) -> u8 {
        match self {
            OpenError::NotFound => 1,
            OpenError::NotPdf => 2,
            OpenError::Password => 3,
            OpenError::Security => 4,
            OpenError::Other => 5,
        }
    }

    fn from_code(c: u8) -> Self {
        match c {
            1 => OpenError::NotFound,
            2 => OpenError::NotPdf,
            3 => OpenError::Password,
            4 => OpenError::Security,
            _ => OpenError::Other,
        }
    }
}

/// Worker to app
#[derive(Clone, Debug, PartialEq)]
pub enum FromWorker {
    /// The library is loaded; ready for work
    Ready { pid: u32, init_ms: f32 },
    /// `pages` pages; `first` is page 0's size in points; `editable`: its permissions allow
    /// annotations to be added
    Opened { doc: DocId, pages: u32, first: (f32, f32), open_ms: f32, title: String, editable: bool },
    OpenFailed { doc: DocId, error: OpenError, message: String },
    /// Sizes in points of pages `start..start + sizes.len()` (0 x 0: unknown)
    Sizes { doc: DocId, start: u32, sizes: Vec<(f32, f32)> },
    /// The bitmap is in arena slot `slot`, `w` x `h` BGRA, rows `w * 4` bytes apart
    Rendered { id: ReqId, slot: u8, w: u32, h: u32, ms: f32 },
    Failed { id: ReqId, message: String },
    Cancelled { id: ReqId },
    Outline { doc: DocId, items: Vec<OutlineItem> },
    Links { doc: DocId, page: u32, links: Vec<Link> },
    Text { doc: DocId, page: u32, text: Box<PageText> },
    /// A page's text for the index (what [`PageText::text`] would be)
    PageString { doc: DocId, page: u32, text: String },
    /// The Folio edits the file holds on a page
    Lifted { doc: DocId, page: u32, items: Vec<Lifted> },
    Saved { id: u64, result: Result<Saved, (SaveError, String)> },
}

// --- encoding -------------------------------------------------------------------------------

#[derive(Default)]
struct Enc(Vec<u8>);

impl Enc {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn i32(&mut self, v: i32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f32(&mut self, v: f32) -> &mut Self {
        self.u32(v.to_bits())
    }
    fn str(&mut self, s: &str) -> &mut Self {
        self.bytes(s.as_bytes())
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
        self
    }
    fn password(&mut self, p: &Option<Password>) -> &mut Self {
        match p {
            None => self.u8(0),
            Some(p) => self.u8(1).str(p.expose()),
        }
    }
    fn dest(&mut self, d: &Option<Dest>) -> &mut Self {
        match d {
            None => self.u8(0),
            Some(Dest { page, y: None }) => self.u8(1).u32(*page),
            Some(Dest { page, y: Some(y) }) => self.u8(2).u32(*page).f32(*y),
        }
    }
    fn page_text(&mut self, t: &PageText) -> &mut Self {
        // Boxes as 16-bit fractions of the page (PageText keeps them on that grid), offsets as
        // varint steps: ~14 bytes a character, so MAX_CHARS fit a frame
        let (w, h) = (t.w, t.h);
        let q = |e: &mut Self, r: &[f32; 4]| {
            e.u16(to_grid(r[0], w)).u16(to_grid(r[1], h)).u16(to_grid(r[2], w)).u16(to_grid(r[3], h));
        };
        self.f32(w).f32(h).u32(t.clipped).u32(t.chars.len() as u32);
        for c in &t.chars {
            self.u32(c.c as u32);
            q(self, &c.r);
            self.u8(c.len);
        }
        self.u32(t.lines.len() as u32);
        for l in &t.lines {
            self.u32(l.start).u32(l.end);
            q(self, &l.r);
            self.u8(u8::from(l.vertical));
        }
        let mut prev = 0;
        for &o in &t.offs {
            self.varint(o.wrapping_sub(prev));
            prev = o;
        }
        // There's always one more offset than characters: a page that couldn't be read has neither
        if t.offs.is_empty() {
            self.varint(0);
        }
        self.str(&t.text)
    }
    fn varint(&mut self, mut v: u32) -> &mut Self {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.0.push(b);
                return self;
            }
            self.0.push(b | 0x80);
        }
    }
    fn rgba(&mut self, r: &Option<Rgba>) -> &mut Self {
        match r {
            None => self.u8(0),
            Some(r) => self.u8(1).u32(r.w).u32(r.h).bytes(&r.px),
        }
    }
    fn stamp(&mut self, s: &Stamp) -> &mut Self {
        self.str(&s.nm);
        for v in s.rect {
            self.f32(v);
        }
        self.str(&s.contents).str(&s.meta).u32(s.paths.len() as u32);
        for p in &s.paths {
            self.u32(p.cmds.len() as u32);
            for c in &p.cmds {
                match *c {
                    PathCmd::Move(x, y) => self.u8(0).f32(x).f32(y),
                    PathCmd::Line(x, y) => self.u8(1).f32(x).f32(y),
                    PathCmd::Cubic(a, b, c, d, e, f) => self.u8(2).f32(a).f32(b).f32(c).f32(d).f32(e).f32(f),
                    PathCmd::Close => self.u8(3),
                };
            }
            match p.fill {
                None => self.u8(0),
                Some(c) => self.u8(1).u32(c),
            };
            match p.stroke {
                None => self.u8(0),
                Some((c, w)) => self.u8(1).u32(c).f32(w),
            };
        }
        self.rgba(&s.image).u8(s.sub.code()).u32(s.quads.len() as u32);
        for q in &s.quads {
            for v in q {
                self.f32(*v);
            }
        }
        self.u32(s.ink.len() as u32);
        for stroke in &s.ink {
            self.u32(stroke.len() as u32);
            for &(x, y) in stroke {
                self.f32(x).f32(y);
            }
        }
        self.u32(s.color);
        match s.fill {
            None => self.u8(0),
            Some(c) => self.u8(1).u32(c),
        };
        self.f32(s.width)
    }
    fn key(&mut self, k: &AnnotKey) -> &mut Self {
        self.u32(k.index).i32(k.subtype);
        for v in k.rect {
            self.f32(v);
        }
        self
    }
    fn marks(&mut self, m: &PageMarks) -> &mut Self {
        self.u32(m.stamps.len() as u32);
        for s in &m.stamps {
            self.stamp(s);
        }
        self.u32(m.drop.len() as u32);
        for k in &m.drop {
            self.key(k);
        }
        self
    }
    fn spec(&mut self, s: &RenderSpec) -> &mut Self {
        self.u32(s.page).u32(s.page_w).u32(s.page_h);
        match s.region {
            Region::Full => self.u8(0),
            Region::Tile { x, y, w, h } => self.u8(1).i32(x).i32(y).u32(w).u32(h),
        };
        self.u8(u8::from(s.night)).u8(s.rotation)
    }
}

/// A path from its bytes (Unix paths are bytes, not necessarily UTF-8)
fn path_of(b: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b))
}

struct Dec<'a> {
    buf: &'a [u8],
}

fn short() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "truncated message")
}

impl<'a> Dec<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if self.buf.len() < n {
            return Err(short());
        }
        let (a, b) = self.buf.split_at(n);
        self.buf = b;
        Ok(a)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn str(&mut self) -> io::Result<String> {
        let b = self.bytes()?;
        String::from_utf8(b.to_vec()).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad utf-8"))
    }
    fn bytes(&mut self) -> io::Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn password(&mut self) -> io::Result<Option<Password>> {
        match self.u8()? {
            0 => Ok(None),
            1 => {
                let s = self.str()?;
                Password::new(s).map(Some).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad password"))
            }
            t => Err(bad_tag(t)),
        }
    }
    fn dest(&mut self) -> io::Result<Option<Dest>> {
        Ok(match self.u8()? {
            0 => None,
            1 => Some(Dest { page: self.u32()?, y: None }),
            2 => Some(Dest { page: self.u32()?, y: Some(self.f32()?) }),
            t => return Err(bad_tag(t)),
        })
    }
    fn varint(&mut self) -> io::Result<u32> {
        let mut v = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.u8()?;
            v |= u32::from(b & 0x7f).checked_shl(shift).unwrap_or(0);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(io::Error::new(io::ErrorKind::InvalidData, "bad varint"))
    }
    /// A count of items each at least `min` bytes long, checked against what's left
    fn count(&mut self, min: usize) -> io::Result<usize> {
        let n = self.u32()? as usize;
        if n.saturating_mul(min) > self.buf.len() {
            return Err(short());
        }
        Ok(n)
    }
    fn page_text(&mut self) -> io::Result<PageText> {
        let (w, h) = (self.f32()?, self.f32()?);
        let clipped = self.u32()?;
        let q = |d: &mut Self| -> io::Result<[f32; 4]> {
            Ok([from_grid(d.u16()?, w), from_grid(d.u16()?, h), from_grid(d.u16()?, w), from_grid(d.u16()?, h)])
        };
        let n = self.count(4 + 8 + 1 + 1)?;
        let mut chars = Vec::with_capacity(n);
        for _ in 0..n {
            let c = char::from_u32(self.u32()?).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad char"))?;
            chars.push(TChar { c, r: q(self)?, len: self.u8()? });
        }
        let nl = self.count(17)?;
        let mut lines = Vec::with_capacity(nl);
        for _ in 0..nl {
            let (start, end) = (self.u32()?, self.u32()?);
            if start > end || end as usize > n {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "bad line"));
            }
            lines.push(TLine { start, end, r: q(self)?, vertical: self.u8()? != 0 });
        }
        let mut offs = Vec::with_capacity(n + 1);
        let mut at = 0u32;
        for _ in 0..=n {
            at = at.checked_add(self.varint()?).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad offset"))?;
            offs.push(at);
        }
        let text = self.str()?;
        // Every offset must be a character boundary inside the text, in order
        let ok = offs.windows(2).all(|w| w[0] <= w[1])
            && offs.last().is_some_and(|&o| o as usize == text.len())
            && offs.iter().zip(chars.iter().map(|c| c.len as usize).chain([0])).all(|(&o, l)| {
                text.is_char_boundary(o as usize) && text.is_char_boundary((o as usize + l).min(text.len()))
            });
        if !ok {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad text offsets"));
        }
        Ok(PageText { w, h, chars, lines, text, offs, clipped })
    }
    fn rgba(&mut self) -> io::Result<Option<Rgba>> {
        Ok(match self.u8()? {
            0 => None,
            1 => {
                let (w, h) = (self.u32()?, self.u32()?);
                let px = self.bytes()?.to_vec();
                let r = Rgba { w, h, px: std::sync::Arc::new(px) };
                if !r.is_valid() {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "bad image"));
                }
                Some(r)
            }
            t => return Err(bad_tag(t)),
        })
    }
    fn stamp(&mut self) -> io::Result<Stamp> {
        let nm = self.str()?;
        let rect = [self.f32()?, self.f32()?, self.f32()?, self.f32()?];
        let (contents, meta) = (self.str()?, self.str()?);
        let n = self.count(6)?;
        let mut paths = Vec::with_capacity(n);
        for _ in 0..n {
            let nc = self.count(1)?;
            let mut cmds = Vec::with_capacity(nc);
            for _ in 0..nc {
                cmds.push(match self.u8()? {
                    0 => PathCmd::Move(self.f32()?, self.f32()?),
                    1 => PathCmd::Line(self.f32()?, self.f32()?),
                    2 => PathCmd::Cubic(self.f32()?, self.f32()?, self.f32()?, self.f32()?, self.f32()?, self.f32()?),
                    3 => PathCmd::Close,
                    t => return Err(bad_tag(t)),
                });
            }
            let fill = match self.u8()? {
                0 => None,
                1 => Some(self.u32()?),
                t => return Err(bad_tag(t)),
            };
            let stroke = match self.u8()? {
                0 => None,
                1 => Some((self.u32()?, self.f32()?)),
                t => return Err(bad_tag(t)),
            };
            paths.push(VPath { cmds, fill, stroke });
        }
        let image = self.rgba()?;
        let t = self.u8()?;
        let sub = Sub::from_code(t).ok_or_else(|| bad_tag(t))?;
        let n = self.count(16)?;
        let mut quads = Vec::with_capacity(n);
        for _ in 0..n {
            quads.push([self.f32()?, self.f32()?, self.f32()?, self.f32()?]);
        }
        let n = self.count(4)?;
        let mut ink = Vec::with_capacity(n);
        for _ in 0..n {
            let k = self.count(8)?;
            let mut stroke = Vec::with_capacity(k);
            for _ in 0..k {
                stroke.push((self.f32()?, self.f32()?));
            }
            ink.push(stroke);
        }
        let color = self.u32()?;
        let fill = match self.u8()? {
            0 => None,
            1 => Some(self.u32()?),
            t => return Err(bad_tag(t)),
        };
        let width = self.f32()?;
        Ok(Stamp { nm, rect, contents, meta, paths, image, sub, quads, ink, color, fill, width })
    }
    fn key(&mut self) -> io::Result<AnnotKey> {
        Ok(AnnotKey { index: self.u32()?, subtype: self.i32()?, rect: [self.f32()?, self.f32()?, self.f32()?, self.f32()?] })
    }
    fn marks(&mut self) -> io::Result<PageMarks> {
        let n = self.count(30)?;
        let stamps = (0..n).map(|_| self.stamp()).collect::<io::Result<_>>()?;
        let n = self.count(24)?;
        let drop = (0..n).map(|_| self.key()).collect::<io::Result<_>>()?;
        Ok(PageMarks { stamps, drop })
    }
    fn spec(&mut self) -> io::Result<RenderSpec> {
        let (page, page_w, page_h) = (self.u32()?, self.u32()?, self.u32()?);
        let region = match self.u8()? {
            0 => Region::Full,
            1 => Region::Tile { x: self.i32()?, y: self.i32()?, w: self.u32()?, h: self.u32()? },
            t => return Err(bad_tag(t)),
        };
        let night = self.u8()? != 0;
        let rotation = self.u8()? % 4;
        Ok(RenderSpec { page, page_w, page_h, region, night, rotation })
    }
    fn end(&self) -> io::Result<()> {
        if self.buf.is_empty() {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes"))
        }
    }
}

fn bad_tag(t: u8) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("unknown tag {t}"))
}

/// A message that can go over the socket
pub trait Message: Sized {
    fn encode_body(&self) -> Vec<u8>;
    fn decode_body(body: &[u8]) -> io::Result<Self>;

    /// The whole frame: length, then body
    fn encode(&self) -> Vec<u8> {
        let body = self.encode_body();
        let mut out = Vec::with_capacity(body.len() + 4);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&self.encode())
    }

    /// Read one frame, blocking. `Ok(None)` at a clean end of stream.
    fn read_from(r: &mut impl Read) -> io::Result<Option<Self>> {
        let mut len = [0u8; 4];
        match r.read_exact(&mut len) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
        }
        let n = u32::from_le_bytes(len) as usize;
        if n > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("frame of {n} bytes")));
        }
        let mut body = vec![0u8; n];
        r.read_exact(&mut body)?;
        Self::decode_body(&body).map(Some)
    }
}

impl Message for ToWorker {
    fn encode_body(&self) -> Vec<u8> {
        let mut e = Enc::default();
        match self {
            ToWorker::Open { doc, path, password } => e.u8(1).u32(*doc).bytes(path.as_os_str().as_encoded_bytes()).password(password),
            ToWorker::Close { doc } => e.u8(2).u32(*doc),
            ToWorker::Sizes { doc, start, end } => e.u8(3).u32(*doc).u32(*start).u32(*end),
            ToWorker::Render { id, doc, spec } => e.u8(4).u64(*id).u32(*doc).spec(spec),
            ToWorker::Cancel { id } => e.u8(5).u64(*id),
            ToWorker::Trim => e.u8(6),
            ToWorker::Shutdown => e.u8(7),
            ToWorker::RenderFit { id, doc, view_w, pad, scale, max_px } => {
                e.u8(8).u64(*id).u32(*doc).f32(*view_w).f32(*pad).f32(*scale).u32(*max_px)
            }
            ToWorker::Outline { doc } => e.u8(9).u32(*doc),
            ToWorker::Links { doc, page } => e.u8(10).u32(*doc).u32(*page),
            ToWorker::Text { doc, page } => e.u8(11).u32(*doc).u32(*page),
            ToWorker::Index { doc, start, end } => e.u8(12).u32(*doc).u32(*start).u32(*end),
            ToWorker::Markup { doc, page, marks } => {
                e.u8(13).u32(*doc).u32(*page);
                match marks {
                    None => e.u8(0),
                    Some(m) => e.u8(1).marks(m),
                }
            }
            ToWorker::Lift { doc, page } => e.u8(14).u32(*doc).u32(*page),
            ToWorker::Save { id, src, out, password, pages } => {
                e.u8(15).u64(*id).bytes(src.as_os_str().as_encoded_bytes()).bytes(out.as_os_str().as_encoded_bytes()).password(password);
                e.u32(pages.len() as u32);
                for (p, m) in pages {
                    e.u32(*p).marks(m);
                }
                &mut e
            }
        };
        e.0
    }

    fn decode_body(body: &[u8]) -> io::Result<Self> {
        let mut d = Dec { buf: body };
        let m = match d.u8()? {
            1 => ToWorker::Open { doc: d.u32()?, path: path_of(d.bytes()?), password: d.password()? },
            2 => ToWorker::Close { doc: d.u32()? },
            3 => ToWorker::Sizes { doc: d.u32()?, start: d.u32()?, end: d.u32()? },
            4 => ToWorker::Render { id: d.u64()?, doc: d.u32()?, spec: d.spec()? },
            5 => ToWorker::Cancel { id: d.u64()? },
            6 => ToWorker::Trim,
            7 => ToWorker::Shutdown,
            8 => ToWorker::RenderFit {
                id: d.u64()?,
                doc: d.u32()?,
                view_w: d.f32()?,
                pad: d.f32()?,
                scale: d.f32()?,
                max_px: d.u32()?,
            },
            9 => ToWorker::Outline { doc: d.u32()? },
            10 => ToWorker::Links { doc: d.u32()?, page: d.u32()? },
            11 => ToWorker::Text { doc: d.u32()?, page: d.u32()? },
            12 => ToWorker::Index { doc: d.u32()?, start: d.u32()?, end: d.u32()? },
            13 => {
                let (doc, page) = (d.u32()?, d.u32()?);
                let marks = match d.u8()? {
                    0 => None,
                    1 => Some(d.marks()?),
                    t => return Err(bad_tag(t)),
                };
                ToWorker::Markup { doc, page, marks }
            }
            14 => ToWorker::Lift { doc: d.u32()?, page: d.u32()? },
            15 => {
                let id = d.u64()?;
                let src = path_of(d.bytes()?);
                let out = path_of(d.bytes()?);
                let password = d.password()?;
                let n = d.count(8)?;
                let mut pages = Vec::with_capacity(n);
                for _ in 0..n {
                    pages.push((d.u32()?, d.marks()?));
                }
                ToWorker::Save { id, src, out, password, pages }
            }
            t => return Err(bad_tag(t)),
        };
        d.end()?;
        Ok(m)
    }
}

impl Message for FromWorker {
    fn encode_body(&self) -> Vec<u8> {
        let mut e = Enc::default();
        match self {
            FromWorker::Ready { pid, init_ms } => e.u8(1).u32(*pid).f32(*init_ms),
            FromWorker::Opened { doc, pages, first, open_ms, title, editable } => {
                e.u8(2).u32(*doc).u32(*pages).f32(first.0).f32(first.1).f32(*open_ms).str(title).u8(u8::from(*editable))
            }
            FromWorker::OpenFailed { doc, error, message } => e.u8(3).u32(*doc).u8(error.code()).str(message),
            FromWorker::Sizes { doc, start, sizes } => {
                e.u8(4).u32(*doc).u32(*start).u32(sizes.len() as u32);
                for (w, h) in sizes {
                    e.f32(*w).f32(*h);
                }
                &mut e
            }
            FromWorker::Rendered { id, slot, w, h, ms } => e.u8(5).u64(*id).u8(*slot).u32(*w).u32(*h).f32(*ms),
            FromWorker::Failed { id, message } => e.u8(6).u64(*id).str(message),
            FromWorker::Cancelled { id } => e.u8(7).u64(*id),
            FromWorker::Outline { doc, items } => {
                e.u8(8).u32(*doc).u32(items.len() as u32);
                for it in items {
                    e.u16(it.level).str(&it.title).dest(&it.dest);
                }
                &mut e
            }
            FromWorker::Links { doc, page, links } => {
                e.u8(9).u32(*doc).u32(*page).u32(links.len() as u32);
                for l in links {
                    for v in l.rect {
                        e.f32(v);
                    }
                    match &l.target {
                        LinkTarget::Page(d) => e.u8(0).dest(&Some(*d)),
                        LinkTarget::Uri(u) => e.u8(1).str(u),
                    };
                }
                &mut e
            }
            FromWorker::Text { doc, page, text } => e.u8(10).u32(*doc).u32(*page).page_text(text),
            FromWorker::PageString { doc, page, text } => e.u8(11).u32(*doc).u32(*page).str(text),
            FromWorker::Lifted { doc, page, items } => {
                e.u8(12).u32(*doc).u32(*page).u32(items.len() as u32);
                for it in items {
                    e.str(&it.nm);
                    for v in it.rect {
                        e.f32(v);
                    }
                    e.str(&it.meta).rgba(&it.image);
                    match &it.theirs {
                        None => e.u8(0),
                        Some(t) => e.u8(1).key(&t.key).str(&t.contents),
                    };
                }
                &mut e
            }
            FromWorker::Saved { id, result } => match result {
                Ok(s) => e.u8(13).u64(*id).u8(0).u8(u8::from(s.incremental)).u64(s.bytes),
                Err((k, m)) => e.u8(13).u64(*id).u8(1).u8(k.code()).str(m),
            },
        };
        e.0
    }

    fn decode_body(body: &[u8]) -> io::Result<Self> {
        let mut d = Dec { buf: body };
        let m = match d.u8()? {
            1 => FromWorker::Ready { pid: d.u32()?, init_ms: d.f32()? },
            2 => FromWorker::Opened {
                doc: d.u32()?,
                pages: d.u32()?,
                first: (d.f32()?, d.f32()?),
                open_ms: d.f32()?,
                title: d.str()?,
                editable: d.u8()? != 0,
            },
            3 => FromWorker::OpenFailed { doc: d.u32()?, error: OpenError::from_code(d.u8()?), message: d.str()? },
            4 => {
                let doc = d.u32()?;
                let start = d.u32()?;
                let n = d.u32()? as usize;
                if n > MAX_FRAME / 8 {
                    return Err(short());
                }
                let mut sizes = Vec::with_capacity(n);
                for _ in 0..n {
                    sizes.push((d.f32()?, d.f32()?));
                }
                FromWorker::Sizes { doc, start, sizes }
            }
            5 => FromWorker::Rendered { id: d.u64()?, slot: d.u8()?, w: d.u32()?, h: d.u32()?, ms: d.f32()? },
            6 => FromWorker::Failed { id: d.u64()?, message: d.str()? },
            7 => FromWorker::Cancelled { id: d.u64()? },
            8 => {
                let doc = d.u32()?;
                let n = d.count(7)?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(OutlineItem { level: d.u16()?, title: d.str()?, dest: d.dest()? });
                }
                FromWorker::Outline { doc, items }
            }
            9 => {
                let doc = d.u32()?;
                let page = d.u32()?;
                let n = d.count(17)?;
                let mut links = Vec::with_capacity(n);
                for _ in 0..n {
                    let rect = [d.f32()?, d.f32()?, d.f32()?, d.f32()?];
                    let target = match d.u8()? {
                        0 => LinkTarget::Page(d.dest()?.ok_or_else(short)?),
                        1 => LinkTarget::Uri(d.str()?),
                        t => return Err(bad_tag(t)),
                    };
                    links.push(Link { rect, target });
                }
                FromWorker::Links { doc, page, links }
            }
            10 => FromWorker::Text { doc: d.u32()?, page: d.u32()?, text: Box::new(d.page_text()?) },
            11 => FromWorker::PageString { doc: d.u32()?, page: d.u32()?, text: d.str()? },
            12 => {
                let (doc, page) = (d.u32()?, d.u32()?);
                let n = d.count(26)?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    let nm = d.str()?;
                    let rect = [d.f32()?, d.f32()?, d.f32()?, d.f32()?];
                    let (meta, image) = (d.str()?, d.rgba()?);
                    let theirs = match d.u8()? {
                        0 => None,
                        1 => Some(Theirs { key: d.key()?, contents: d.str()? }),
                        t => return Err(bad_tag(t)),
                    };
                    items.push(Lifted { nm, rect, meta, image, theirs });
                }
                FromWorker::Lifted { doc, page, items }
            }
            13 => {
                let id = d.u64()?;
                let result = match d.u8()? {
                    0 => Ok(Saved { incremental: d.u8()? != 0, bytes: d.u64()? }),
                    1 => Err((SaveError::from_code(d.u8()?), d.str()?)),
                    t => return Err(bad_tag(t)),
                };
                FromWorker::Saved { id, result }
            }
            t => return Err(bad_tag(t)),
        };
        d.end()?;
        Ok(m)
    }
}

/// Frames from a byte stream that may arrive in pieces: feed bytes in, take whole messages out
#[derive(Default)]
pub struct FrameBuf {
    buf: Vec<u8>,
}

impl FrameBuf {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole message, if one has arrived
    pub fn next_message<M: Message>(&mut self) -> io::Result<Option<M>> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let n = u32::from_le_bytes(self.buf[..4].try_into().unwrap()) as usize;
        if n > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("frame of {n} bytes")));
        }
        if self.buf.len() < 4 + n {
            return Ok(None);
        }
        let m = M::decode_body(&self.buf[4..4 + n])?;
        self.buf.drain(..4 + n);
        Ok(Some(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(region: Region) -> RenderSpec {
        RenderSpec { page: 5363, page_w: 2048, page_h: 2650, region, night: matches!(region, Region::Tile { .. }), rotation: 3 }
    }

    fn all_to() -> Vec<ToWorker> {
        vec![
            ToWorker::Open { doc: 7, path: "/tmp/ünïcode path/a.pdf".into(), password: None },
            // Not UTF-8: Unix file names are bytes
            ToWorker::Open { doc: 8, path: path_of(b"/tmp/caf\xe9.pdf"), password: Password::new("pässword ✓") },
            ToWorker::Close { doc: 7 },
            ToWorker::Sizes { doc: 1, start: 1, end: 5364 },
            ToWorker::Render { id: u64::MAX - 1, doc: 2, spec: spec(Region::Full) },
            ToWorker::Render { id: 3, doc: 2, spec: spec(Region::Tile { x: -12, y: 1024, w: 512, h: 300 }) },
            ToWorker::Cancel { id: 99 },
            ToWorker::Trim,
            ToWorker::Shutdown,
            ToWorker::RenderFit { id: 1, doc: 1, view_w: 960., pad: 20., scale: 2., max_px: 8 << 20 },
            ToWorker::Outline { doc: 3 },
            ToWorker::Links { doc: 3, page: 5363 },
            ToWorker::Text { doc: 3, page: 12 },
            ToWorker::Index { doc: 3, start: 0, end: 5364 },
            ToWorker::Markup { doc: 3, page: 0, marks: None },
            ToWorker::Markup { doc: 3, page: 4, marks: Some(PageMarks::default()) },
            ToWorker::Markup {
                doc: 3,
                page: 4,
                marks: Some(PageMarks {
                    stamps: vec![sample_stamp(), Stamp { image: Some(sample_rgba()), paths: vec![], ..sample_stamp() }, sample_ink()],
                    drop: vec![AnnotKey { index: 7, subtype: 9, rect: [1., 2.5, 300., -4.] }],
                }),
            },
            ToWorker::Lift { doc: 3, page: 12 },
            ToWorker::Save { id: 77, src: "/tmp/a b.pdf".into(), out: path_of(b"/tmp/.caf\xe9.save"), password: Password::new("open sesame"), pages: vec![(0, PageMarks::default()), (5, PageMarks { stamps: vec![sample_stamp()], drop: vec![] })] },
        ]
    }

    fn sample_rgba() -> Rgba {
        Rgba { w: 2, h: 1, px: std::sync::Arc::new(vec![255, 0, 0, 255, 0, 0, 0, 0]) }
    }

    fn sample_stamp() -> Stamp {
        Stamp {
            nm: "folio-0123456789abcdef".into(),
            rect: [0.125, 0.5, 0.75, 0.625],
            contents: "Ünïcode — “words”\nline two".into(),
            meta: "{\"v\":1}".into(),
            paths: vec![
                VPath {
                    cmds: vec![PathCmd::Move(0., 1.), PathCmd::Line(2., 3.), PathCmd::Cubic(1., 2., 3., 4., 5., 6.), PathCmd::Close],
                    fill: Some(0x1a1a1aff),
                    stroke: None,
                },
                VPath { cmds: vec![], fill: None, stroke: Some((0x2050c0ff, 1.5)) },
            ],
            image: None,
            ..Stamp::default()
        }
    }

    fn sample_ink() -> Stamp {
        Stamp {
            sub: Sub::Highlight,
            quads: vec![[0.1, 0.2, 0.3, 0.4], [0., 0.5, 1., 0.55]],
            ink: vec![vec![(1., 2.), (3., 4.5)], vec![], vec![(0., 0.)]],
            color: 0xFFD4_0066,
            fill: Some(0x1020_30FF),
            width: 2.25,
            ..sample_stamp()
        }
    }

    fn all_from() -> Vec<FromWorker> {
        vec![
            FromWorker::Ready { pid: 4242, init_ms: 1.5 },
            FromWorker::Opened { doc: 1, pages: 5364, first: (612.0, 792.0), open_ms: 64.75, title: "Planck 2018 results — “VI”".into(), editable: true },
            FromWorker::Opened { doc: 2, pages: 1, first: (1., 1.), open_ms: 0., title: String::new(), editable: false },
            FromWorker::OpenFailed { doc: 1, error: OpenError::Password, message: "needs a password".into() },
            FromWorker::Sizes { doc: 1, start: 10, sizes: vec![(612.0, 792.0), (0.0, 0.0), (1728.0, 2088.0)] },
            FromWorker::Sizes { doc: 1, start: 0, sizes: vec![] },
            FromWorker::Rendered { id: 12, slot: 1, w: 512, h: 512, ms: 7.25 },
            FromWorker::Failed { id: 13, message: "page 3 didn't load".into() },
            FromWorker::Cancelled { id: 14 },
            FromWorker::Outline {
                doc: 2,
                items: vec![
                    OutlineItem { level: 0, title: "1 Introduction".into(), dest: Some(Dest { page: 3, y: Some(0.125) }) },
                    OutlineItem { level: 1, title: "Ünïcode — “quotes”".into(), dest: Some(Dest { page: 4, y: None }) },
                    OutlineItem { level: 2, title: String::new(), dest: None },
                ],
            },
            FromWorker::Outline { doc: 2, items: vec![] },
            FromWorker::Links {
                doc: 2,
                page: 9,
                links: vec![
                    Link { rect: [0.1, 0.2, 0.3, 0.25], target: LinkTarget::Page(Dest { page: 40, y: Some(0.5) }) },
                    Link { rect: [0., 0., 1., 1.], target: LinkTarget::Uri("https://example.com/a?b=c".into()) },
                ],
            },
            FromWorker::Text { doc: 2, page: 4, text: Box::new(sample_text()) },
            FromWorker::Text { doc: 2, page: 5, text: Box::new(PageText::build(612., 792., &[])) },
            FromWorker::PageString { doc: 2, page: 6, text: "e\u{fb01}ld — “quotes”\nnext".into() },
            FromWorker::Lifted { doc: 2, page: 3, items: vec![] },
            FromWorker::Lifted {
                doc: 2,
                page: 3,
                items: vec![
                    crate::markup::Lifted { nm: "folio-00ff".into(), rect: [0.1, 0.2, 0.3, 0.4], meta: "{\"kind\":\"text\"}".into(), image: None, theirs: None },
                    crate::markup::Lifted { nm: "folio-01".into(), rect: [0., 0., 1., 1.], meta: String::new(), image: Some(sample_rgba()), theirs: None },
                    crate::markup::Lifted {
                        nm: String::new(),
                        rect: [0., 0., 1., 1.],
                        meta: String::new(),
                        image: None,
                        theirs: Some(Theirs { key: AnnotKey { index: 2, subtype: 1, rect: [10., 20., 30., 40.] }, contents: "A note — “hi”".into() }),
                    },
                ],
            },
            FromWorker::Saved { id: 9, result: Ok(Saved { incremental: true, bytes: 26_732_736 }) },
            FromWorker::Saved { id: 10, result: Err((SaveError::Forbidden, "the author doesn't allow changes".into())) },
        ]
    }

    fn sample_text() -> PageText {
        use crate::text::Glyph;
        let g: Vec<Glyph> = "Ein ﬁeld, ünïcode-\nwords"
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let (row, col) = if i < 18 { (0., i as f32) } else { (1., (i - 18) as f32) };
                let c = if c == '\n' { ' ' } else { c };
                Glyph { c, r: [50. + col * 6., 100. + row * 14., 55.5 + col * 6., 112. + row * 14.], flags: 0 }
            })
            .collect();
        let t = PageText::build(612., 792., &g);
        assert!(t.chars.len() > 10);
        t
    }

    #[test]
    fn every_message_round_trips() {
        for m in all_to() {
            let bytes = m.encode();
            assert_eq!(ToWorker::read_from(&mut bytes.as_slice()).unwrap(), Some(m));
        }
        for m in all_from() {
            let bytes = m.encode();
            assert_eq!(FromWorker::read_from(&mut bytes.as_slice()).unwrap(), Some(m));
        }
    }

    #[test]
    fn the_text_of_a_page_that_couldnt_be_read_is_empty_not_a_broken_message() {
        let bytes = FromWorker::Text { doc: 2, page: 6, text: Box::default() }.encode();
        match FromWorker::read_from(&mut bytes.as_slice()).unwrap() {
            Some(FromWorker::Text { doc: 2, page: 6, text }) => assert!(text.chars.is_empty() && text.text.is_empty()),
            m => panic!("{m:?}"),
        }
    }

    #[test]
    fn a_stream_of_frames_split_anywhere_comes_back_whole_and_in_order() {
        let msgs = all_from();
        let stream: Vec<u8> = msgs.iter().flat_map(|m| m.encode()).collect();
        for chunk in [1, 3, 7, 64, stream.len()] {
            let mut fb = FrameBuf::default();
            let mut got = Vec::new();
            for piece in stream.chunks(chunk) {
                fb.push(piece);
                while let Some(m) = fb.next_message::<FromWorker>().unwrap() {
                    got.push(m);
                }
            }
            assert_eq!(got, msgs, "chunk {chunk}");
        }
    }

    #[test]
    fn a_clean_end_of_stream_is_none_and_a_cut_frame_is_an_error() {
        assert_eq!(ToWorker::read_from(&mut [].as_slice()).unwrap(), None);
        let bytes = ToWorker::Open { doc: 1, path: "/a.pdf".into(), password: None }.encode();
        assert!(ToWorker::read_from(&mut &bytes[..bytes.len() - 2]).is_err());
    }

    #[test]
    fn garbage_is_refused_not_trusted() {
        // Unknown tag
        let mut bad = vec![1, 0, 0, 0, 200];
        assert!(ToWorker::read_from(&mut bad.as_slice()).is_err());
        // Trailing bytes after a whole message
        bad = vec![2, 0, 0, 0, 6, 0];
        assert!(ToWorker::read_from(&mut bad.as_slice()).is_err());
        // A length past the limit
        let huge = ((MAX_FRAME + 1) as u32).to_le_bytes();
        assert!(FromWorker::read_from(&mut huge.as_slice()).is_err());
        let mut fb = FrameBuf::default();
        fb.push(&huge);
        assert!(fb.next_message::<FromWorker>().is_err());
        // A string length that runs past the body
        let mut body = vec![3u8, 1, 0, 0, 0, 2];
        body.extend_from_slice(&1000u32.to_le_bytes());
        let mut frame = (body.len() as u32).to_le_bytes().to_vec();
        frame.extend(body);
        assert!(FromWorker::read_from(&mut frame.as_slice()).is_err());
    }

    #[test]
    fn out_size_is_the_tile_or_the_page() {
        assert_eq!(spec(Region::Full).out_size(), (2048, 2650));
        assert_eq!(spec(Region::Tile { x: 0, y: 0, w: 512, h: 100 }).out_bytes(), 512 * 100 * 4);
    }
}
