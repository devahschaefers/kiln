//! The queue end to end with a small executor over an in-memory table:
//! lanes, deferral and parking, retry, unknown scopes, ops queued while
//! draining, and the loop (recovery before the first drain, kicks, polls).

use kiln_outbox::{drain, recover_interrupted, start, Driver, Executor, Lane, Op, State, Table, View};
use kiln_sqlite::rusqlite::Connection;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const OPS: Table = Table { name: "ops", scope: "scope", scope_references: None };

#[derive(Debug)]
struct Err {
    transient: bool,
    text: &'static str,
}

impl fmt::Display for Err {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text)
    }
}

impl From<kiln_sqlite::rusqlite::Error> for Err {
    fn from(_: kiln_sqlite::rusqlite::Error) -> Err {
        Err { transient: false, text: "sql" }
    }
}

struct Ex {
    db: Mutex<Connection>,
    driver: Driver,
    now: AtomicI64,
    /// Results to hand out per payload, in turn (Ok once they run out)
    script: Mutex<HashMap<String, VecDeque<Result<(), Err>>>>,
    /// Payloads in the order they ran
    ran: Mutex<Vec<String>>,
    /// Payloads recovered
    recovered: Mutex<Vec<String>>,
    /// Scopes that are gone
    gone: Mutex<HashSet<String>>,
    /// Payload → op to queue while it runs
    spawns: Mutex<HashMap<String, (String, String)>>,
    /// Payload whose run takes 100 ms
    slow: Mutex<Option<String>>,
    changed: AtomicUsize,
}

impl Ex {
    fn new(handle: Option<tokio::runtime::Handle>) -> Ex {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(&OPS.ddl()).unwrap();
        Ex {
            db: Mutex::new(c),
            driver: Driver::new(handle),
            now: AtomicI64::new(1_000_000),
            script: Default::default(),
            ran: Default::default(),
            recovered: Default::default(),
            gone: Default::default(),
            spawns: Default::default(),
            slow: Default::default(),
            changed: AtomicUsize::new(0),
        }
    }
    fn enqueue(&self, scope: &str, kind: &str, payload: &str) -> i64 {
        self.enqueue_at(scope, kind, payload, self.now())
    }
    fn enqueue_at(&self, scope: &str, kind: &str, payload: &str, at: i64) -> i64 {
        OPS.enqueue(&self.db.lock().unwrap(), &scope, &kind, payload, at, self.now()).unwrap()
    }
    fn script(&self, payload: &str, results: Vec<Result<(), Err>>) {
        self.script.lock().unwrap().insert(payload.into(), results.into());
    }
    fn ops(&self) -> Vec<Op> {
        OPS.list(&self.db.lock().unwrap()).unwrap()
    }
    fn op(&self, payload: &str) -> Op {
        self.ops().into_iter().find(|o| o.payload == payload).expect("op")
    }
    fn ran(&self) -> Vec<String> {
        std::mem::take(&mut self.ran.lock().unwrap())
    }
    fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}

fn transient(text: &'static str) -> Result<(), Err> {
    Err(Err { transient: true, text })
}

fn permanent(text: &'static str) -> Result<(), Err> {
    Err(Err { transient: false, text })
}

impl Executor for Ex {
    type Op = Op;
    type Scope = String;
    type Error = Err;

