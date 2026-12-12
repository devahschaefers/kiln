//! The app's side of the render workers: the pool, which workers are ready and have the current
//! document open, how many requests each has in flight, and keeping them alive (a worker that
//! dies is replaced and reopens the document; one that hangs is killed by the watchdog).

use folio_engine::markup::Stamp;
use folio_engine::{DocId, Event, Pool, PoolConfig, ReqId, RenderSpec, Sink, ToWorker};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Requests a worker holds at once: one rendering, one waiting, so it never idles between them
pub const DEPTH: usize = 2;

#[derive(Default)]
struct Worker {
    ready: bool,
    life: u32,
    /// The document this worker has open (the current one, once it says so)
    opened: Option<DocId>,
    /// Requests sent and not yet answered (a closed document's too, until the worker says so,
    /// so a worker never holds more than DEPTH)
    inflight: HashSet<ReqId>,
}

pub struct Engine {
    pool: Option<Pool>,
    /// Why there's no engine (no pdfium), for the empty state
    pub error: Option<String>,
    workers: Vec<Worker>,
    next_id: ReqId,
    next_doc: DocId,
    /// The document every worker should have open
    pub doc: Option<(DocId, PathBuf)>,
    deaths: VecDeque<Instant>,
    pub respawns: u32,
    /// The reader's edits every worker draws, by page (sent again to a worker that replaces one)
    markup: BTreeMap<u32, Vec<Stamp>>,
    next_save: u64,
}

pub fn worker_count() -> usize {
    kiln_core::env::parse::<usize>("FOLIO_WORKERS").unwrap_or(4).clamp(1, 8)
}

