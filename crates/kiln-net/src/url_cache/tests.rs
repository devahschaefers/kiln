use super::*;
use std::sync::mpsc;

/// A network that answers from the URL and can be held mid-fetch.
/// `.../missing` fails, `.../html` is a web page, `.../s<n>` is n bytes,
/// anything else 100 bytes.
struct Fake {
    counts: Mutex<HashMap<String, usize>>,
    held: Mutex<bool>,
    cv: Condvar,
}

impl Fake {
    fn new() -> Arc<Fake> {
        Arc::new(Fake { counts: Mutex::default(), held: Mutex::new(false), cv: Condvar::new() })
    }

    fn fetch(self: &Arc<Self>) -> Fetch {
        let fake = self.clone();
        Arc::new(move |url: &str| fake.get(url))
    }

    fn get(&self, url: &str) -> Option<Fetched> {
        *self.counts.lock().unwrap().entry(url.to_string()).or_default() += 1;
        let mut held = self.held.lock().unwrap();
        while *held {
            held = self.cv.wait(held).unwrap();
        }
        drop(held);
        std::thread::sleep(Duration::from_millis(10));
        body(url).map(|bytes| Fetched { bytes, truncated: false })
    }

    fn hold(&self) {
        *self.held.lock().unwrap() = true;
    }

    fn release(&self) {
        *self.held.lock().unwrap() = false;
        self.cv.notify_all();
    }

    fn count(&self, url: &str) -> usize {
        self.counts.lock().unwrap().get(url).copied().unwrap_or(0)
    }

    fn total(&self) -> usize {
        self.counts.lock().unwrap().values().sum()
    }
}

