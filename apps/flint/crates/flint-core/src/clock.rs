//! Wall-clock source (unix ms). Injected so tests can step through undo
//! windows and backoff the way the TS suites fake `Date`.
//!
//! Now Kiln's shared clock (`kiln_core::time`).

pub use kiln_core::time::{system, Clock, ManualClock, SystemClock};
