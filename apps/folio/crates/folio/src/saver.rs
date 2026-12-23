//! Who writes a save: a worker process that does nothing else, so neither the viewer's requests
//! nor their time limits have any business with it.
//!
//! One is started soon after launch and kept, because by the time there's something to save the
//! app may have been moved or updated on disk, and what's at its path then is gone or speaks
//! another version of the protocol. Only the very file Folio was started from is ever started
//! again ([`Ident`]). While one is busy another is started for a second save; if none can be, the
//! save waits for the first. With no saver at all a render worker is lent for it, as the last
//! resort: the viewer sends it nothing meanwhile, and it's given the save once it has answered
//! everything asked of it.
//!
//! Every save is answered ([`Engine::answer`]): by its worker, by that worker's death, or by a
//! time limit that kills it.

use crate::engine::Engine;
use folio_engine::markup::{PageMarks, SaveError, Saved};
use folio_engine::{Event, Password, Pool, PoolConfig, Sink, ToWorker};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Events about savers carry worker numbers from here on (render workers' are below)
pub const SAVERS: usize = 1 << 16;
/// As many savers as run at once; more saves than that wait
const MOST: usize = 4;
/// How long a saver may take to be ready, and a lent render worker to finish what it has
const START_LIMIT: Duration = Duration::from_secs(20);
const DIED: &str = "Folio's PDF reader stopped while saving";

pub type Answer = Result<Saved, (SaveError, String)>;

/// How long a save of a file of so many bytes may take before its worker is taken to be stuck:
/// far longer than a slow machine and a slow disk need
fn save_limit(bytes: u64) -> Duration {
    match kiln_core::env::parse::<u64>("FOLIO_SAVE_LIMIT_MS") {
        // (Scripts' look at one that hangs)
        Some(ms) => Duration::from_millis(ms),
        None => Duration::from_secs(120 + (bytes >> 20)),
    }
}

/// Which file a program is: an update puts another one at its path, or writes it anew
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Ident {
    dev: u64,
    ino: u64,
    size: u64,
    changed: (i64, i64),
}

impl Ident {
    fn of(p: &Path) -> Option<Ident> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(p).ok()?;
        Some(Ident { dev: m.dev(), ino: m.ino(), size: m.size(), changed: (m.mtime(), m.mtime_nsec()) })
    }
}

struct Job {
    id: u64,
    limit: Duration,
    ask: ToWorker,
}

struct Saver {
    /// Its number in events
    worker: usize,
    pool: Pool,
    born: Instant,
    ready: bool,
    job: Option<u64>,
}

/// A render worker taken for a save
struct Lent {
    worker: usize,
    since: Instant,
    /// None while it still finishes what the viewer had asked of it
    job: Option<u64>,
}

#[derive(Default)]
pub struct Savers {
    /// What starts one, and where what it says goes
    start: Option<(PoolConfig, Sink)>,
    ident: Option<Ident>,
    /// The oldest first
    all: Vec<Saver>,
    started: usize,
    lent: Option<Lent>,
    /// The last one started didn't start, or died before it was ready: the next save tries again
    failed: bool,
    waiting: VecDeque<Job>,
    /// The saves being written, and when each has taken too long
    running: HashMap<u64, Instant>,
    answers: VecDeque<(u64, Answer)>,
    last_id: u64,
}

impl Savers {
    pub fn new(cfg: PoolConfig, sink: Sink) -> Savers {
        Savers { ident: Ident::of(&cfg.exe), start: Some((PoolConfig { workers: 1, ..cfg }, sink)), ..Default::default() }
    }

    /// Whether what's at the app's path is still the program that's running
    pub fn same_app(&self) -> bool {
        self.ident.is_some() && self.start.as_ref().is_some_and(|(cfg, _)| Ident::of(&cfg.exe) == self.ident)
    }

    /// Whether render worker `i` is lent for a save (the viewer leaves it alone)
    pub fn has_lent(&self, i: usize) -> bool {
        self.lent.as_ref().is_some_and(|l| l.worker == i)
    }

    /// Start one (its Ready comes later)
    fn start_one(&mut self) -> bool {
        let Some((cfg, sink)) = self.start.clone() else { return false };
        if !self.same_app() {
            log::warn!("Folio was moved or updated since it started: no new worker to save with");
            self.failed = true;
            return false;
        }
        let worker = SAVERS + self.started;
        self.started += 1;
        let told: Sink = Arc::new(move |e| match e {
            Event::Ready { life, init_ms, .. } => sink(Event::Ready { worker, life, init_ms }),
            Event::Saved { id, result, .. } => sink(Event::Saved { worker, id, result }),
            Event::Died { life, .. } => sink(Event::Died { worker, life }),
            _ => {}
        });
        let born = Instant::now();
        match Pool::spawn(cfg, told) {
            Ok(pool) => {
                log::info!("saver {} started (pid {:?}, {:.1} ms)", worker - SAVERS, pool.pid(0), born.elapsed().as_secs_f32() * 1000.);
                self.all.push(Saver { worker, pool, born, ready: false, job: None });
                true
            }
            Err(e) => {
                log::error!("can't start a worker to save with: {e}");
                self.failed = true;
                false
            }
        }
    }

