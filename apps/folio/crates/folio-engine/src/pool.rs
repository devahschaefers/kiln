//! The app's side of the workers: spawn them (pre-spawned at startup, so loading pdfium is off
//! every critical path), send them work, and turn what they send back into [`Event`]s. Each
//! worker has a reader thread that copies finished bitmaps out of the shared arena at once and
//! frees the slot, so the UI thread never touches shared memory or blocks on a socket.
//!
//! A worker that dies (its socket closes) is reported as [`Event::Died`]; the owner decides
//! whether to [`Pool::respawn`] it. A stuck one is [`Pool::kill`]ed by the owner's watchdog.

use crate::protocol::{DocId, FromWorker, Message, OpenError, ReqId, ToWorker};
use crate::shm::{Arena, Control};
use crate::worker::WorkerArgs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

/// A finished bitmap: BGRA, rows `w * 4` bytes apart
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bitmap({}x{})", self.w, self.h)
    }
}

/// What the workers say, tagged with which worker (and which life of it) said it
#[derive(Debug)]
pub enum Event {
    Ready { worker: usize, life: u32, init_ms: f32 },
    Opened { worker: usize, doc: DocId, pages: u32, first: (f32, f32), open_ms: f32, title: String, editable: bool },
    OpenFailed { worker: usize, doc: DocId, error: OpenError, message: String },
    Sizes { worker: usize, doc: DocId, start: u32, sizes: Vec<(f32, f32)> },
    Rendered { worker: usize, id: ReqId, bitmap: Bitmap, render_ms: f32, copy_ms: f32 },
    Failed { worker: usize, id: ReqId, message: String },
    Cancelled { worker: usize, id: ReqId },
    Outline { worker: usize, doc: DocId, items: Vec<crate::protocol::OutlineItem> },
    Links { worker: usize, doc: DocId, page: u32, links: Vec<crate::protocol::Link> },
    Text { worker: usize, doc: DocId, page: u32, text: std::sync::Arc<crate::text::PageText> },
    PageString { worker: usize, doc: DocId, page: u32, text: std::sync::Arc<str> },
    /// The Folio edits a page of the file holds
    Lifted { worker: usize, doc: DocId, page: u32, items: Vec<crate::markup::Lifted> },
    /// How a save went
    Saved { worker: usize, id: u64, result: Result<crate::markup::Saved, (crate::markup::SaveError, String)> },
    /// The worker's socket closed: it exited, crashed or was killed
    Died { worker: usize, life: u32 },
}

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Clone, Debug)]
pub struct PoolConfig {
    pub workers: usize,
    /// The binary to start (the app's own)
    pub exe: PathBuf,
    pub lib: PathBuf,
}

/// Messages this big go to a worker through a thread of their own (a document's edits carry
/// images; a write that size would wait for the worker to read, holding up the app)
const BIG: usize = 8 << 10;

/// A worker's writer thread for big messages: what's queued, and how many bytes of it are yet to
/// be written (while any are, every message goes this way, so order is kept)
struct Big {
    tx: std::sync::mpsc::Sender<Vec<u8>>,
    queued: Arc<std::sync::atomic::AtomicUsize>,
}

struct Worker {
    life: u32,
    child: Option<Child>,
    tx: Option<UnixStream>,
    big: Option<Big>,
    control: Option<Arc<Control>>,
    spawned: Instant,
    /// It won't read its socket for long (it's saving): every message goes the big ones' way
    aside: bool,
}

pub struct Pool {
    cfg: PoolConfig,
    sink: Sink,
    workers: Vec<Worker>,
}

impl Pool {
    /// Start `cfg.workers` workers. They load pdfium in parallel and say [`Event::Ready`].
    pub fn spawn(cfg: PoolConfig, sink: Sink) -> io::Result<Pool> {
        let mut pool = Pool { cfg, sink, workers: Vec::new() };
        for i in 0..pool.cfg.workers {
            pool.workers.push(Worker { life: 0, child: None, tx: None, big: None, control: None, spawned: Instant::now(), aside: false });
            pool.start(i)?;
        }
        Ok(pool)
    }

    pub fn len(&self) -> usize {
        self.workers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.workers.is_empty()
    }

    pub fn life(&self, worker: usize) -> u32 {
        self.workers[worker].life
    }

    pub fn pid(&self, worker: usize) -> Option<u32> {
        self.workers[worker].child.as_ref().map(|c| c.id())
    }