fn body(url: &str) -> Option<Vec<u8>> {
    let last = url.rsplit('/').next().unwrap_or("");
    match last {
        "missing" => None,
        "html" => Some(b"\n<!DOCTYPE html><html><body>Sign in to the Wi-Fi</body></html>".to_vec()),
        _ => {
            let n = last.strip_prefix('s').and_then(|n| n.parse().ok()).unwrap_or(100);
            Some(vec![hash(url).as_bytes()[0]; n])
        }
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiln-url-cache-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn flat(cap: u64) -> Config {
    Config { layout: Layout::Flat, disk_cap: cap, thread_name: "test-cache", ..Config::default() }
}

fn tiered(cap: u64) -> Config {
    Config { layout: Layout::Tiered, disk_cap: cap, thread_name: "test-cache", ..Config::default() }
}

/// A `Done` that sends what it got
fn sender(tx: &mpsc::Sender<Option<Vec<u8>>>) -> Done {
    let tx = tx.clone();
    Box::new(move |b| tx.send(b.map(<[u8]>::to_vec)).unwrap())
}

/// Request and wait for the answer
fn get(cache: &UrlCache, url: &str, priority: Priority) -> Option<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    cache.request(url, priority, sender(&tx));
    rx.recv_timeout(Duration::from_secs(5)).expect("an answer")
}

/// Wait until `cond` holds (or fail after 5 s)
fn until(what: &str, cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn set_mtime(path: &Path, t: SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
}

#[test]
fn shares_downloads_and_caches_on_disk() {
    let dir = temp_dir("dedupe");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), flat(1 << 20), fake.fetch());
    fake.hold();
    let (tx, rx) = mpsc::channel();
    for _ in 0..3 {
        cache.request("https://x.test/one", Priority::Now, sender(&tx));
    }
    assert_eq!(cache.status("https://x.test/one"), Status::Pending);
    fake.release();
    for _ in 0..3 {
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), body("https://x.test/one"));
    }
    assert_eq!(fake.count("https://x.test/one"), 1, "one download for three asks");
    assert_eq!(cache.status("https://x.test/one"), Status::Cached);
    assert!(dir.join(hash("https://x.test/one")).is_file(), "flat: <dir>/<hash>");
    // A fresh cache over the same folder reads it from disk, no download
    let again = UrlCache::open(dir.clone(), flat(1 << 20), fake.fetch());
    assert_eq!(again.disk_usage(), (100, 1));
    assert_eq!(get(&again, "https://x.test/one", Priority::Now), body("https://x.test/one"));
    assert_eq!(fake.count("https://x.test/one"), 1, "read from disk");
    // Failures answer None and aren't retried at once
    assert_eq!(get(&again, "https://x.test/missing", Priority::Now), None);
    assert_eq!(get(&again, "https://x.test/missing", Priority::Now), None);
    assert_eq!(fake.count("https://x.test/missing"), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn evicts_least_recently_used() {
    let dir = temp_dir("evict");
    let fake = Fake::new();
    // Room for about two
    let cache = UrlCache::open(dir.clone(), flat(250), fake.fetch());
    for n in 0..5 {
        assert!(get(&cache, &format!("https://x.test/e{n}"), Priority::Now).is_some());
        std::thread::sleep(Duration::from_millis(20));
    }
    let (bytes, files) = cache.disk_usage();
    assert!(bytes <= 250, "{bytes} over the cap");
    assert!(files <= 2);
    assert!(dir.join(hash("https://x.test/e4")).exists(), "the newest stays");
    assert!(!dir.join(hash("https://x.test/e0")).exists(), "the oldest goes");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn eviction_stops_at_the_low_water_mark() {
    let dir = temp_dir("low-water");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), flat(1000), fake.fetch());
    for n in 0..10 {
        get(&cache, &format!("https://x.test/w{n}"), Priority::Now).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(cache.disk_usage(), (1000, 10), "at the cap: nothing goes");
    get(&cache, "https://x.test/w10", Priority::Now).unwrap();
    // 1100 > 1000: down to 900, the two least recently used first
    assert_eq!(cache.disk_usage(), (900, 9));
    assert!(!dir.join(hash("https://x.test/w0")).exists());
    assert!(!dir.join(hash("https://x.test/w1")).exists());
    assert!(dir.join(hash("https://x.test/w2")).exists());
    assert_eq!(files_in(&dir).len(), 9);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn joins_in_flight_and_raises_background_to_now() {
    let dir = temp_dir("upgrade");
    let fake = Fake::new();
    let config = Config { threads: 2, background_threads: 1, ..tiered(1 << 20) };
    let cache = UrlCache::open(dir.clone(), config, fake.fetch());
    fake.hold();
    cache.prefetch(["https://x.test/a", "https://x.test/b"]);
    // One background slot: a is in flight, b waits in the background queue
    until("a in flight", || fake.count("https://x.test/a") == 1);
    assert_eq!(cache.background_queued(), 1);
    // Someone waits on b: it moves to the Now queue and the free worker takes it
    let (tx, rx) = mpsc::channel();
    cache.request("https://x.test/b", Priority::Now, sender(&tx));
    assert_eq!(cache.background_queued(), 0);
    until("b in flight", || fake.count("https://x.test/b") == 1);
    // Joining a (in flight) doesn't fetch it again
    cache.request("https://x.test/a", Priority::Now, sender(&tx));
    fake.release();
    let mut got: Vec<_> = (0..2).map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap()).collect();
    got.sort();
    let mut want = vec![body("https://x.test/a").unwrap(), body("https://x.test/b").unwrap()];
    want.sort();
    assert_eq!(got, want);
    assert_eq!((fake.count("https://x.test/a"), fake.count("https://x.test/b")), (1, 1));
    // b ran at Now: kept. a was popped as Background: it lands in new/ (the
    // worker's own priority, as Flint does today)
    assert!(dir.join("kept").join(hash("https://x.test/b")).is_file());
    assert!(dir.join("new").join(hash("https://x.test/a")).is_file());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn background_work_takes_only_its_slots() {
    let dir = temp_dir("slots");
    let fake = Fake::new();
    let config = Config { threads: 4, background_threads: 2, ..tiered(1 << 20) };
    let cache = UrlCache::open(dir.clone(), config, fake.fetch());
    fake.hold();
    cache.prefetch((0..5).map(|n| format!("https://x.test/p{n}")));
    until("two in flight", || fake.total() == 2);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fake.total(), 2, "no more than two background fetches at once");
    assert_eq!(cache.background_queued(), 3);
    // Now work still gets a worker
    let (tx, rx) = mpsc::channel();
    cache.request("https://x.test/now", Priority::Now, sender(&tx));
    until("now in flight", || fake.count("https://x.test/now") == 1);
    fake.release();
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_some());
    until("all prefetched", || cache.disk_usage().1 == 6);
    assert_eq!(files_in(&dir.join("new")).len(), 5);
    assert_eq!(files_in(&dir.join("kept")).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn background_stops_at_the_daily_budget_and_resumes_the_next_day() {
    let dir = temp_dir("budget");
    let fake = Fake::new();
    let config = Config { background_threads: 1, background_daily_bytes: Some(250), ..tiered(1 << 20) };
    let day = Duration::from_millis(600);
    let cache = UrlCache::open_with_day(dir.clone(), config, fake.fetch(), day);
    let start = Instant::now();
    cache.prefetch((0..5).map(|n| format!("https://x.test/d{n}")));
    // 0, 100, 200 are under 250: three go, then the budget is spent
    until("three fetched", || fake.total() == 3);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(fake.total(), 3);
    assert_eq!(cache.background_queued(), 2);
    // Now work isn't budgeted
    assert!(get(&cache, "https://x.test/urgent", Priority::Now).is_some());
    assert_eq!(cache.background_queued(), 2);
    assert!(start.elapsed() < day, "the test machine is too slow for this day length");
    // A new day: the rest go (a request wakes the workers)
    std::thread::sleep(day);
    assert!(get(&cache, "https://x.test/wake", Priority::Now).is_some());
    until("the rest fetched", || cache.background_queued() == 0 && cache.disk_usage().1 == 7);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unused_prefetches_past_their_grace_go_first() {
    let dir = temp_dir("grace");
    std::fs::create_dir_all(dir.join("new")).unwrap();
    std::fs::create_dir_all(dir.join("kept")).unwrap();
    let now = SystemTime::now();
    let day = Duration::from_secs(24 * 3600);
    // (url, folder, age)
    let files = [
        ("https://x.test/kept-old", "kept", day * 30),
        ("https://x.test/new-stale", "new", day * 8),
        ("https://x.test/kept-mid", "kept", day * 3),
        ("https://x.test/new-fresh", "new", day * 2),
        ("https://x.test/new-stale2", "new", day * 9),
    ];
    for (url, sub, age) in files {
        let path = dir.join(sub).join(hash(url));
        std::fs::write(&path, [0u8; 100]).unwrap();
        set_mtime(&path, now - age);
    }
    let fake = Fake::new();
    // 5 files fill it; one more evicts down to 450: two go
    let cache = UrlCache::open(dir.clone(), tiered(500), fake.fetch());
    assert_eq!(cache.disk_usage(), (500, 5));
    get(&cache, "https://x.test/new-one", Priority::Now).unwrap();
    assert_eq!(cache.disk_usage(), (400, 4));
    // The two stale prefetches, although kept-old was used longer ago
    for gone in ["new/new-stale", "new/new-stale2"] {
        let (sub, name) = gone.split_once('/').unwrap();
        assert!(!dir.join(sub).join(hash(&format!("https://x.test/{name}"))).exists(), "{gone} stays");
    }
    for kept in ["kept/kept-old", "kept/kept-mid", "new/new-fresh", "kept/new-one"] {
        let (sub, name) = kept.split_once('/').unwrap();
        assert!(dir.join(sub).join(hash(&format!("https://x.test/{name}"))).exists(), "{kept} went");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Flint's `evict` and Markify's `evict_disk` before the move (Flint
/// images.rs and Markify artwork.rs at Kiln 8aeebdf), copied as they were
/// but for the State fields they don't read and the cap as a parameter
mod old {
    use std::collections::HashMap;
    use std::time::{Duration, SystemTime};

    pub struct FlintMeta {
        pub size: u64,
        pub kept: bool,
        pub used: SystemTime,
    }
    pub struct FlintState {
        pub index: HashMap<String, FlintMeta>,
        pub bytes: u64,
    }
    const UNUSED_GRACE: Duration = Duration::from_secs(7 * 24 * 3600);

    /// Returns the hashes it removed, in order
    pub fn flint_evict(state: &mut FlintState, cap: u64) -> Vec<String> {
        let low_water = cap / 10 * 9;
        let mut removed = Vec::new();
        let now = SystemTime::now();
        let stale = |m: &FlintMeta| !m.kept && now.duration_since(m.used).unwrap_or_default() > UNUSED_GRACE;
        let mut order: Vec<(bool, SystemTime, String)> =
            state.index.iter().map(|(h, m)| (!stale(m), m.used, h.clone())).collect();
        order.sort();
        for (_, _, h) in order {
            if state.bytes <= low_water {
                break;
            }
            if let Some(meta) = state.index.remove(&h) {
                removed.push(h);
                state.bytes -= meta.size;
            }
        }
        removed
    }

    pub struct MarkifyMeta {
        pub size: u64,
        pub used: SystemTime,
    }
    pub struct MarkifyState {
        pub index: HashMap<String, MarkifyMeta>,
        pub bytes: u64,
    }

    pub fn markify_evict_disk(state: &mut MarkifyState, low: u64) -> Vec<String> {
        let mut removed = Vec::new();
        let mut order: Vec<(SystemTime, String)> = state.index.iter().map(|(h, m)| (m.used, h.clone())).collect();
        order.sort();
        for (_, h) in order {
            if state.bytes <= low {
                break;
            }
            if let Some(meta) = state.index.remove(&h) {
                removed.push(h);
                state.bytes -= meta.size;
            }
        }
        removed
    }
}

/// A small deterministic generator
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Evict a random index with the new code; the hashes removed, in order
fn new_evict(layout: Layout, entries: &[(String, u64, bool, SystemTime)], cap: u64) -> Vec<String> {
    let dir = temp_dir(&format!("oracle-{layout:?}"));
    let config = Config { layout, disk_cap: cap, threads: 0, ..Config::default() };
    let cache = UrlCache::open(dir.clone(), config, Arc::new(|_: &str| None));
    let mut state = cache.inner().lock();
    for (h, size, kept, used) in entries {
        state.index.insert(h.clone(), Meta { size: *size, kept: *kept, used: *used });
        state.bytes += size;
    }
    let before: Vec<String> = state.index.keys().cloned().collect();
    let order = eviction_order(&state.index, SystemTime::now(), cache.inner().config.unused_grace);
    // As `run` does: only over the cap
    if state.bytes > cap {
        cache.inner().evict(&mut state);
    }
    let removed: Vec<String> = order.into_iter().filter(|h| !state.index.contains_key(h)).collect();
    assert_eq!(removed.len() + state.index.len(), before.len());
    drop(state);
    let _ = std::fs::remove_dir_all(dir);
    removed
}

fn random_entries(rng: &mut Rng, all_kept: bool) -> Vec<(String, u64, bool, SystemTime)> {
    let now = SystemTime::now();
    let n = 1 + rng.below(60) as usize;
    (0..n)
        .map(|i| {
            // Few distinct times, so ties (broken by hash) happen
            let age = Duration::from_secs(rng.below(14) * 24 * 3600 + rng.below(3) * 3600);
            let kept = all_kept || rng.below(2) == 0;
            (hash(&format!("https://x.test/{}/{i}", rng.next())), 1 + rng.below(500), kept, now - age)
        })
        .collect()
}

#[test]
fn eviction_matches_flints_old_code() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..300 {
        let entries = random_entries(&mut rng, false);
        let total: u64 = entries.iter().map(|e| e.1).sum();
        let cap = rng.below(total + 1);
        let mut old = old::FlintState {
            index: entries
                .iter()
                .map(|(h, size, kept, used)| (h.clone(), old::FlintMeta { size: *size, kept: *kept, used: *used }))
                .collect(),
            bytes: total,
        };
        let want = if total > cap { old::flint_evict(&mut old, cap) } else { Vec::new() };
        assert_eq!(new_evict(Layout::Tiered, &entries, cap), want);
    }
}

#[test]
fn eviction_matches_markifys_old_code() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for _ in 0..300 {
        // Markify's files are all kept (flat layout)
        let entries = random_entries(&mut rng, true);
        let total: u64 = entries.iter().map(|e| e.1).sum();
        let cap = rng.below(total + 1);
        let mut old = old::MarkifyState {
            index: entries
                .iter()
                .map(|(h, size, _, used)| (h.clone(), old::MarkifyMeta { size: *size, used: *used }))
                .collect(),
            bytes: total,
        };
        let want = if total > cap { old::markify_evict_disk(&mut old, cap / 10 * 9) } else { Vec::new() };
        assert_eq!(new_evict(Layout::Flat, &entries, cap), want);
    }
}

#[test]
fn failures_wait_out_the_retry_window() {
    let dir = temp_dir("retry");
    let fake = Fake::new();
    let config = Config { retry_after: Duration::from_millis(300), ..tiered(1 << 20) };
    let cache = UrlCache::open(dir.clone(), config, fake.fetch());
    let url = "https://x.test/missing";
    assert_eq!(get(&cache, url, Priority::Now), None);
    assert_eq!(cache.status(url), Status::Failed);
    assert!(cache.failed_at(url).is_some());
    // Answered at once, on this thread, without a fetch
    let answered = Arc::new(Mutex::new(None));
    let a = answered.clone();
    let here = std::thread::current().id();
    cache.request(
        url,
        Priority::Now,
        Box::new(move |b| *a.lock().unwrap() = Some((b.is_none(), std::thread::current().id()))),
    );
    assert_eq!(*answered.lock().unwrap(), Some((true, here)));
    cache.prefetch([url]);
    assert_eq!(cache.background_queued(), 0, "prefetch skips it");
    assert_eq!(fake.count(url), 1);
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(cache.status(url), Status::Unknown);
    assert!(cache.failed_at(url).is_some(), "failed_at remembers");
    assert_eq!(get(&cache, url, Priority::Now), None);
    assert_eq!(fake.count(url), 2, "tried again after the window");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn prefetch_skips_what_it_needn_t_fetch() {
    let dir = temp_dir("prefetch");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), tiered(1 << 20), fake.fetch());
    get(&cache, "https://x.test/cached", Priority::Now).unwrap();
    fake.hold();
    cache.prefetch(["https://x.test/cached", "data:image/png;base64,AAAA", "cid:part1", "https://x.test/new"]);
    cache.prefetch(["https://x.test/new"]);
    until("new in flight", || fake.count("https://x.test/new") == 1);
    assert_eq!(cache.status("https://x.test/new"), Status::Pending);
    fake.release();
    until("new landed", || cache.status("https://x.test/new") == Status::Cached);
    assert_eq!(fake.total(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn read_promotes_prefetches_and_notices_deleted_files() {
    let dir = temp_dir("read");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), tiered(1 << 20), fake.fetch());
    let url = "https://x.test/r";
    assert_eq!(cache.read(url), None, "not cached");
    cache.prefetch([url]);
    until("prefetched", || cache.status(url) == Status::Cached);
    let new = dir.join("new").join(hash(url));
    let kept = dir.join("kept").join(hash(url));
    assert!(new.is_file());
    let old = SystemTime::now() - Duration::from_secs(3600);
    set_mtime(&new, old);
    assert_eq!(cache.read(url), body(url));
    assert!(!new.exists() && kept.is_file(), "moved to kept/");
    assert!(std::fs::metadata(&kept).unwrap().modified().unwrap() > old, "mtime touched");
    assert_eq!(cache.disk_usage(), (100, 1));
    // Deleted under the cache: the entry goes and it's fetched again
    std::fs::remove_file(&kept).unwrap();
    assert_eq!(cache.read(url), None);
    assert_eq!(cache.status(url), Status::Unknown);
    assert_eq!(cache.disk_usage(), (0, 0));
    assert_eq!(get(&cache, url, Priority::Now), body(url));
    assert_eq!(fake.count(url), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_worker_refetches_a_file_deleted_under_it() {
    let dir = temp_dir("refetch");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), flat(1 << 20), fake.fetch());
    let url = "https://x.test/gone";
    get(&cache, url, Priority::Now).unwrap();
    std::fs::remove_file(dir.join(hash(url))).unwrap();
    assert_eq!(get(&cache, url, Priority::Now), body(url));
    assert_eq!(fake.count(url), 2);
    assert_eq!(cache.disk_usage(), (100, 1), "the new file replaces the old entry");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn writes_go_through_tmp_and_land_by_priority() {
    let dir = temp_dir("tmp");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), tiered(1 << 20), fake.fetch());
    get(&cache, "https://x.test/now", Priority::Now).unwrap();
    get(&cache, "https://x.test/later", Priority::Background).unwrap();
    assert_eq!(files_in(&dir.join("kept")), vec![hash("https://x.test/now")]);
    assert_eq!(files_in(&dir.join("new")), vec![hash("https://x.test/later")]);
    assert!(files_in(&dir.join("tmp")).is_empty(), "renamed out of tmp/");
    // tmp/ can't be written: the waiter still gets the bytes, nothing is
    // stored, and the URL counts as failed
    std::fs::remove_dir_all(dir.join("tmp")).unwrap();
    std::fs::write(dir.join("tmp"), b"in the way").unwrap();
    assert_eq!(get(&cache, "https://x.test/unstored", Priority::Now), body("https://x.test/unstored"));
    assert_eq!(cache.status("https://x.test/unstored"), Status::Failed);
    assert_eq!(cache.disk_usage(), (200, 2));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unstored_download_can_stay_retryable() {
    let dir = temp_dir("unstored-retry");
    let fake = Fake::new();
    let config = Config { fail_unstored: false, ..flat(1 << 20) };
    let cache = UrlCache::open(dir.clone(), config, fake.fetch());
    std::fs::remove_dir_all(dir.join("tmp")).unwrap();
    std::fs::write(dir.join("tmp"), b"in the way").unwrap();
    let url = "https://x.test/unstored";
    assert_eq!(get(&cache, url, Priority::Now), body(url));
    assert_eq!(cache.status(url), Status::Unknown, "not failed, not cached");
    assert_eq!(cache.failed_at(url), None);
    // Asked again: fetched again, and handed over again
    assert_eq!(get(&cache, url, Priority::Now), body(url));
    assert_eq!(fake.count(url), 2);
    assert_eq!(cache.disk_usage(), (0, 0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn evicting_only_after_a_store_leaves_an_over_cap_folder_alone_until_then() {
    for when in [EvictWhen::AfterStore, EvictWhen::AfterEveryJob] {
        let dir = temp_dir(&format!("evict-when-{when:?}"));
        let fake = Fake::new();
        // Fill 5 x 100 bytes under a big cap
        let cache = UrlCache::open(dir.clone(), flat(1 << 20), fake.fetch());
        for i in 0..5 {
            get(&cache, &format!("https://x.test/{i}"), Priority::Now).unwrap();
        }
        drop(cache);
        // Reopen over a 300-byte cap: 500 bytes, over it
        let config = Config { evict_when: when, ..flat(300) };
        let cache = UrlCache::open(dir.clone(), config, fake.fetch());
        assert_eq!(cache.disk_usage(), (500, 5));
        // A disk hit and a failure
        get(&cache, "https://x.test/0", Priority::Now).unwrap();
        assert_eq!(get(&cache, "https://x.test/missing", Priority::Now), None);
        match when {
            EvictWhen::AfterStore => assert_eq!(cache.disk_usage(), (500, 5), "no store yet: nothing evicted"),
            EvictWhen::AfterEveryJob => assert!(cache.disk_usage().0 <= 270, "evicted to 90 % of the cap"),
        }
        // A stored download: both are within the cap (AfterStore trims to
        // 90 % now; AfterEveryJob already had, and 200 + 100 is not over 300)
        get(&cache, "https://x.test/new", Priority::Now).unwrap();
        assert!(cache.disk_usage().0 <= 300);
        drop(cache);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn the_index_is_built_from_the_files_and_their_mtimes() {
    // Flat: files in the folder; tmp/ and other folders aren't counted
    let dir = temp_dir("startup-flat");
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    std::fs::create_dir_all(dir.join("other")).unwrap();
    std::fs::write(dir.join("tmp").join(hash("https://x.test/half")), [0u8; 50]).unwrap();
    let now = SystemTime::now();
    for (n, age) in [(0, 30), (1, 10), (2, 20)] {
        let path = dir.join(hash(&format!("https://x.test/f{n}")));
        std::fs::write(&path, [0u8; 100]).unwrap();
        set_mtime(&path, now - Duration::from_secs(age * 3600));
    }
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), flat(300), fake.fetch());
    assert_eq!(cache.disk_usage(), (300, 3));
    assert_eq!(cache.status("https://x.test/f1"), Status::Cached);
    // One more: down to 270, so the two least recently used by mtime go (f0, then f2)
    get(&cache, "https://x.test/f3", Priority::Now).unwrap();
    assert_eq!(cache.disk_usage(), (200, 2));
    assert!(!dir.join(hash("https://x.test/f0")).exists());
    assert!(!dir.join(hash("https://x.test/f2")).exists());
    assert!(dir.join(hash("https://x.test/f1")).exists());
    assert!(dir.join("tmp").join(hash("https://x.test/half")).exists(), "tmp/ is left alone");
    let _ = std::fs::remove_dir_all(&dir);

    // Tiered: new/ and kept/, created if missing
    let dir = temp_dir("startup-tiered");
    std::fs::create_dir_all(dir.join("kept")).unwrap();
    std::fs::write(dir.join("kept").join(hash("https://x.test/k")), [0u8; 70]).unwrap();
    std::fs::write(dir.join(hash("https://x.test/stray")), [0u8; 10]).unwrap();
    let cache = UrlCache::open(dir.clone(), tiered(1 << 20), fake.fetch());
    assert_eq!(cache.disk_usage(), (70, 1), "files outside new/ and kept/ aren't the cache's");
    assert!(dir.join("new").is_dir() && dir.join("tmp").is_dir());
    assert_eq!(cache.read("https://x.test/k"), Some(vec![0u8; 70]));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn concurrent_requests_each_hear_once() {
    let dir = temp_dir("concurrent");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), tiered(1 << 20), fake.fetch());
    let (tx, rx) = mpsc::channel();
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let cache = cache.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                for i in 0..20 {
                    let url = format!("https://x.test/c{}", (t + i) % 10);
                    let tx = tx.clone();
                    let want = body(&url);
                    let priority = if i % 3 == 0 { Priority::Background } else { Priority::Now };
                    cache.request(&url, priority, Box::new(move |b| tx.send(b.map(<[u8]>::to_vec) == want).unwrap()));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    drop(tx);
    let answers: Vec<bool> = rx.iter().take(160).collect();
    assert_eq!(answers.len(), 160);
    assert!(answers.iter().all(|ok| *ok), "every answer is the right bytes");
    for n in 0..10 {
        assert_eq!(fake.count(&format!("https://x.test/c{n}")), 1, "c{n} downloaded once");
    }
    until("all stored", || cache.disk_usage() == (1000, 10));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rejected_fetches_count_as_failed() {
    let dir = temp_dir("accept");
    let fake = Fake::new();
    let config = Config { accept: complete_not_html, ..tiered(1 << 20) };
    let cache = UrlCache::open(dir.clone(), config, fake.fetch());
    assert_eq!(get(&cache, "https://x.test/html", Priority::Now), None);
    assert_eq!(cache.status("https://x.test/html"), Status::Failed);
    assert_eq!(cache.disk_usage(), (0, 0));
    assert!(get(&cache, "https://x.test/image", Priority::Now).is_some());
    // The default accepts everything
    let dir2 = temp_dir("accept-all");
    let cache = UrlCache::open(dir2.clone(), tiered(1 << 20), fake.fetch());
    assert!(get(&cache, "https://x.test/html", Priority::Now).is_some());
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(dir2);
}

#[test]
fn discard_drops_the_file_and_cools_down() {
    let dir = temp_dir("discard");
    let fake = Fake::new();
    let cache = UrlCache::open(dir.clone(), flat(1 << 20), fake.fetch());
    let url = "https://x.test/bad";
    get(&cache, url, Priority::Now).unwrap();
    cache.discard(url);
    assert!(!dir.join(hash(url)).exists());
    assert_eq!(cache.disk_usage(), (0, 0));
    assert_eq!(cache.status(url), Status::Failed);
    assert_eq!(get(&cache, url, Priority::Now), None);
    assert_eq!(fake.count(url), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn workers_exit_when_the_cache_is_dropped() {
    let dir = temp_dir("drop");
    let alive = Arc::new(());
    let a = alive.clone();
    let cache = UrlCache::open(
        dir.clone(),
        Config { threads: 3, ..flat(1 << 20) },
        Arc::new(move |_: &str| {
            let _ = &a;
            Some(Fetched { bytes: vec![1], truncated: false })
        }),
    );
    assert!(get(&cache, "https://x.test/one", Priority::Now).is_some());
    drop(cache);
    let start = Instant::now();
    while Arc::strong_count(&alive) > 1 {
        assert!(start.elapsed() < Duration::from_secs(2), "the cache outlived its last handle");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn html_is_recognised() {
    assert!(looks_like_html(b"<!DOCTYPE html><html>"));
    assert!(looks_like_html(b"\xEF\xBB\xBF  \n<HTML lang=en>"));
    assert!(!looks_like_html(b"<?xml version=\"1.0\"?><svg/>"));
    assert!(!looks_like_html(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
    assert!(!looks_like_html(b"\x89PNG\r\n"));
    assert!(!looks_like_html(b""));
    assert!(!complete_not_html(&Fetched { bytes: b"GIF89a".to_vec(), truncated: true }));
    assert!(complete_not_html(&Fetched { bytes: b"GIF89a".to_vec(), truncated: false }));
}

#[test]
fn names_are_sha1_hex() {
    assert_eq!(hash("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
}
