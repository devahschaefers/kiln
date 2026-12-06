//! Wall-clock time as numbers: milliseconds (or seconds) since the Unix
//! epoch, UTC. A clock before 1970 reads as 0.
//!
//! Code that tests need to step through time takes a [`Clock`]: the
//! [`SystemClock`] in the app, a [`ManualClock`] in tests.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch, UTC
pub type Millis = i64;

/// Now, in milliseconds since the Unix epoch
pub fn now_ms() -> Millis {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Now, in whole seconds since the Unix epoch
pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A source of the time, in Unix milliseconds
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> Millis;
}

/// The real time
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> Millis {
        now_ms()
    }
}

/// The real time, shared
pub fn system() -> Arc<dyn Clock> {
    Arc::new(SystemClock)
}

/// A clock that only moves when told to
#[derive(Default)]
pub struct ManualClock {
    now: AtomicI64,
}

impl ManualClock {
    pub fn new(start_ms: Millis) -> Arc<ManualClock> {
        Arc::new(ManualClock { now: AtomicI64::new(start_ms) })
    }

    pub fn advance(&self, ms: Millis) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn set(&self, ms: Millis) {
        self.now.store(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> Millis {
        self.now.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_clock_is_now() {
        let before = now_ms();
        let read = system().now_ms();
        let after = now_ms();
        assert!(before <= read && read <= after);
        // 2020-01-01 or later, and seconds agree with milliseconds
        assert!(before > 1_577_836_800_000);
        assert!(now_secs().abs_diff((after / 1000) as u64) <= 1);
    }

    #[test]
    fn a_manual_clock_moves_only_when_told() {
        let clock = ManualClock::new(1_000);
        assert_eq!(clock.now_ms(), 1_000);
        clock.advance(250);
        assert_eq!(clock.now_ms(), 1_250);
        clock.set(5);
        assert_eq!(clock.now_ms(), 5);
        let shared: Arc<dyn Clock> = clock.clone();
        clock.advance(1);
        assert_eq!(shared.now_ms(), 6);
        assert_eq!(ManualClock::default().now_ms(), 0);
    }
}
