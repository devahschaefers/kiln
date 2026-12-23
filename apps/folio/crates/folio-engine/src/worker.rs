//! The render worker: a copy of the app's own binary started with `--folio-worker`. It loads
//! pdfium, opens the documents it is told to, and renders into the shared arena. Everything it
//! knows arrives over its socket; it exits when the socket closes or the app dies.

use crate::backend::{Outcome, PdfBackend, PdfDocument, Target};
use crate::pdfium::Pdfium;
use crate::protocol::{DocId, FrameBuf, FromWorker, Message, Region, RenderSpec, ReqId, ToWorker};
use crate::secret::Password;
use crate::shm::{Arena, Control, Shm, ARENA_BYTES, CONTROL_BYTES, SLOTS, SLOT_BYTES};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The flag the app starts a worker with
pub const WORKER_FLAG: &str = "--folio-worker";
/// Sizes reported per message (and between which renders get their turn)
const SIZES_CHUNK: u32 = 96;
/// Give the arena's memory back after this long with nothing to do
const IDLE_TRIM: Duration = Duration::from_secs(2);
/// Enough for a full page on a big HiDPI window (2560 x 3300)
#[cfg(target_os = "linux")]
const PREFAULT_BYTES: usize = 32 << 20;

pub struct WorkerArgs {
    pub sock: RawFd,
    pub control: RawFd,
    pub arena: RawFd,
    pub lib: PathBuf,
}

impl WorkerArgs {
    /// `--folio-worker <sock fd> <control fd> <arena fd> <libpdfium path>`, or None
    pub fn parse(args: &[OsString]) -> Option<WorkerArgs> {
        if args.get(1).map(|a| a.as_os_str()) != Some(OsStr::new(WORKER_FLAG)) || args.len() != 6 {
            return None;
        }
        let num = |a: &OsString| a.to_str()?.parse().ok();
        Some(WorkerArgs { sock: num(&args[2])?, control: num(&args[3])?, arena: num(&args[4])?, lib: PathBuf::from(&args[5]) })
    }

    /// The arguments after the program (the library's path as it is, not always UTF-8)
    pub fn to_args(&self) -> Vec<OsString> {
        vec![
            WORKER_FLAG.into(),
            self.sock.to_string().into(),
            self.control.to_string().into(),
            self.arena.to_string().into(),
            self.lib.clone().into_os_string(),
        ]
    }
}

/// The worker's whole life; returns the process exit code
pub fn run(args: WorkerArgs) -> i32 {
    let t0 = Instant::now();
    // (On Linux the pool set PR_SET_PDEATHSIG before exec, so this process dies with the app)
    // SAFETY: the app handed us these descriptors for our own use
    let sock = unsafe { UnixStream::from_raw_fd(args.sock) };
    let control = match unsafe { Shm::from_raw_fd(args.control, CONTROL_BYTES) }.and_then(Control::open) {
        Ok(c) => c,
        Err(e) => return fail(&format!("control block: {e}")),
    };
    let arena = match unsafe { Shm::from_raw_fd(args.arena, ARENA_BYTES) }.and_then(Arena::open) {
        Ok(a) => a,
        Err(e) => return fail(&format!("arena: {e}")),
    };
    let pdfium = match Pdfium::load(&args.lib) {
        Ok(p) => p,
        Err(e) => return fail(&e),
    };
    let mut w = Worker {
        sock,
        input: FrameBuf::default(),
        control,
        arena,
        backend: Box::new(pdfium),
        docs: HashMap::new(),
        queue: VecDeque::new(),
        sizes: VecDeque::new(),
        index: VecDeque::new(),
        outlining: None,
        trimmed: true,
    };
    let ready = FromWorker::Ready { pid: std::process::id(), init_ms: ms(t0.elapsed()) };
    if w.send(&ready).is_err() {
        return 0;
    }
    match w.serve() {
        Ok(()) => 0,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe || e.kind() == io::ErrorKind::UnexpectedEof => 0,
        Err(e) => fail(&e.to_string()),
    }
}

fn fail(msg: &str) -> i32 {
    eprintln!("folio worker {}: {msg}", std::process::id());
    3
}

fn ms(d: Duration) -> f32 {
    d.as_secs_f32() * 1000.
}

struct Worker {
    sock: UnixStream,
    input: FrameBuf,
    control: Control,
    arena: Arena,
    backend: Box<dyn PdfBackend>,
    docs: HashMap<DocId, Box<dyn PdfDocument>>,
    /// Opens, closes and renders, in arrival order
    queue: VecDeque<ToWorker>,
    /// Page ranges still to report
    sizes: VecDeque<(DocId, u32, u32)>,
    /// Pages whose text the index wants, read one at a time when nothing else waits
    index: VecDeque<(DocId, u32, u32)>,
    /// A document whose outline is being read, a slice between jobs
    outlining: Option<DocId>,
    trimmed: bool,
}

