//! The app's side of the render workers: the pool, which workers are ready and which documents
//! each has open, how many requests each has in flight, and keeping them alive (a worker that
//! dies is replaced and reopens its documents, with their passwords and the reader's edits; one
//! that hangs is killed by the watchdog).
//!
//! Saves are written by workers of their own: see `saver`.

use crate::saver::{Savers, SAVERS};
use folio_engine::markup::PageMarks;
use folio_engine::{DocId, Event, Password, Pool, PoolConfig, ReqId, RenderSpec, Sink, ToWorker};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Requests a worker holds at once: one rendering, one waiting, so it never idles between them
pub const DEPTH: usize = 2;

#[derive(Default)]
struct Worker {
    ready: bool,
    /// Whether it runs the same program as the app (one restarted after an update may not)
    own: bool,
    life: u32,
    /// The documents this worker has open (once it says so)
    opened: HashSet<DocId>,
    /// Requests sent and not yet answered, and whose they are (a closed document's too, until
    /// the worker says so, so a worker never holds more than DEPTH)
    inflight: HashMap<ReqId, DocId>,
}

/// A document the workers have open
struct Open {
    id: DocId,
    path: PathBuf,
    /// What opened it, for a worker that replaces one and for saving. Here and in the prompt's
    /// field only, and gone when the document is closed.
    password: Option<Password>,
    /// The reader's edits every worker draws, by page
    markup: BTreeMap<u32, PageMarks>,
    /// Workers that died with its request in hand, or before they had it open
    blame: u32,
}

pub struct Engine {
    pub(crate) savers: Savers,
    pool: Option<Pool>,
    /// Why there's no engine (no pdfium), for the empty state
    pub error: Option<String>,
    workers: Vec<Worker>,
    next_id: ReqId,
    next_doc: DocId,
    /// The documents every worker should have open, the one in front last
    docs: Vec<Open>,
    deaths: VecDeque<Instant>,
    pub respawns: u32,
    /// Documents closed because they kept stopping the workers, with their edits (taken by the
    /// app)
    pub gave_up: Vec<(DocId, BTreeMap<u32, PageMarks>)>,
}

pub fn worker_count() -> usize {
    kiln_core::env::parse::<usize>("FOLIO_WORKERS").unwrap_or(4).clamp(1, 8)
}