    fn driver(&self) -> &Driver {
        &self.driver
    }
    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
    fn view<'a>(&self, op: &'a Op) -> View<'a, String> {
        View {
            scope: &op.scope,
            lane: if op.kind == "fifo" { Lane::Fifo } else { Lane::Independent },
            pending: op.state == State::Pending,
            next_attempt_at: op.next_attempt_at,
            attempts: op.attempts,
        }
    }
    fn list(&self) -> Result<Vec<Op>, Err> {
        Ok(OPS.list(&self.db.lock().unwrap())?)
    }
    fn scope_exists(&self, scope: &String) -> Result<bool, Err> {
        Ok(!self.gone.lock().unwrap().contains(scope))
    }
    fn mark_running(&self, op: &Op) -> Result<(), Err> {
        Ok(OPS.mark_running(&self.db.lock().unwrap(), op.id)?)
    }
    fn done(&self, op: &Op) -> Result<(), Err> {
        Ok(OPS.delete(&self.db.lock().unwrap(), op.id)?)
    }
    fn defer(&self, op: &Op, error: &str, at: i64) -> Result<(), Err> {
        Ok(OPS.defer(&self.db.lock().unwrap(), op.id, error, at)?)
    }
    fn fail(&self, op: &Op, error: &str) -> Result<(), Err> {
        Ok(OPS.fail(&self.db.lock().unwrap(), op.id, error)?)
    }
    fn reset_running(&self) -> Result<Vec<Op>, Err> {
        let mut c = self.db.lock().unwrap();
        let tx = c.transaction()?;
        let ops = OPS.reset_running(&tx, Op::from_row)?;
        tx.commit()?;
        Ok(ops)
    }
    async fn execute(&self, op: &Op) -> Result<(), Err> {
        self.ran.lock().unwrap().push(op.payload.clone());
        assert_eq!(OPS.list(&self.db.lock().unwrap())?.iter().find(|o| o.id == op.id).unwrap().state, State::Running);
        let spawn = self.spawns.lock().unwrap().remove(&op.payload);
        if let Some((kind, payload)) = spawn {
            self.enqueue(&op.scope, &kind, &payload);
        }
        let slow = self.slow.lock().unwrap().take_if(|p| *p == op.payload);
        if slow.is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::task::yield_now().await;
        self.script.lock().unwrap().get_mut(&op.payload).and_then(VecDeque::pop_front).unwrap_or(Ok(()))
    }
    fn is_transient(&self, e: &Err) -> bool {
        e.transient
    }
    async fn recover(&self, op: Op) -> Result<(), Err> {
        self.recovered.lock().unwrap().push(op.payload.clone());
        // Like a send that turns out to have gone: settle it
        if op.kind == "settle" {
            OPS.delete(&self.db.lock().unwrap(), op.id)?;
        }
        Ok(())
    }
    fn changed(&self) {
        self.changed.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn a_deferred_fifo_head_blocks_its_lane_but_not_independent_ops() {
    let ex = Ex::new(None);
    ex.enqueue("a", "fifo", "archive");
    ex.enqueue("a", "fifo", "unarchive");
    ex.enqueue("a", "send", "send-1");
    ex.enqueue("a", "send", "send-2");
    ex.script("archive", vec![transient("503")]);
    ex.script("send-1", vec![transient("503")]);
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["archive", "send-1", "send-2"], "unarchive waits behind its head");
    let head = ex.op("archive");
    assert_eq!((head.state, head.attempts, head.last_error.as_deref()), (State::Pending, 1, Some("503")));
    assert_eq!(head.next_attempt_at, ex.now() + 5_000, "first deferral: 5 s");

    // Not due yet: nothing runs
    drain(&ex).await.unwrap();
    assert!(ex.ran().is_empty());

    ex.advance(5_000);
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["archive", "unarchive", "send-1"], "the lane runs in order once its head goes");
    assert!(ex.ops().is_empty());
}

#[tokio::test]
async fn backoff_doubles_per_attempt_and_caps_at_five_minutes() {
    let ex = Ex::new(None);
    ex.enqueue("a", "send", "s");
    ex.script("s", (0..8).map(|_| transient("429")).collect());
    let mut waits = Vec::new();
    for _ in 0..8 {
        drain(&ex).await.unwrap();
        let op = ex.op("s");
        waits.push(op.next_attempt_at - ex.now());
        ex.advance(op.next_attempt_at - ex.now());
    }
    assert_eq!(waits, [5_000, 10_000, 20_000, 40_000, 80_000, 160_000, 300_000, 300_000]);
    assert_eq!(ex.op("s").attempts, 8);
}

#[tokio::test]
async fn a_permanent_failure_parks_the_op_and_blocks_its_fifo_lane_until_retried() {
    let ex = Ex::new(None);
    ex.enqueue("a", "fifo", "first");
    ex.enqueue("a", "fifo", "second");
    ex.script("first", vec![permanent("400 bad request")]);
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["first"]);
    let parked = ex.op("first");
    assert_eq!((parked.state, parked.attempts, parked.last_error.as_deref()), (State::Failed, 1, Some("400 bad request")));

    ex.advance(3_600_000);
    drain(&ex).await.unwrap();
    assert!(ex.ran().is_empty(), "a parked head never runs by itself, and blocks the lane");

    {
        let mut c = ex.db.lock().unwrap();
        let tx = c.transaction().unwrap();
        OPS.retry(&tx, [parked.id], ex.now()).unwrap();
        tx.commit().unwrap();
    }
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["first", "second"]);
    assert!(ex.ops().is_empty());
}

#[tokio::test]
async fn lanes_are_per_scope_and_gone_scopes_are_skipped() {
    let ex = Ex::new(None);
    ex.enqueue("a", "fifo", "a1");
    ex.enqueue("b", "fifo", "b1");
    ex.enqueue("a", "fifo", "a2");
    ex.enqueue("c", "fifo", "c1");
    ex.gone.lock().unwrap().insert("c".into());
    ex.script("a1", vec![transient("503")]);
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["a1", "b1"], "a's block doesn't hold b; c is skipped");
    assert_eq!(ex.op("c1").state, State::Pending);
}