/// How long the outline is read for between jobs
const OUTLINE_SLICE: Duration = Duration::from_millis(6);

enum Wait {
    No,
    Idle(Duration),
    Forever,
}

impl Worker {
    fn send(&mut self, m: &FromWorker) -> io::Result<()> {
        m.write_to(&mut self.sock)
    }

    fn serve(&mut self) -> io::Result<()> {
        loop {
            let busy = !self.queue.is_empty() || !self.sizes.is_empty() || !self.index.is_empty() || self.outlining.is_some();
            let wait = if busy {
                Wait::No
            } else if self.trimmed {
                Wait::Forever
            } else {
                Wait::Idle(IDLE_TRIM)
            };
            if !self.pump(wait)? {
                // Nothing arrived within the idle time: give memory back
                self.trim();
                continue;
            }
            if let Some(m) = self.next_job() {
                let rendered = matches!(m, ToWorker::Render { .. } | ToWorker::RenderFit { .. });
                match m {
                    ToWorker::Open { doc, path, password } => self.open(doc, &path, password.as_ref())?,
                    ToWorker::Close { doc } => {
                        self.docs.remove(&doc);
                        self.sizes.retain(|s| s.0 != doc);
                        self.index.retain(|s| s.0 != doc);
                        if self.outlining == Some(doc) {
                            self.outlining = None;
                        }
                    }
                    ToWorker::Render { id, doc, spec } => self.render(id, doc, spec)?,
                    ToWorker::RenderFit { id, doc, view_w, pad, scale, max_px } => {
                        let size = self.docs.get(&doc).and_then(|d| d.page_size(0));
                        match size {
                            Some(page) => {
                                let (w, h) = crate::protocol::fit_first(page, view_w.into(), pad.into(), scale.into());
                                if w as u64 * h as u64 > max_px as u64 {
                                    self.send(&FromWorker::Cancelled { id })?
                                } else {
                                    let spec = RenderSpec { page: 0, page_w: w, page_h: h, region: Region::Full, night: false, rotation: 0 };
                                    self.render(id, doc, spec)?
                                }
                            }
                            None => self.send(&FromWorker::Cancelled { id })?,
                        }
                    }
                    ToWorker::Trim => self.trim(),
                    ToWorker::Outline { doc } => {
                        if self.docs.contains_key(&doc) {
                            self.outlining = Some(doc);
                        } else {
                            self.send(&FromWorker::Outline { doc, items: Vec::new() })?
                        }
                    }
                    ToWorker::Links { doc, page } => {
                        let links = self.docs.get_mut(&doc).map_or(Vec::new(), |d| d.links(page));
                        self.send(&FromWorker::Links { doc, page, links })?
                    }
                    ToWorker::Text { doc, page } => {
                        let text = self.docs.get_mut(&doc).map_or_else(Default::default, |d| d.text(page));
                        self.send(&FromWorker::Text { doc, page, text: Box::new(text) })?
                    }
                    ToWorker::Markup { doc, page, marks } => {
                        if let Some(d) = self.docs.get_mut(&doc) {
                            if let Err(e) = d.set_markup(page, marks.as_ref()) {
                                eprintln!("folio worker: page {} edits: {e}", page + 1);
                            }
                        }
                    }
                    ToWorker::Lift { doc, page } => {
                        let items = self.docs.get_mut(&doc).map_or(Vec::new(), |d| d.lift(page));
                        self.send(&FromWorker::Lifted { doc, page, items })?
                    }
                    ToWorker::Save { id, src, out, password, pages } => {
                        let result = self.backend.save(&src, &out, password.as_ref(), &pages);
                        self.send(&FromWorker::Saved { id, result })?;
                        give_back();
                    }
                    _ => {}
                }
                // Find's index shares the worker with renders, a page after each (a page's text
                // is ~1 ms; previews ahead of the reader would otherwise hold it up for seconds)
                if rendered {
                    self.index_page()?;
                }
            } else if let Some((doc, start, end)) = self.sizes.pop_front() {
                self.report_sizes(doc, start, end)?;
            } else {
                self.index_page()?;
            }
            // A slice of the outline between jobs
            if let Some(doc) = self.outlining {
                match self.docs.get_mut(&doc).map(|d| d.outline_step(crate::protocol::OUTLINE_BYTES, OUTLINE_SLICE)) {
                    Some(None) => {}
                    Some(Some(items)) => {
                        self.outlining = None;
                        self.send(&FromWorker::Outline { doc, items })?
                    }
                    None => self.outlining = None,
                }
            }
        }
    }