impl Engine {
    /// Start the workers now (before the window), so pdfium loads while GPUI starts
    pub fn start(sink: Sink) -> Engine {
        let n = worker_count();
        let mut e = Engine {
            savers: Savers::default(),
            pool: None,
            error: None,
            workers: (0..n).map(|_| Worker { own: true, ..Default::default() }).collect(),
            next_id: 1,
            next_doc: 1,
            docs: Vec::new(),
            deaths: VecDeque::new(),
            respawns: 0,
            gave_up: Vec::new(),
        };
        let Some(lib) = folio_engine::find_pdfium() else {
            e.error = Some("Folio's PDF engine (libpdfium) is missing. Run script/fetch-pdfium, or set FOLIO_PDFIUM.".into());
            return e;
        };
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("folio"));
        let cfg = PoolConfig { workers: n, exe, lib };
        e.savers = Savers::new(cfg.clone(), sink.clone());
        match Pool::spawn(cfg, sink) {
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

    /// A number for a document no worker has been told of yet
    pub fn new_doc(&mut self) -> DocId {
        let doc = self.next_doc;
        self.next_doc += 1;
        doc
    }

    /// Every worker opens `path`, as a new document
    pub fn open(&mut self, path: &Path, password: Option<Password>) -> DocId {
        let doc = self.new_doc();
        self.reopen(doc, path, password, BTreeMap::new());
        doc
    }

    /// Every worker opens `path` as `doc`, with the reader's edits to it so far
    pub fn reopen(&mut self, doc: DocId, path: &Path, password: Option<Password>, markup: BTreeMap<u32, PageMarks>) {
        self.close(doc);
        self.broadcast(&ToWorker::Open { doc, path: path.to_path_buf(), password: password.clone() });
        for (&page, marks) in &markup {
            self.broadcast(&ToWorker::Markup { doc, page, marks: Some(marks.clone()) });
        }
        self.docs.push(Open { id: doc, path: path.to_path_buf(), password, markup, blame: 0 });
    }

    /// `doc` is the one in front now: a worker that starts opens it first
    pub fn bring_front(&mut self, doc: DocId) {
        if let Some(i) = self.docs.iter().position(|d| d.id == doc) {
            let d = self.docs.remove(i);
            self.docs.push(d);
        }
    }

    pub fn has(&self, doc: DocId) -> bool {
        self.docs.iter().any(|d| d.id == doc)
    }

    fn get(&mut self, doc: DocId) -> Option<&mut Open> {
        self.docs.iter_mut().find(|d| d.id == doc)
    }

    /// Close a document: its requests are cancelled (and still count until answered)
    pub fn close(&mut self, doc: DocId) {
        for i in 0..self.workers.len() {
            let ids: Vec<ReqId> = self.workers[i].inflight.iter().filter(|(_, d)| **d == doc).map(|(id, _)| *id).collect();
            for id in ids {
                self.cancel(i, id);
            }
            self.workers[i].opened.remove(&doc);
        }
        if self.has(doc) {
            self.docs.retain(|d| d.id != doc);
            self.broadcast(&ToWorker::Close { doc });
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

    /// Workers that have `doc` open and room for another request, least busy first
    pub fn free_workers(&self, doc: DocId) -> Vec<usize> {
        let mut v = self.open_workers(doc);
        v.retain(|&i| self.held(i) < DEPTH);
        v
    }

    /// A worker with `doc` open, the least busy (for small questions: the outline, a page's
    /// links; a worker answers those before renders)
    pub fn any_open_worker(&self, doc: DocId) -> Option<usize> {
        self.open_workers(doc).first().copied()
    }

    /// A render worker that could write a save: ready, of this very program, the least busy
    pub fn own_worker(&self) -> Option<usize> {
        (0..self.workers.len()).filter(|&i| self.workers[i].ready && self.workers[i].own).min_by_key(|&i| self.held(i))
    }

    /// Whether what's sent to `worker` goes by way of a thread, as it won't read it for long
    pub fn set_aside(&mut self, worker: usize, on: bool) {
        if let Some(p) = self.pool.as_mut() {
            p.set_aside(worker, on);
        }
    }

    /// The workers with `doc` open, least busy first (not one that's lent for a save)
    pub fn open_workers(&self, doc: DocId) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.workers.len()).filter(|&i| self.workers[i].opened.contains(&doc) && !self.savers.has_lent(i)).collect();
        v.sort_by_key(|&i| self.held(i));
        v
    }

    /// Room for this many more of `doc`'s requests right now
    pub fn capacity(&self, doc: DocId) -> usize {
        self.free_workers(doc).iter().map(|&i| DEPTH - self.held(i)).sum()
    }

    /// Send a render of `doc` to `worker`; its id
    pub fn render(&mut self, worker: usize, doc: DocId, spec: RenderSpec) -> Option<ReqId> {
        let id = self.next_id;
        self.next_id += 1;
        if !self.send(worker, &ToWorker::Render { id, doc, spec }) {
            return None;
        }
        self.workers[worker].inflight.insert(id, doc);
        Some(id)
    }

    /// Ask `worker` for the first page at the fit-width size a view `view_w` wide at `scale`
    /// will want (sent with the Open, before the window or the page's size is known)
    pub fn render_fit(&mut self, worker: usize, doc: DocId, view_w: f64, pad: f64, scale: f64, max_px: u64) -> Option<ReqId> {
        let id = self.next_id;
        self.next_id += 1;
        let m = ToWorker::RenderFit { id, doc, view_w: view_w as f32, pad: pad as f32, scale: scale as f32, max_px: max_px.min(u32::MAX as u64) as u32 };
        if !self.send(worker, &m) {
            return None;
        }
        self.workers[worker].inflight.insert(id, doc);
        Some(id)
    }

    pub fn cancel(&mut self, worker: usize, id: ReqId) {
        if let Some(p) = self.pool.as_mut() {
            p.cancel(worker, id);
        }
    }

    /// Keep track of worker lives and what each holds; respawn the dead. The document an event
    /// is about, if it's about one.
    pub fn on_event(&mut self, ev: &Event) -> Option<DocId> {
        match ev {
            Event::Ready { worker, .. } if *worker >= SAVERS => {
                self.saver_ready(*worker);
                None
            }
            Event::Died { worker, .. } if *worker >= SAVERS => {
                self.saver_died(*worker);
                None
            }
            Event::Saved { worker, id, result } => {
                self.save_done(*worker, *id, result.clone());
                None
            }
            Event::Ready { worker, life, init_ms } => {
                crate::trace(format_args!("worker {worker} ready (pdfium init {init_ms:.1} ms)"));
                let w = &mut self.workers[*worker];
                w.ready = true;
                w.life = *life;
                None
            }
            Event::Opened { worker, doc, .. } => {
                if self.has(*doc) {
                    self.workers[*worker].opened.insert(*doc);
                }
                Some(*doc)
            }
            Event::Rendered { worker, id, .. } | Event::Failed { worker, id, .. } | Event::Cancelled { worker, id } => {
                let doc = self.workers[*worker].inflight.remove(id);
                if self.savers.has_lent(*worker) {
                    self.give_saves();
                }
                doc
            }
            Event::Died { worker, life } => {
                let current = self.pool.as_ref().is_some_and(|p| p.life(*worker) == *life);
                if !current {
                    return None;
                }
                log::warn!("render worker {worker} (life {life}) died; starting another");
                let w = &mut self.workers[*worker];
                w.ready = false;
                let opened = std::mem::take(&mut w.opened);
                // What it was drawing (the oldest request), else a document it was still opening
                let hit = w.inflight.iter().min_by_key(|(id, _)| **id).map(|(_, d)| *d);
                w.inflight.clear();
                let hit = hit.or_else(|| self.docs.iter().rev().map(|d| d.id).find(|d| !opened.contains(d)));
                if let Some(d) = hit.and_then(|d| self.get(d)) {
                    d.blame += 1;
                }
                self.restart(*worker);
                self.lent_died(*worker);
                None
            }
            Event::OpenFailed { doc, .. }
            | Event::Sizes { doc, .. }
            | Event::Outline { doc, .. }
            | Event::Links { doc, .. }
            | Event::Text { doc, .. }
            | Event::PageString { doc, .. }
            | Event::Lifted { doc, .. } => Some(*doc),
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
            // One document among several is behind it: the others go on without it
            let worst = self.docs.iter().max_by_key(|d| d.blame).filter(|d| d.blame > 4 && self.docs.len() > 1).map(|d| d.id);
            if let Some(doc) = worst {
                log::error!("document {doc} keeps stopping the render workers; closed");
                self.deaths.clear();
                let marks = self.park(doc);
                self.gave_up.push((doc, marks));
                return self.restart(worker);
            }
            self.error = Some("Folio's PDF engine keeps stopping. Try reopening the document.".into());
            return;
        }
        self.workers[worker].own = self.savers.same_app();
        let Some(pool) = self.pool.as_mut() else { return };
        if let Err(e) = pool.respawn(worker) {
            log::error!("can't restart render worker {worker}: {e}");
            return;
        }
        self.respawns += 1;
        for d in self.docs.iter().rev() {
            pool.send(worker, &ToWorker::Open { doc: d.id, path: d.path.clone(), password: d.password.clone() });
            for (&page, marks) in &d.markup {
                pool.send(worker, &ToWorker::Markup { doc: d.id, page, marks: Some(marks.clone()) });
            }
        }
    }

    /// Every worker draws `marks` on `doc`'s `page` in place of the file's own edits there
    /// (renders sent after this show them)
    pub fn set_markup(&mut self, doc: DocId, page: u32, marks: PageMarks) {
        if !self.has(doc) {
            return;
        }
        self.broadcast(&ToWorker::Markup { doc, page, marks: Some(marks.clone()) });
        if let Some(d) = self.get(doc) {
            d.markup.insert(page, marks);
        }
    }

    /// Ask for the Folio edits the file has on `page` (answered by `Event::Lifted`)
    pub fn lift(&mut self, doc: DocId, page: u32) -> bool {
        let Some(w) = self.any_open_worker(doc) else { return false };
        self.send(w, &ToWorker::Lift { doc, page })
    }

    /// `doc` is now at `path` (saved there): a worker that replaces one opens it there
    pub fn moved(&mut self, doc: DocId, path: &Path) {
        if let Some(d) = self.get(doc) {
            d.path = path.to_path_buf();
        }
    }

    /// Take a document out of the workers, to open again later: its edits as they draw them
    pub fn park(&mut self, doc: DocId) -> BTreeMap<u32, PageMarks> {
        let marks = self.get(doc).map(|d| std::mem::take(&mut d.markup)).unwrap_or_default();
        self.close(doc);
        marks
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

    pub fn pid(&self, worker: usize) -> Option<u32> {
        self.pool.as_ref().and_then(|p| p.pid(worker))
    }

    pub fn life(&self, worker: usize) -> u32 {
        self.workers[worker].life
    }

    pub fn shutdown(&mut self) {
        self.stop_savers();
        if let Some(mut p) = self.pool.take() {
            p.shutdown();
        }
    }
}