    /// Let the saver at `i` go (in the background: it may take a moment to give its memory back)
    fn retire(&mut self, i: usize) {
        let s = self.all.remove(i);
        std::thread::spawn(move || drop(s));
    }

    /// One idle saver is kept, the youngest
    fn drop_spares(&mut self) {
        if !self.waiting.is_empty() {
            return;
        }
        while self.all.iter().filter(|s| s.ready && s.job.is_none()).count() > 1 {
            let Some(i) = self.all.iter().position(|s| s.ready && s.job.is_none()) else { return };
            self.retire(i);
        }
    }

    fn answered(&mut self, id: u64, a: Answer) {
        self.running.remove(&id);
        self.answers.push_back((id, a));
    }
}

/// What became of asking a render worker
enum Lend {
    Given,
    /// It's busy: with another save, or still with the viewer's
    Later,
    None,
}

impl Engine {
    /// Have a saver, before there's anything to save (soon after launch)
    pub fn have_saver(&mut self) {
        if self.savers.all.is_empty() && !self.savers.failed {
            self.savers.start_one();
        }
    }

    /// Write `src` with `pages`' edits to `out`: the save's id ([`Engine::answer`] gives its
    /// answer), or None if there's no worker of any kind to do it. Ask [`Engine::save_tick`]
    /// about it now and then.
    pub fn save(&mut self, src: PathBuf, out: PathBuf, password: Option<Password>, pages: Vec<(u32, PageMarks)>) -> Option<u64> {
        let s = &mut self.savers;
        s.last_id += 1;
        let id = s.last_id;
        let limit = save_limit(std::fs::metadata(&src).map_or(0, |m| m.len()));
        s.failed = false;
        s.waiting.push_back(Job { id, limit, ask: ToWorker::Save { id, src, out, password, pages } });
        self.give_saves();
        let s = &mut self.savers;
        if let Some(i) = s.answers.iter().position(|(i, _)| *i == id) {
            s.answers.remove(i);
            return None;
        }
        Some(id)
    }

    /// The next save that's over, and how it went
    pub fn answer(&mut self) -> Option<(u64, Answer)> {
        self.savers.answers.pop_front()
    }

    /// Give the saves that wait to who can write them
    pub fn give_saves(&mut self) {
        while !self.savers.waiting.is_empty() {
            let s = &mut self.savers;
            if let Some(i) = s.all.iter().position(|s| s.ready && s.job.is_none()) {
                let Some(job) = s.waiting.pop_front() else { return };
                let to = &mut s.all[i];
                if to.pool.alive(0) && to.pool.send(0, &job.ask) {
                    log::info!("save {} goes to saver {}", job.id, to.worker - SAVERS);
                    to.job = Some(job.id);
                    s.running.insert(job.id, Instant::now() + job.limit);
                } else {
                    // (Its death is still to be told)
                    s.waiting.push_front(job);
                    s.retire(i);
                }
                continue;
            }
            // One on its way for each save that waits
            let coming = s.all.iter().filter(|s| !s.ready).count();
            if coming < s.waiting.len() && s.all.len() < MOST && !s.failed && s.start_one() {
                continue;
            }
            if !s.all.is_empty() {
                // One gets ready, or is done with its save, or dies: then again
                break;
            }
            match self.lend() {
                Lend::Given => {}
                Lend::Later => break,
                Lend::None => {
                    if let Some(job) = self.savers.waiting.pop_front() {
                        log::error!("save {}: there's no worker to write it", job.id);
                        self.savers.answered(job.id, Err((SaveError::Other, "its PDF reader isn't running".into())));
                    }
                }
            }
        }
        if self.savers.waiting.is_empty() && self.savers.lent.as_ref().is_some_and(|l| l.job.is_none()) {
            self.savers.lent = None;
        }
    }

    /// The last resort: a render worker writes the save that waits first
    fn lend(&mut self) -> Lend {
        if self.savers.lent.is_none() {
            let Some(worker) = self.own_worker() else { return Lend::None };
            self.savers.lent = Some(Lent { worker, since: Instant::now(), job: None });
        }
        let Some(worker) = self.savers.lent.as_ref().filter(|l| l.job.is_none()).map(|l| l.worker) else { return Lend::Later };
        if self.held(worker) > 0 {
            return Lend::Later;
        }
        let Some(job) = self.savers.waiting.pop_front() else { return Lend::Later };
        log::warn!("save {} goes to render worker {worker}: there's no other", job.id);
        // (What every worker is told while it saves must not hold up the app)
        self.set_aside(worker, true);
        self.send(worker, &job.ask);
        // (If it's gone, its death is still to be told, and that answers the save)
        if let Some(l) = self.savers.lent.as_mut() {
            l.job = Some(job.id);
        }
        self.savers.running.insert(job.id, Instant::now() + job.limit);
        Lend::Given
    }