impl Engine {
    /// Start the workers now (before the window), so pdfium loads while GPUI starts
    pub fn start(sink: Sink) -> Engine {
        let n = worker_count();
        let mut e = Engine {
            pool: None,
            error: None,
            workers: (0..n).map(|_| Worker::default()).collect(),
            next_id: 1,
            next_doc: 1,
            doc: None,
            deaths: VecDeque::new(),
            respawns: 0,
            markup: BTreeMap::new(),
            next_save: 1,
        };
        let Some(lib) = folio_engine::find_pdfium() else {
            e.error = Some("Folio's PDF engine (libpdfium) is missing. Run script/fetch-pdfium, or set FOLIO_PDFIUM.".into());
            return e;
        };
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("folio"));
        match Pool::spawn(PoolConfig { workers: n, exe, lib }, sink) {
            Ok(p) => e.pool = Some(p),
            Err(err) => e.error = Some(format!("Folio couldn't start its PDF engine: {err}")),
        }
        e
    }

    pub fn workers(&self) -> usize {
        self.workers.len()
    }

    pub fn ready_count(&self) -> usize {
        self.workers.iter().filter(|w| w.ready).count()
    }

    pub fn open(&mut self, path: &Path) -> DocId {
        let doc = self.next_doc;
        self.next_doc += 1;
        self.close();
        self.doc = Some((doc, path.to_path_buf()));
        self.broadcast(&ToWorker::Open { doc, path: path.to_path_buf() });
        doc
    }

    /// Close the document: its requests are cancelled (and still count until answered)
    pub fn close(&mut self) {
        for i in 0..self.workers.len() {
            let ids: Vec<ReqId> = self.workers[i].inflight.iter().copied().collect();
            for id in ids {
                self.cancel(i, id);
            }
        }
        if let Some((old, _)) = self.doc.take() {
            self.broadcast(&ToWorker::Close { doc: old });
        }
        self.markup.clear();
        for w in &mut self.workers {
            w.opened = None;
        }
    }

    /// Requests `worker` holds now
    pub fn held(&self, worker: usize) -> usize {
        self.workers[worker].inflight.len()
    }

    fn broadcast(&mut self, m: &ToWorker) {
        if let Some(p) = self.pool.as_mut() {
            p.broadcast(m);
        }
    }

    pub fn send(&mut self, worker: usize, m: &ToWorker) -> bool {
        self.pool.as_mut().is_some_and(|p| p.send(worker, m))
    }

    /// Workers that have the current document open and room for another request, least busy first
    pub fn free_workers(&self) -> Vec<usize> {
        let Some((doc, _)) = self.doc else { return Vec::new() };
        let mut v: Vec<usize> =
            (0..self.workers.len()).filter(|&i| self.workers[i].opened == Some(doc) && self.held(i) < DEPTH).collect();
        v.sort_by_key(|&i| self.held(i));
        v
    }

    /// A worker with the current document open, the least busy (for small questions: the
    /// outline, a page's links; a worker answers those before renders)
    pub fn any_open_worker(&self) -> Option<usize> {
        let (doc, _) = self.doc.as_ref()?;
        (0..self.workers.len()).filter(|&i| self.workers[i].opened == Some(*doc)).min_by_key(|&i| self.held(i))
    }

    /// Room for this many more requests right now
    /// The workers with the document open, least busy first
    pub fn open_workers(&self) -> Vec<usize> {
        let Some((doc, _)) = self.doc else { return Vec::new() };
        let mut v: Vec<usize> = (0..self.workers.len()).filter(|&i| self.workers[i].opened == Some(doc)).collect();
        v.sort_by_key(|&i| self.held(i));
        v
    }

    pub fn capacity(&self) -> usize {
        self.free_workers().iter().map(|&i| DEPTH - self.held(i)).sum()
    }

    /// Send a render to `worker`; its id
    pub fn render(&mut self, worker: usize, spec: RenderSpec) -> Option<ReqId> {
        let (doc, _) = self.doc.clone()?;
        let id = self.next_id;
        self.next_id += 1;
        if !self.send(worker, &ToWorker::Render { id, doc, spec }) {
            return None;
        }
        self.workers[worker].inflight.insert(id);
        Some(id)
    }

    /// Ask `worker` for the first page at the fit-width size a view `view_w` wide at `scale`
    /// will want (sent with the Open, before the window or the page's size is known)
    pub fn render_fit(&mut self, worker: usize, view_w: f64, pad: f64, scale: f64, max_px: u64) -> Option<ReqId> {
        let (doc, _) = self.doc.clone()?;
        let id = self.next_id;
        self.next_id += 1;
        let m = ToWorker::RenderFit { id, doc, view_w: view_w as f32, pad: pad as f32, scale: scale as f32, max_px: max_px.min(u32::MAX as u64) as u32 };
        if !self.send(worker, &m) {
            return None;
        }
        self.workers[worker].inflight.insert(id);
        Some(id)
    }

    pub fn cancel(&mut self, worker: usize, id: ReqId) {
        if let Some(p) = self.pool.as_mut() {
            p.cancel(worker, id);
        }
    }

    /// Keep track of worker lives and what each holds; respawn the dead
    pub fn on_event(&mut self, ev: &Event) {
        match ev {
            Event::Ready { worker, life, init_ms } => {
                crate::trace(format_args!("worker {worker} ready (pdfium init {init_ms:.1} ms)"));
                let w = &mut self.workers[*worker];
                w.ready = true;
                w.life = *life;
            }
            Event::Opened { worker, doc, .. } => {
                if self.doc.as_ref().is_some_and(|(d, _)| d == doc) {
                    self.workers[*worker].opened = Some(*doc);
                }
            }
            Event::Rendered { worker, id, .. } | Event::Failed { worker, id, .. } | Event::Cancelled { worker, id } => {
                self.workers[*worker].inflight.remove(id);
            }
            Event::Died { worker, life } => {
                let current = self.pool.as_ref().is_some_and(|p| p.life(*worker) == *life);
                if !current {
                    return;
                }
                log::warn!("render worker {worker} (life {life}) died; starting another");
                let w = &mut self.workers[*worker];
                w.ready = false;
                w.opened = None;
                w.inflight.clear();
                self.restart(*worker);
            }
            _ => {}
        }
    }

    fn restart(&mut self, worker: usize) {
        let now = Instant::now();
        self.deaths.push_back(now);
        while self.deaths.front().is_some_and(|t| now - *t > Duration::from_secs(10)) {
            self.deaths.pop_front();
        }
        // A crash loop (a broken library, a machine out of memory): stop trying
        if self.deaths.len() > 12 {
            self.error = Some("Folio's PDF engine keeps stopping. Try reopening the document.".into());
            return;
        }
        let Some(pool) = self.pool.as_mut() else { return };
        if let Err(e) = pool.respawn(worker) {
            log::error!("can't restart render worker {worker}: {e}");
            return;
        }
        self.respawns += 1;
        if let Some((doc, path)) = self.doc.clone() {
            pool.send(worker, &ToWorker::Open { doc, path });
            for (&page, stamps) in &self.markup {
                pool.send(worker, &ToWorker::Markup { doc, page, stamps: Some(stamps.clone()) });
            }
        }
    }

    /// Every worker draws `stamps` on `page` in place of the file's own edits there (renders
    /// sent after this show them)
    pub fn set_markup(&mut self, page: u32, stamps: Vec<Stamp>) {
        let Some((doc, _)) = self.doc.clone() else { return };
        self.broadcast(&ToWorker::Markup { doc, page, stamps: Some(stamps.clone()) });
        self.markup.insert(page, stamps);
    }

    /// Ask for the Folio edits the file has on `page` (answered by `Event::Lifted`)
    pub fn lift(&mut self, page: u32) -> bool {
        let Some((doc, _)) = self.doc.clone() else { return false };
        let Some(w) = self.any_open_worker() else { return false };
        self.send(w, &ToWorker::Lift { doc, page })
    }

    /// Write `src` with `pages`' edits to `out` (answered by `Event::Saved` with the id): the
    /// id, and the worker doing it
    pub fn save(&mut self, src: PathBuf, out: PathBuf, pages: Vec<(u32, Vec<Stamp>)>) -> Option<(u64, usize)> {
        let w = self.any_open_worker().or_else(|| (0..self.workers.len()).find(|&i| self.workers[i].ready))?;
        let id = self.next_save;
        self.next_save += 1;
        self.send(w, &ToWorker::Save { id, src, out, pages }).then_some((id, w))
    }

    /// The document is now at `path` (saved there): a worker that replaces one opens it there
    pub fn moved(&mut self, path: &Path) {
        if let Some((_, p)) = self.doc.as_mut() {
            *p = path.to_path_buf();
        }
    }

    /// Kill a worker that's stuck (its death then restarts it)
    pub fn kill(&mut self, worker: usize) {
        if let Some(p) = self.pool.as_mut() {
            log::warn!("render worker {worker} is stuck; restarting it");
            p.kill(worker);
        }
    }

    /// The workers' process ids (for the dev steps)
    pub fn pids(&self) -> Vec<u32> {
        self.pool.as_ref().map_or(Vec::new(), |p| (0..p.len()).filter_map(|i| p.pid(i)).collect())
    }

    pub fn life(&self, worker: usize) -> u32 {
        self.workers[worker].life
    }

    pub fn shutdown(&mut self) {
        if let Some(mut p) = self.pool.take() {
            p.shutdown();
        }
    }
}