    fn start(&mut self, i: usize) -> io::Result<()> {
        let control = Arc::new(Control::create()?);
        let arena = Arc::new(Arena::create()?);
        let (ours, theirs) = UnixStream::pair()?;
        let args = WorkerArgs {
            sock: theirs.as_raw_fd(),
            control: control.fd(),
            arena: arena.fd(),
            lib: self.cfg.lib.clone(),
        };
        let keep = [args.sock, args.control, args.arena];
        let mut cmd = Command::new(&self.cfg.exe);
        cmd.args(args.to_args()).stdin(Stdio::null()).stdout(Stdio::null());
        #[cfg(target_os = "linux")]
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: only async-signal-safe calls between fork and exec: let the three descriptors
        // through exec (they're close-on-exec in the app), and on Linux die with the app
        unsafe {
            cmd.pre_exec(move || {
                for fd in keep {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                // Set before exec (it survives it), so there is no moment in which the app can
                // die unnoticed; if it already died since the fork, don't start at all
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        return Err(io::Error::from_raw_os_error(libc::ESRCH));
                    }
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        drop(theirs);
        let w = &mut self.workers[i];
        w.life += 1;
        let life = w.life;
        let reader = ours.try_clone()?;
        let mut writer = ours.try_clone()?;
        let (btx, brx) = std::sync::mpsc::channel::<Vec<u8>>();
        let queued = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let q = queued.clone();
        std::thread::Builder::new().name(format!("folio-worker-{i}-out")).spawn(move || {
            for bytes in brx {
                let ok = writer.write_all(&bytes).is_ok();
                q.fetch_sub(bytes.len(), std::sync::atomic::Ordering::AcqRel);
                if !ok {
                    break;
                }
            }
        })?;
        w.big = Some(Big { tx: btx, queued });
        w.tx = Some(ours);
        w.child = Some(child);
        w.control = Some(control.clone());
        w.spawned = Instant::now();
        w.aside = false;
        let sink = self.sink.clone();
        std::thread::Builder::new()
            .name(format!("folio-worker-{i}"))
            .spawn(move || read_loop(i, life, reader, control, arena, sink))?;
        Ok(())
    }

    /// Send to one worker; false if it's gone (its death is reported separately)
    pub fn send(&mut self, worker: usize, msg: &ToWorker) -> bool {
        let w = &mut self.workers[worker];
        let Some(tx) = w.tx.as_mut() else { return false };
        let bytes = msg.encode();
        if let Some(big) = w.big.as_ref() {
            use std::sync::atomic::Ordering;
            if w.aside || bytes.len() >= BIG || big.queued.load(Ordering::Acquire) > 0 {
                big.queued.fetch_add(bytes.len(), Ordering::AcqRel);
                return big.tx.send(bytes).is_ok();
            }
        }
        match tx.write_all(&bytes) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("worker {worker}: send failed: {e}");
                false
            }
        }
    }

    /// Whether `worker` is busy for long, so that what's sent to it must not wait for it
    pub fn set_aside(&mut self, worker: usize, on: bool) {
        self.workers[worker].aside = on;
    }

    /// Whether the worker's process still runs (its death may not have been reported yet)
    pub fn alive(&mut self, worker: usize) -> bool {
        self.workers[worker].child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    pub fn broadcast(&mut self, msg: &ToWorker) {
        for i in 0..self.workers.len() {
            self.send(i, msg);
        }
    }

    /// Stop request `id` on `worker`: mid-render through the control block, or before it starts
    pub fn cancel(&mut self, worker: usize, id: ReqId) {
        if let Some(c) = &self.workers[worker].control {
            c.cancel(id);
        }
        self.send(worker, &ToWorker::Cancel { id });
    }

    /// What `worker` is rendering now (0: nothing)
    pub fn running(&self, worker: usize) -> u64 {
        self.workers[worker].control.as_ref().map_or(0, |c| c.running())
    }

    /// Kill a stuck worker; its reader reports [`Event::Died`]
    pub fn kill(&mut self, worker: usize) {
        let w = &mut self.workers[worker];
        if let Some(child) = w.child.as_mut() {
            let _ = child.kill();
        }
        w.big = None;
        if let Some(tx) = w.tx.take() {
            let _ = tx.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Replace a dead worker with a fresh one (the owner re-opens its documents)
    pub fn respawn(&mut self, worker: usize) -> io::Result<()> {
        self.reap(worker);
        self.start(worker)
    }

    fn reap(&mut self, worker: usize) {
        let w = &mut self.workers[worker];
        w.tx = None;
        w.big = None;
        w.control = None;
        if let Some(mut child) = w.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Ask every worker to exit and wait for them (briefly; then kill)
    pub fn shutdown(&mut self) {
        self.broadcast(&ToWorker::Shutdown);
        let deadline = Instant::now() + std::time::Duration::from_millis(300);
        for w in &mut self.workers {
            w.tx = None;
            w.big = None;
            if let Some(mut child) = w.child.take() {
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(5)),
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                    }
                }
            }
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn read_loop(worker: usize, life: u32, mut rx: UnixStream, control: Arc<Control>, arena: Arc<Arena>, sink: Sink) {
    loop {
        let msg = match FromWorker::read_from(&mut rx) {
            Ok(Some(m)) => m,
            Ok(None) => break,
            Err(e) => {
                log::warn!("worker {worker}: {e}");
                break;
            }
        };
        let ev = match msg {
            FromWorker::Ready { init_ms, .. } => Event::Ready { worker, life, init_ms },
            FromWorker::Opened { doc, pages, first, open_ms, title, editable } => Event::Opened { worker, doc, pages, first, open_ms, title, editable },
            FromWorker::OpenFailed { doc, error, message } => Event::OpenFailed { worker, doc, error, message },
            FromWorker::Sizes { doc, start, sizes } => Event::Sizes { worker, doc, start, sizes },
            FromWorker::Rendered { id, slot, w, h, ms } => {
                let t = Instant::now();
                let slot = slot as usize;
                if slot >= crate::shm::SLOTS || control.slot_owner(slot) != id {
                    log::warn!("worker {worker}: bad slot {slot} for {id}");
                    break;
                }
                let Some(len) = bitmap_len(w, h) else {
                    // Only a broken worker says this: it goes (and is respawned), the request
                    // with it
                    log::warn!("worker {worker}: a {w}x{h} bitmap for {id} doesn't fit a slot");
                    control.free_slot(slot);
                    break;
                };
                let mut data = big_vec(len);
                // SAFETY: the worker owns nothing in this slot until we free it below
                data.extend_from_slice(unsafe { arena.slot(slot, len) });
                control.free_slot(slot);
                Event::Rendered { worker, id, bitmap: Bitmap { w, h, data }, render_ms: ms, copy_ms: t.elapsed().as_secs_f32() * 1000. }
            }
            FromWorker::Failed { id, message } => Event::Failed { worker, id, message },
            FromWorker::Cancelled { id } => Event::Cancelled { worker, id },
            FromWorker::Outline { doc, items } => Event::Outline { worker, doc, items },
            FromWorker::Links { doc, page, links } => Event::Links { worker, doc, page, links },
            FromWorker::Text { doc, page, text } => Event::Text { worker, doc, page, text: std::sync::Arc::from(text) },
            FromWorker::PageString { doc, page, text } => Event::PageString { worker, doc, page, text: std::sync::Arc::from(text) },
            FromWorker::Lifted { doc, page, items } => Event::Lifted { worker, doc, page, items },
            FromWorker::Saved { id, result } => Event::Saved { worker, id, result },
        };
        sink(ev);
    }
    // Make sure the worker goes too (it exits when its socket closes)
    let _ = rx.shutdown(std::net::Shutdown::Both);
    sink(Event::Died { worker, life });
}

/// The byte length of a `w`×`h` BGRA bitmap, if it's a real one that fits a slot
fn bitmap_len(w: u32, h: u32) -> Option<usize> {
    let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    (w > 0 && h > 0 && len <= crate::shm::SLOT_BYTES).then_some(len)
}



/// An empty Vec with room for `len` bytes. A big one asks the kernel for huge pages, so filling
/// a 20 MB bitmap takes a few dozen page faults instead of five thousand (most of a copy's cost).
fn big_vec(len: usize) -> Vec<u8> {
    #[cfg(target_os = "linux")]
    const HUGE: usize = 2 << 20;
    let v: Vec<u8> = Vec::with_capacity(len);
    #[cfg(target_os = "linux")]
    if len >= 4 * HUGE {
        let start = v.as_ptr() as usize;
        let aligned = (start + HUGE - 1) & !(HUGE - 1);
        let end = (start + len) & !(HUGE - 1);
        if end > aligned {
            // SAFETY: advice on memory this Vec owns and hasn't touched yet
            unsafe { libc::madvise(aligned as *mut libc::c_void, end - aligned, libc::MADV_HUGEPAGE) };
        }
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bitmap_must_be_real_and_fit_a_slot() {
        assert_eq!(super::bitmap_len(2, 3), Some(24));
        assert_eq!(super::bitmap_len(0, 3), None);
        assert_eq!(super::bitmap_len(4096, 4096), Some(64 << 20));
        assert_eq!(super::bitmap_len(4096, 4097), None);
        assert_eq!(super::bitmap_len(u32::MAX, u32::MAX), None);
    }
}
