//! Fetch images ahead for mail the reader will probably open, so it shows
//! complete the moment it is opened.
//!
//! Which mail: everything in the inbox from the last week, except from
//! senders whose mail is almost never read; older inbox mail (up to two
//! months) only while unread and likely to be opened. "Likely" follows Gmail
//! Priority Inbox's strongest signals, kept to local counts: how much of the
//! sender's mail has been read (smoothed, so a sender seen once or twice
//! isn't 0 or 1), whether the reader wrote in the conversation, and whether
//! it is starred, important, or from a person.
//!
//! A pass runs at start and after mail changes (at most every few minutes);
//! the fetching itself is `crate::images` (background priority, a daily cap).

use flint_core::{Category, Engine, PrefetchCandidate, SenderReads};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const DAY_MS: i64 = 24 * 3600 * 1000;
/// Everything this recent is fetched (bar senders that are never read)
const WINDOW_MS: i64 = 7 * DAY_MS;
/// Older mail is considered back to here
const HORIZON_MS: i64 = 60 * DAY_MS;
/// How far back a sender's reading history counts
const HISTORY_MS: i64 = 180 * DAY_MS;
const MAX_CANDIDATES: usize = 5000;
/// Thresholds on the chance of an open
const RECENT_MIN: f32 = 0.1;
const OLDER_MIN: f32 = 0.5;
/// Passes at most this often
const MIN_GAP: Duration = Duration::from_secs(5 * 60);

struct Trigger {
    poked: Mutex<bool>,
    wake: Condvar,
}

fn trigger() -> &'static Trigger {
    static T: OnceLock<Trigger> = OnceLock::new();
    T.get_or_init(|| Trigger { poked: Mutex::new(true), wake: Condvar::new() })
}

/// Start the pass loop (a first pass runs right away)
pub fn start(engine: Engine) {
    std::thread::Builder::new()
        .name("image-prefetch".into())
        .spawn(move || {
            let t = trigger();
            let mut last: Option<Instant> = None;
            loop {
                {
                    let mut poked = t.poked.lock().unwrap();
                    while !*poked {
                        poked = t.wake.wait(poked).unwrap();
                    }
                    *poked = false;
                }
                if let Some(at) = last {
                    std::thread::sleep(MIN_GAP.saturating_sub(at.elapsed()));
                }
                last = Some(Instant::now());
                match pass(&engine) {
                    Ok((messages, queued)) => {
                        log::info!("[prefetch] {messages} messages to fetch ahead; {queued} images queued")
                    }
                    Err(e) => log::warn!("[prefetch] pass failed: {e:#}"),
                }
            }
        })
        .expect("spawn image prefetch");
}

/// Mail changed: run a pass soon
pub fn poke() {
    let t = trigger();
    *t.poked.lock().unwrap() = true;
    t.wake.notify_one();
}

fn pass(engine: &Engine) -> anyhow::Result<(usize, usize)> {
    let now = crate::app::now_ms();
    let store = engine.store();
    let reads = store.sender_reads(now - HISTORY_MS)?;
    let candidates = store.prefetch_candidates(now - HORIZON_MS, MAX_CANDIDATES)?;
    let before = crate::images::background_queued();
    let mut wanted = 0;
    for c in &candidates {
        let r = reads.get(&(c.account_id.clone(), c.from_addr.clone())).copied().unwrap_or_default();
        if !worth_fetching(c, r, now) {
            continue;
        }
        wanted += 1;
        crate::images::prefetch(flint_html::trackers::shown_images(&c.html));
    }
    Ok((wanted, crate::images::background_queued().saturating_sub(before)))
}

/// The chance the reader opens this message
pub fn open_chance(c: &PrefetchCandidate, sender: SenderReads) -> f32 {
    let mut p = (sender.seen as f32 + 1.0) / (sender.received as f32 + 2.0);
    if c.own_thread {
        p = p.max(0.8);
    }
    if c.flagged || c.important {
        p += 0.2;
    }
    if c.category == Category::People {
        p += 0.1;
    }
    p.min(1.0)
}

fn worth_fetching(c: &PrefetchCandidate, sender: SenderReads, now: i64) -> bool {
    let p = open_chance(c, sender);
    if now - c.date_ms <= WINDOW_MS {
        p >= RECENT_MIN
    } else {
        // Read already (here or elsewhere): a second look is rare, and one
        // here kept its images anyway
        !c.seen && p >= OLDER_MIN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(age_days: i64, seen: bool) -> PrefetchCandidate {
        PrefetchCandidate {
            account_id: "a".into(),
            thread_key: "t".into(),
            date_ms: 1_000 * DAY_MS - age_days * DAY_MS,
            seen,
            flagged: false,
            important: false,
            category: Category::Notifications,
            from_addr: "news@example.com".into(),
            own_thread: false,
            html: String::new(),
        }
    }

    const NOW: i64 = 1_000 * DAY_MS;

    #[test]
    fn last_week_is_fetched_unless_the_sender_is_never_read() {
        let never = SenderReads { received: 40, seen: 0 };
        let sometimes = SenderReads { received: 40, seen: 8 };
        assert!(!worth_fetching(&cand(2, false), never, NOW));
        assert!(worth_fetching(&cand(2, false), sometimes, NOW));
        // A new sender: no history is not evidence against
        assert!(worth_fetching(&cand(2, false), SenderReads::default(), NOW));
    }

    #[test]
    fn older_mail_only_when_unread_and_likely() {
        let usually = SenderReads { received: 20, seen: 18 };
        let rarely = SenderReads { received: 20, seen: 4 };
        assert!(worth_fetching(&cand(20, false), usually, NOW));
        assert!(!worth_fetching(&cand(20, true), usually, NOW));
        assert!(!worth_fetching(&cand(20, false), rarely, NOW));
        let mut mine = cand(20, false);
        mine.own_thread = true;
        assert!(worth_fetching(&mine, rarely, NOW));
    }
}
