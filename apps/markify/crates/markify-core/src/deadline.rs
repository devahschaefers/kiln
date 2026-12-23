//! How long a piece of work may take, whatever it asks of Spotify.
//!
//! librespot's HTTP client has no timeout of its own, and one change to a
//! playlist can be several requests with waits in between. [`within`] gives
//! the thread it runs on until a moment; every request made there
//! (`api/spclient.rs`) is dropped at that moment, and none is sent after it.
//! So once the time is up nothing more reaches Spotify for that work, though
//! what was on its way may have.

use anyhow::Result;
use std::cell::Cell;
use std::future::Future;
use std::time::{Duration, Instant};

thread_local!(static UNTIL: Cell<Option<Instant>> = const { Cell::new(None) });

/// Spotify didn't answer, or not in time: whether it did what was asked
/// isn't known
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoAnswer;

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Spotify didn't answer")
    }
}

impl std::error::Error for NoAnswer {}

/// Run `work` with `limit` for all it asks of Spotify (less, inside another
/// `within` that ends sooner)
pub fn within<T>(limit: Duration, work: impl FnOnce() -> T) -> T {
    until(Some(Instant::now() + limit), work)
}

/// When this thread's work must be done, to hand to threads it starts
pub fn end() -> Option<Instant> {
    UNTIL.get()
}

/// Run `work` until `end` (another thread's [`end`]), as [`within`] does
pub fn until<T>(end: Option<Instant>, work: impl FnOnce() -> T) -> T {
    struct Back(Option<Instant>);
    impl Drop for Back {
        fn drop(&mut self) {
            UNTIL.set(self.0);
        }
    }
    let was = Back(UNTIL.get());
    UNTIL.set(match (was.0, end) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    });
    work()
}

/// The time left on this thread; none when nothing limits it
pub fn left() -> Option<Duration> {
    UNTIL.get().map(|end| end.saturating_duration_since(Instant::now()))
}

/// Whether the time is up
pub fn is_over() -> bool {
    left() == Some(Duration::ZERO)
}

/// `request`'s answer, or [`NoAnswer`] after `left` (then it's dropped)
pub(crate) async fn answer<T>(left: Option<Duration>, request: impl Future<Output = Result<T>>) -> Result<T> {
    match left {
        None => request.await,
        Some(Duration::ZERO) => Err(NoAnswer.into()),
        Some(left) => tokio::time::timeout(left, request).await.unwrap_or_else(|_| Err(NoAnswer.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn the_sooner_end_holds_and_goes_with_its_work() {
        assert_eq!(left(), None);
        within(Duration::from_secs(5), || {
            within(Duration::from_secs(50), || assert!(left().unwrap() <= Duration::from_secs(5)));
            within(Duration::ZERO, || assert!(is_over()));
            assert!(!is_over());
            let end = end();
            std::thread::spawn(move || {
                assert_eq!(left(), None, "each thread its own");
                until(end, || assert!(left().is_some()));
            })
            .join()
            .unwrap();
        });
        assert_eq!(left(), None);
        let _ = std::panic::catch_unwind(|| within(Duration::ZERO, || panic!("as a request might")));
        assert_eq!(left(), None);
    }

    #[test]
    fn a_request_that_hangs_is_dropped_and_none_starts_late() {
        struct Dropped(Arc<AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let run = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let gone = Arc::new(AtomicBool::new(false));
        let held = Dropped(gone.clone());
        let hangs = async move {
            let _held = held;
            std::future::pending::<Result<()>>().await
        };
        let e = run.block_on(answer(Some(Duration::from_millis(30)), hangs)).unwrap_err();
        assert!(e.is::<NoAnswer>() && gone.load(Ordering::SeqCst));
        let sent = AtomicBool::new(false);
        let late = async {
            sent.store(true, Ordering::SeqCst);
            Ok(())
        };
        assert!(run.block_on(answer(Some(Duration::ZERO), late)).is_err());
        assert!(!sent.load(Ordering::SeqCst));
        assert_eq!(run.block_on(answer(None, async { Ok(7) })).unwrap(), 7);
        assert_eq!(run.block_on(answer(Some(Duration::from_secs(5)), async { Ok(7) })).unwrap(), 7);
    }
}