#[tokio::test]
async fn ops_queued_while_draining_run_in_the_same_drain() {
    let ex = Ex::new(None);
    ex.enqueue("a", "send", "send");
    ex.spawns.lock().unwrap().insert("send".into(), ("cleanup".into(), "delete-draft".into()));
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["send", "delete-draft"]);
    assert!(ex.ops().is_empty());
    assert_eq!(ex.changed.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn ops_due_later_wait() {
    let ex = Ex::new(None);
    ex.enqueue_at("a", "send", "later", ex.now() + 10_000);
    ex.enqueue("a", "send", "now");
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["now"]);
    ex.advance(10_000);
    drain(&ex).await.unwrap();
    assert_eq!(ex.ran(), ["later"]);
}

#[tokio::test]
async fn recovery_resets_running_ops_and_hands_each_to_the_executor() {
    let ex = Ex::new(None);
    let a = ex.enqueue("a", "send", "plain");
    let b = ex.enqueue("a", "settle", "sent-already");
    ex.enqueue("a", "send", "idle");
    {
        let c = ex.db.lock().unwrap();
        OPS.mark_running(&c, a).unwrap();
        OPS.mark_running(&c, b).unwrap();
    }
    recover_interrupted(&ex).await.unwrap();
    assert_eq!(*ex.recovered.lock().unwrap(), ["plain", "sent-already"]);
    assert_eq!(ex.ops().iter().map(|o| (o.payload.as_str(), o.state)).collect::<Vec<_>>(), [("plain", State::Pending), ("idle", State::Pending)]);
}

#[tokio::test(start_paused = true)]
async fn a_drain_asked_for_during_a_drain_becomes_a_kick() {
    let ex = Arc::new(Ex::new(Some(tokio::runtime::Handle::current())));
    start(&ex);
    tokio::time::sleep(Duration::from_millis(60)).await; // the loop's first drain: nothing; now idle
    ex.enqueue("a", "send", "outer");
    *ex.slow.lock().unwrap() = Some("outer".into());
    let (a, b) = tokio::join!(drain(&*ex), async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        // Folded into a kick: returns at once, runs nothing
        let res = drain(&*ex).await;
        assert_eq!(ex.ran.lock().unwrap().len(), 1, "returned while the first still runs");
        res
    });
    a.unwrap();
    b.unwrap();
    assert_eq!(ex.ran(), ["outer"], "the second drain ran nothing");
    // ...but left a kick: the idle loop drains again within its debounce,
    // long before the next poll
    ex.enqueue("a", "send", "next");
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(ex.ran(), ["next"]);
}

#[tokio::test(start_paused = true)]
async fn the_loop_recovers_first_then_drains_on_kicks_and_polls() {
    let ex = Arc::new(Ex::new(Some(tokio::runtime::Handle::current())));
    let id = ex.enqueue("a", "send", "interrupted");
    OPS.mark_running(&ex.db.lock().unwrap(), id).unwrap();
    start(&ex);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(*ex.recovered.lock().unwrap(), ["interrupted"]);
    assert_eq!(ex.ran(), ["interrupted"], "recovered before the first drain, which runs it");

    // A kick with a delay (an undo window) wakes the loop then, not before
    ex.enqueue_at("a", "send", "undo-window", ex.now() + 3_000);
    ex.driver.kick(3_000);
    tokio::time::sleep(Duration::from_millis(2_900)).await;
    assert!(ex.ran().is_empty());
    ex.advance(3_000);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(ex.ran(), ["undo-window"]);

    // A deferred op comes due by polling (every 10 s)
    ex.enqueue("a", "send", "flaky");
    ex.script("flaky", vec![transient("503")]);
    ex.driver.kick(0);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(ex.ran(), ["flaky"]);
    ex.advance(5_000);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(ex.ran(), ["flaky"]);
    assert!(ex.ops().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_kick_longer_than_six_polls_is_left_to_polling() {
    let ex = Arc::new(Ex::new(Some(tokio::runtime::Handle::current())));
    start(&ex);
    tokio::time::sleep(Duration::from_millis(60)).await;
    ex.enqueue_at("a", "send", "far", ex.now() + 61_000);
    ex.driver.kick(61_000);
    ex.advance(61_000);
    // No precise wake: the next poll (10 s after start) picks it up
    tokio::time::sleep(Duration::from_millis(9_000)).await;
    assert!(ex.ran().is_empty());
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(ex.ran(), ["far"]);
}