    /// Read what has arrived (waiting as told). False: the idle wait ran out.
    fn pump(&mut self, wait: Wait) -> io::Result<bool> {
        let timeout = match wait {
            Wait::No => 0,
            Wait::Idle(d) => d.as_millis() as i32,
            Wait::Forever => -1,
        };
        let mut pfd = libc::pollfd { fd: self.sock.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd
        let n = unsafe { libc::poll(&mut pfd, 1, timeout) };
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted { Ok(true) } else { Err(e) };
        }
        if n == 0 {
            return Ok(!matches!(wait, Wait::Idle(_)));
        }
        let mut buf = [0u8; 16 << 10];
        let got = self.sock.read(&mut buf)?;
        if got == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.input.push(&buf[..got]);
        while let Some(m) = self.input.next_message::<ToWorker>()? {
            match m {
                ToWorker::Cancel { id } => {
                    let before = self.queue.len();
                    self.queue.retain(|q| !matches!(q, ToWorker::Render { id: i, .. } | ToWorker::RenderFit { id: i, .. } if *i == id));
                    if self.queue.len() != before {
                        self.send(&FromWorker::Cancelled { id })?;
                    }
                }
                ToWorker::Sizes { doc, start, end } => self.sizes.push_back((doc, start, end)),
                ToWorker::Index { doc, start, end } => self.index.push_back((doc, start, end)),
                ToWorker::Shutdown => return Err(io::ErrorKind::UnexpectedEof.into()),
                other => self.queue.push_back(other),
            }
        }
        // More may be waiting; take it before choosing what to do next
        if got == buf.len() {
            return self.pump(Wait::No).map(|_| true);
        }
        Ok(true)
    }

    /// Opens and closes go first (renders depend on them), then the quick questions (outline,
    /// links, the file's edits on a page), then renders and edits in order (a render after an
    /// edit shows it), then text (it never holds up a render)
    fn next_job(&mut self) -> Option<ToWorker> {
        let pos = self
            .queue
            .iter()
            .position(|m| matches!(m, ToWorker::Open { .. } | ToWorker::Close { .. }))
            .or_else(|| self.queue.iter().position(|m| matches!(m, ToWorker::Outline { .. } | ToWorker::Links { .. } | ToWorker::Lift { .. })))
            .or_else(|| self.queue.iter().position(|m| !matches!(m, ToWorker::Text { .. })))
            .unwrap_or(0);
        self.queue.remove(pos)
    }

    fn open(&mut self, doc: DocId, path: &std::path::Path, password: Option<&Password>) -> io::Result<()> {
        let t = Instant::now();
        // The first page's render comes right after the open: while pdfium parses, commit the
        // memory it will draw into
        let prefault = self.trimmed.then(|| {
            let ptr = self.arena.slot_ptr(0) as usize;
            std::thread::spawn(move || {
                #[cfg(target_os = "linux")]
                // SAFETY: advice on the arena mapping, which outlives this thread (joined below)
                unsafe {
                    libc::madvise(ptr as *mut libc::c_void, PREFAULT_BYTES, 23);
                }
                let _ = ptr;
            })
        });
        self.trimmed = false;
        let result = open_any(&*self.backend, path, password);
        if let Some(t) = prefault {
            let _ = t.join();
        }
        match result {
            Ok(d) => {
                let first = d.page_size(0).unwrap_or((0., 0.));
                let pages = d.page_count();
                let title = d.title();
                let editable = d.editable();
                self.docs.insert(doc, d);
                self.send(&FromWorker::Opened { doc, pages, first, open_ms: ms(t.elapsed()), title, editable })
            }
            Err((error, message)) => self.send(&FromWorker::OpenFailed { doc, error, message }),
        }
    }

    /// One page of find's index, then back to see what has come in
    fn index_page(&mut self) -> io::Result<()> {
        let Some((doc, start, end)) = self.index.pop_front() else { return Ok(()) };
        if start + 1 < end {
            self.index.push_front((doc, start + 1, end));
        }
        match self.docs.get_mut(&doc) {
            Some(d) => {
                let text = d.text(start).text;
                self.send(&FromWorker::PageString { doc, page: start, text })
            }
            None => Ok(()),
        }
    }

    fn report_sizes(&mut self, doc: DocId, start: u32, end: u32) -> io::Result<()> {
        let Some(d) = self.docs.get(&doc) else { return Ok(()) };
        let end = end.min(d.page_count());
        if start >= end {
            return Ok(());
        }
        let stop = (start + SIZES_CHUNK).min(end);
        let sizes = (start..stop).map(|p| d.page_size(p).unwrap_or((0., 0.))).collect();
        if stop < end {
            self.sizes.push_front((doc, stop, end));
        }
        self.send(&FromWorker::Sizes { doc, start, sizes })
    }

