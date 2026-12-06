//! Draining the queue: the app's [`Executor`], lanes, backoff, and the loop
//! that runs due ops on every kick and every poll.

use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::future::Future;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Notify;

/// How an op waits for the ops before it in its scope
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// One strict FIFO lane per scope: an op runs only after every earlier
    /// op of this lane is done. A deferred or parked head blocks the lane
    /// (archive then unarchive must land in that order).
    Fifo,
    /// Runs whenever due, whatever else is waiting (after the scope's FIFO
    /// lane in each pass)
    Independent,
}

/// What the drain loop needs to know about an op
#[derive(Clone, Copy, Debug)]
pub struct View<'a, S> {
    pub scope: &'a S,
    pub lane: Lane,
    /// Pending (not running, not parked)
    pub pending: bool,
    pub next_attempt_at: i64,
    /// Failed attempts so far
    pub attempts: u32,
}

/// Exponential backoff between attempts: `base·2^attempts`, at most `cap`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    pub base: Duration,
    pub cap: Duration,
}

impl Default for Backoff {
    /// 5 s, 10 s, 20 s ... capped at 5 min
    fn default() -> Backoff {
        Backoff { base: Duration::from_secs(5), cap: Duration::from_secs(5 * 60) }
    }
}

impl Backoff {
    /// The wait in ms after `attempts` failed attempts
    pub fn delay_ms(&self, attempts: u32) -> i64 {
        let cap = self.cap.as_millis() as i64;
        if attempts >= 16 {
            return cap;
        }
        (self.base.as_millis() as i64).saturating_mul(2i64.pow(attempts)).min(cap)
    }
}

/// The app's side of the queue: its op type, where its ops are stored, and
/// how one is run. The store methods are the app's (its own connection and
/// locking), normally one line over [`crate::Table`]'s statements.
pub trait Executor: Send + Sync + 'static {
    /// One stored op, as the app reads it
    type Op: Send + Sync;
    /// What lanes are per (an account, say)
    type Scope: Clone + Eq + Hash + Send + Sync;
    /// Shown with `{:#}` in the loop's log lines
    type Error: Display + Send + Sync;

    /// The loop's own state (wake, flags, timings)
    fn driver(&self) -> &Driver;
    /// Now, in Unix ms (the app's clock, so tests can move it)
    fn now(&self) -> i64;
    fn view<'a>(&self, op: &'a Self::Op) -> View<'a, Self::Scope>;

    /// Every op, oldest first
    fn list(&self) -> Result<Vec<Self::Op>, Self::Error>;
    /// Whether ops of this scope should run (an account that is gone: no)
    fn scope_exists(&self, scope: &Self::Scope) -> Result<bool, Self::Error>;
    fn mark_running(&self, op: &Self::Op) -> Result<(), Self::Error>;
    /// It ran: remove it
    fn done(&self, op: &Self::Op) -> Result<(), Self::Error>;
    /// A transient failure: back to pending, due at `next_attempt_at`, with
    /// whatever the app shows for it (`error` is the error's text)
    fn defer(&self, op: &Self::Op, error: &str, next_attempt_at: i64) -> Result<(), Self::Error>;
    /// A permanent failure: park it, with whatever the app shows for it
    fn fail(&self, op: &Self::Op, error: &str) -> Result<(), Self::Error>;
    /// Ops left running by a process that died, now pending again
    fn reset_running(&self) -> Result<Vec<Self::Op>, Self::Error>;

    /// Do the op's work
    fn execute(&self, op: &Self::Op) -> impl Future<Output = Result<(), Self::Error>> + Send;
    /// Worth retrying later? Everything else parks the op.
    fn is_transient(&self, error: &Self::Error) -> bool;
    /// An op that was running when the process died, before the first
    /// drain. Idempotent ops need nothing (they rerun); a non-idempotent one
    /// finds out whether it already happened (a send asks the server for
    /// its Message-ID) and settles itself.
    fn recover(&self, op: Self::Op) -> impl Future<Output = Result<(), Self::Error>> + Send {
        let _ = op;
        async { Ok(()) }
    }
    /// Something in the queue changed (the app refreshes what it shows)
    fn changed(&self) {}
}

/// The drain loop's state, held by the app's executor
pub struct Driver {
    /// Where wake timers and the loop run; None when the app drains by hand (tests)
    handle: Option<Handle>,
    wake: Arc<Notify>,
    draining: AtomicBool,
    queued: AtomicBool,
    /// Every this often the loop drains anyway (retries come due this way)
    pub poll: Duration,
    /// Pause after a kick, so a burst of intents drains once
    pub debounce: Duration,
    pub backoff: Backoff,
    /// The `log` target of the loop's own lines (the app's module, so its
    /// log reads as before)
    pub log_target: &'static str,
}

/// Slack after a delayed kick's due time
const KICK_SLACK_MS: u64 = 50;

impl Driver {
    /// Poll every 10 s, 50 ms debounce, [`Backoff::default`]
    pub fn new(handle: Option<Handle>) -> Driver {
        Driver {
            handle,
            wake: Arc::new(Notify::new()),
            draining: AtomicBool::new(false),
            queued: AtomicBool::new(false),
            poll: Duration::from_secs(10),
            debounce: Duration::from_millis(50),
            backoff: Backoff::default(),
            log_target: module_path!(),
        }
    }

    pub fn log_target(mut self, target: &'static str) -> Driver {
        self.log_target = target;
        self
    }

    pub fn handle(&self) -> Option<&Handle> {
        self.handle.as_ref()
    }