    pub fn saver_ready(&mut self, worker: usize) {
        if let Some(s) = self.savers.all.iter_mut().find(|s| s.worker == worker) {
            s.ready = true;
            log::info!("saver {} is ready", worker - SAVERS);
        }
        self.give_saves();
        self.savers.drop_spares();
    }

    pub fn saver_died(&mut self, worker: usize) {
        // (One let go isn't known any more)
        let Some(i) = self.savers.all.iter().position(|s| s.worker == worker) else { return };
        let (ready, job) = (self.savers.all[i].ready, self.savers.all[i].job);
        log::warn!("saver {} died{}", worker - SAVERS, if ready { "" } else { " before it was ready" });
        self.savers.retire(i);
        self.savers.failed |= !ready;
        if let Some(id) = job {
            self.savers.answered(id, Err((SaveError::Other, DIED.into())));
        }
        self.give_saves();
    }

    pub fn save_done(&mut self, worker: usize, id: u64, answer: Answer) {
        if self.savers.has_lent(worker) {
            self.savers.lent = None;
            self.set_aside(worker, false);
        }
        if let Some(s) = self.savers.all.iter_mut().find(|s| s.worker == worker) {
            s.job = None;
        }
        self.savers.answered(id, answer);
        self.give_saves();
        self.savers.drop_spares();
    }

    /// Render worker `worker` died: so did the save it was lent for
    pub fn lent_died(&mut self, worker: usize) {
        if !self.savers.has_lent(worker) {
            return;
        }
        if let Some(id) = self.savers.lent.take().and_then(|l| l.job) {
            self.savers.answered(id, Err((SaveError::Other, DIED.into())));
        }
        self.give_saves();
    }

    /// Look after save `id`: whatever it waits for or runs in is killed once it has had far too
    /// long (that death then answers it, or sends it elsewhere). False once it's over.
    pub fn save_tick(&mut self, id: u64) -> bool {
        let now = Instant::now();
        if let Some(until) = self.savers.running.get(&id) {
            if now >= *until {
                log::warn!("save {id} is stuck; stopping it");
                if let Some(s) = self.savers.all.iter_mut().find(|s| s.job == Some(id)) {
                    s.pool.kill(0);
                } else if let Some(w) = self.savers.lent.as_ref().filter(|l| l.job == Some(id)).map(|l| l.worker) {
                    self.kill(w);
                }
            }
            return true;
        }
        if !self.savers.waiting.iter().any(|j| j.id == id) {
            return false;
        }
        for s in self.savers.all.iter_mut().filter(|s| !s.ready && now - s.born > START_LIMIT) {
            log::warn!("saver {} doesn't get ready; stopping it", s.worker - SAVERS);
            s.pool.kill(0);
        }
        if let Some(w) = self.savers.lent.as_ref().filter(|l| l.job.is_none() && now - l.since > START_LIMIT).map(|l| l.worker) {
            self.kill(w);
        }
        true
    }

    /// The process ids of what saves: the savers, and a render worker writing a save (for the
    /// dev steps)
    pub fn saver_pids(&self) -> Vec<u32> {
        let lent = self.savers.lent.as_ref().filter(|l| l.job.is_some()).and_then(|l| self.pid(l.worker));
        self.savers.all.iter().filter_map(|s| s.pool.pid(0)).chain(lent).collect()
    }

    pub fn stop_savers(&mut self) {
        self.savers = Savers::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_may_take_longer_the_bigger_the_file() {
        assert_eq!(save_limit(0), Duration::from_secs(120));
        assert_eq!(save_limit(400 << 20), Duration::from_secs(520));
    }

    #[test]
    fn a_program_moved_or_replaced_isnt_the_same() {
        let dir = std::env::temp_dir().join(format!("folio-ident-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (app, other) = (dir.join("folio"), dir.join("elsewhere"));
        std::fs::write(&app, b"one").unwrap();
        let was = Ident::of(&app);
        assert!(was.is_some() && Ident::of(&app) == was);
        std::fs::rename(&app, &other).unwrap();
        assert_eq!(Ident::of(&app), None);
        std::fs::write(&app, b"two").unwrap();
        assert_ne!(Ident::of(&app), was);
        std::fs::rename(&other, &app).unwrap();
        assert_eq!(Ident::of(&app), was, "put back");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