    fn render(&mut self, id: ReqId, doc: DocId, spec: RenderSpec) -> io::Result<()> {
        if self.control.is_cancelled(id) {
            return self.send(&FromWorker::Cancelled { id });
        }
        let (w, h) = spec.out_size();
        if w == 0 || h == 0 || spec.out_bytes() > SLOT_BYTES {
            return self.send(&FromWorker::Failed { id, message: format!("bitmap {w}x{h} out of range") });
        }
        if !self.docs.contains_key(&doc) {
            return self.send(&FromWorker::Failed { id, message: "document isn't open".into() });
        }
        // The app frees slots as soon as it has copied them; wait for one if both are full
        let started = Instant::now();
        let slot = loop {
            if let Some(s) = self.control.claim_slot(id) {
                break s;
            }
            if self.control.is_cancelled(id) {
                return self.send(&FromWorker::Cancelled { id });
            }
            if started.elapsed() > Duration::from_secs(5) {
                return self.send(&FromWorker::Failed { id, message: "no free slot".into() });
            }
            std::thread::sleep(Duration::from_micros(200));
        };
        self.trimmed = false;
        self.control.set_running(id);
        let t = Instant::now();
        let target = Target { ptr: self.arena.slot_ptr(slot), w, h, stride: w * 4 };
        let control = &self.control;
        let cancelled = || control.is_cancelled(id);
        let d = self.docs.get_mut(&doc).expect("checked above");
        let mut result = d.render(&spec, &target, &cancelled);
        if spec.night && result == Ok(Outcome::Done) {
            // SAFETY: the slot is this request's (claimed above) and holds w x h BGRA pixels
            let px = unsafe { std::slice::from_raw_parts_mut(target.ptr, (target.stride * h) as usize) };
            crate::look::night(px);
            result = Ok(Outcome::Done);
        }
        self.control.set_running(0);
        match result {
            Ok(Outcome::Done) => {
                self.send(&FromWorker::Rendered { id, slot: slot as u8, w, h, ms: ms(t.elapsed()) })
            }
            Ok(Outcome::Cancelled) => {
                self.control.release_slot(slot);
                self.send(&FromWorker::Cancelled { id })
            }
            Err(message) => {
                self.control.release_slot(slot);
                self.send(&FromWorker::Failed { id, message })
            }
        }
    }

    fn trim(&mut self) {
        for s in 0..SLOTS {
            if self.control.slot_owner(s) == 0 {
                self.arena.trim(s);
            }
        }
        self.trimmed = true;
    }
}



/// Hand memory that's free again back to the system: what a save took (up to the file's size)
/// stays with this process otherwise, and it may be kept for hours before the next
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: a call into the allocator, which takes its own locks
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: usize) -> usize;
        }
        // SAFETY: as above; no zone means all of them, and a goal of 0 as much as there is
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// Open `path` even if it isn't UTF-8 (pdfium takes a C string through pdfium-render's `&str`):
/// such a file is opened here and pdfium reads it through its descriptor's path
fn open_any(backend: &dyn PdfBackend, path: &std::path::Path, password: Option<&Password>) -> Result<Box<dyn crate::backend::PdfDocument>, (crate::protocol::OpenError, String)> {
    if let Some(p) = path.to_str() {
        return backend.open(p, password);
    }
    let file = std::fs::File::open(path).map_err(|e| {
        let kind = if e.kind() == io::ErrorKind::NotFound { crate::protocol::OpenError::NotFound } else { crate::protocol::OpenError::Other };
        (kind, e.to_string())
    })?;
    let dir = if cfg!(target_os = "linux") { "/proc/self/fd" } else { "/dev/fd" };
    let r = backend.open(&format!("{dir}/{}", file.as_raw_fd()), password);
    // pdfium has its own descriptor by now
    drop(file);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_args_round_trip_and_anything_else_is_not_a_worker() {
        let a = WorkerArgs { sock: 7, control: 8, arena: 9, lib: "/opt/lib/libpdfium.so".into() };
        let mut argv = vec![OsString::from("folio")];
        argv.extend(a.to_args());
        let b = WorkerArgs::parse(&argv).unwrap();
        assert_eq!((b.sock, b.control, b.arena, b.lib), (7, 8, 9, PathBuf::from("/opt/lib/libpdfium.so")));
        assert!(WorkerArgs::parse(&["folio".into(), "a.pdf".into()]).is_none());
        assert!(WorkerArgs::parse(&["folio".into(), WORKER_FLAG.into(), "x".into()]).is_none());
        use std::os::unix::ffi::OsStrExt;
        let lib = PathBuf::from(OsStr::from_bytes(b"/opt/caf\xe9/libpdfium.so"));
        let w = WorkerArgs { sock: 3, control: 4, arena: 5, lib: lib.clone() };
        let mut args = vec![OsString::from("folio")];
        args.extend(w.to_args());
        let back = WorkerArgs::parse(&args).unwrap();
        assert_eq!((back.sock, back.control, back.arena, back.lib), (3, 4, 5, lib));
    }
}