    /// Ask the loop to drain now, or `delay_ms` from now (an undo window).
    /// A delay longer than six polls is left to polling.
    pub fn kick(&self, delay_ms: i64) {
        if delay_ms > 0 {
            // Precise wake for undo windows; polling covers retries
            if delay_ms <= self.poll.as_millis() as i64 * 6 {
                if let Some(h) = &self.handle {
                    let wake = self.wake.clone();
                    h.spawn(async move {
                        tokio::time::sleep(Duration::from_millis(delay_ms as u64 + KICK_SLACK_MS)).await;
                        wake.notify_one();
                    });
                }
            }
            return;
        }
        self.wake.notify_one();
    }
}

/// Start the loop on the driver's runtime (nothing without one): recover
/// interrupted ops, then drain on every kick and every poll
pub fn start<E: Executor>(ex: &Arc<E>) {
    let Some(handle) = ex.driver().handle.clone() else { return };
    let me = ex.clone();
    handle.spawn(async move {
        let d = me.driver();
        if let Err(e) = recover_interrupted(&*me).await {
            log::error!(target: d.log_target, "[outbox] recovery failed: {e:#}");
        }
        let mut poll = tokio::time::interval_at(tokio::time::Instant::now() + d.poll, d.poll);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        d.kick(0);
        loop {
            tokio::select! {
                _ = poll.tick() => {}
                _ = d.wake.notified() => tokio::time::sleep(d.debounce).await,
            }
            if let Err(e) = drain(&*me).await {
                log::error!(target: d.log_target, "[outbox] drain failed: {e:#}");
            }
        }
    });
}

/// Reset ops left running, and let the executor recover each
pub async fn recover_interrupted<E: Executor>(ex: &E) -> Result<(), E::Error> {
    for op in ex.reset_running()? {
        ex.recover(op).await?;
    }
    Ok(())
}

/// Run every due op; keeps passing until a pass completes nothing. A drain
/// asked for while one runs is folded into a kick when it ends.
pub async fn drain<E: Executor>(ex: &E) -> Result<(), E::Error> {
    let d = ex.driver();
    if d.draining.swap(true, Ordering::SeqCst) {
        d.queued.store(true, Ordering::SeqCst);
        return Ok(());
    }
    let res = drain_passes(ex).await;
    d.draining.store(false, Ordering::SeqCst);
    if d.queued.swap(false, Ordering::SeqCst) {
        d.kick(0);
    }
    res
}

async fn drain_passes<E: Executor>(ex: &E) -> Result<(), E::Error> {
    // Ops enqueue other ops (a send queues the delete of the draft it grew
    // out of). A failed or deferred op is no longer due, so it cannot spin.
    let mut ran_any = true;
    while ran_any {
        ran_any = false;
        let now = ex.now();
        let mut order: Vec<E::Scope> = Vec::new();
        let mut by_scope: HashMap<E::Scope, Vec<E::Op>> = HashMap::new();
        for op in ex.list()? {
            let scope = ex.view(&op).scope.clone();
            if !by_scope.contains_key(&scope) {
                order.push(scope.clone());
            }
            by_scope.entry(scope).or_default().push(op);
        }
        let mut known: HashSet<E::Scope> = HashSet::new();
        for scope in order {
            let ops = by_scope.remove(&scope).unwrap_or_default();
            if !known.contains(&scope) {
                if !ex.scope_exists(&scope)? {
                    continue;
                }
                known.insert(scope.clone());
            }
            // FIFO lane: strict order; a deferred/failed head blocks the lane
            for op in ops.iter().filter(|o| ex.view(o).lane == Lane::Fifo) {
                let v = ex.view(op);
                if !v.pending || v.next_attempt_at > now {
                    break;
                }
                if !run(ex, op).await? {
                    break;
                }
                ran_any = true;
            }
            // Independent lanes
            for op in ops.iter().filter(|o| ex.view(o).lane != Lane::Fifo) {
                let v = ex.view(op);
                if !v.pending || v.next_attempt_at > now {
                    continue;
                }
                if run(ex, op).await? {
                    ran_any = true;
                }
            }
        }
    }
    Ok(())
}

/// Execute one op; Ok(true) on success. Err only for store failures while
/// recording the outcome.
async fn run<E: Executor>(ex: &E, op: &E::Op) -> Result<bool, E::Error> {
    ex.mark_running(op)?;
    match ex.execute(op).await {
        Ok(()) => {
            ex.done(op)?;
            ex.changed();
            Ok(true)
        }
        Err(e) => {
            let text = e.to_string();
            if ex.is_transient(&e) {
                let at = ex.now() + ex.driver().backoff.delay_ms(ex.view(op).attempts);
                ex.defer(op, &text, at)?;
            } else {
                ex.fail(op, &text)?;
            }
            ex.changed();
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flint's backoff before the move, verbatim
    fn flint_backoff(attempts: u32) -> i64 {
        const MAX_BACKOFF_MS: i64 = 5 * 60_000;
        const BASE_BACKOFF_MS: i64 = 5_000;
        if attempts >= 16 {
            return MAX_BACKOFF_MS;
        }
        (BASE_BACKOFF_MS * 2i64.pow(attempts)).min(MAX_BACKOFF_MS)
    }

    #[test]
    fn the_default_backoff_is_flints() {
        let b = Backoff::default();
        for n in (0..=1000).chain([u32::MAX - 1, u32::MAX]) {
            assert_eq!(b.delay_ms(n), flint_backoff(n), "attempts {n}");
        }
        assert_eq!([0, 1, 2, 5, 6].map(|n| b.delay_ms(n)), [5_000, 10_000, 20_000, 160_000, 300_000]);
    }

    #[test]
    fn a_large_base_saturates_at_the_cap() {
        let b = Backoff { base: Duration::from_secs(u32::MAX as u64 * 1000), cap: Duration::from_secs(60) };
        assert_eq!(b.delay_ms(15), 60_000);
    }
}
