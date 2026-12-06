//! When to try a request again, and how long to wait first. Pure: the caller
//! makes the request, asks [`Policy::step`] what next, and does the waiting
//! (a blocking sleep, a cancellable one, or an async timer).
//!
//! [`Policy::default`] is Markify spclient's rules. Every knob is a field, so
//! an app spells out its own rules with struct-update syntax:
//!
//! ```
//! use kiln_net::retry::{Backoff, Policy, Reauth};
//! use std::time::Duration;
//! // Three retries at 1, 2, 4 s on 429/500/502/503; Retry-After ignored;
//! // network errors not retried; one token refresh on a 401
//! let gmail = Policy {
//!     backoff: Backoff { base: Duration::from_secs(1), factor: 2, cap: Duration::from_secs(4) },
//!     retry_5xx: false,
//!     retry_statuses: &[429, 500, 502, 503],
//!     retry_transport: false,
//!     honor_retry_after: false,
//!     rate_limit: None,
//!     not_found: &[],
//!     reauth: Reauth::Once,
//!     ..Policy::default()
//! };
//! ```

use std::time::Duration;

/// How an attempt ended
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A response came back with this status
    Status(u16),
    /// No response: the network failed
    Transport,
}

/// What to do after an attempt
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 2xx: use the response
    Done,
    /// Wait this long, then try again
    Retry(Duration),
    /// A 401: refresh the credentials and try again (no wait is implied;
    /// the caller decides, and whether this try counts toward `attempts`)
    Reauth,
    /// One of [`Policy::not_found`]
    NotFound,
    /// A 429 whose wait is too long to sit through (or the last try): give
    /// up for now and come back after this long
    RateLimited(Duration),
    /// Give up: return the error
    Fail,
}

/// Exponential backoff: `base · factor^n`, saturating, never above `cap`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    pub base: Duration,
    pub factor: u32,
    pub cap: Duration,
}

impl Backoff {
    /// The wait before retry number `n + 1` (`n` = 0 for the first retry)
    pub fn delay(&self, n: u32) -> Duration {
        self.base.saturating_mul(self.factor.saturating_pow(n)).min(self.cap)
    }
}

/// When a 401 means "refresh the credentials and try again"
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reauth {
    /// Never: a 401 is like any other status
    Never,
    /// Only when the first try got the 401 (Markify spclient)
    FirstAttempt,
    /// The first 401 on any try, once per request (Flint Gmail)
    Once,
}

/// The 429 rules, when a 429 has its own handling
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimit {
    /// The wait when there is no `Retry-After`: `None` is twice the backoff
    pub default_wait: Option<Duration>,
}

/// Retry rules for one kind of request
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Tries in all, the first included
    pub attempts: u32,
    /// Waits between tries
    pub backoff: Backoff,
    /// Retry any 5xx
    pub retry_5xx: bool,
    /// Further statuses retried with backoff (or the only ones, with
    /// `retry_5xx: false`)
    pub retry_statuses: &'static [u16],
    /// Retry when no response came back
    pub retry_transport: bool,
    /// A retried status waits for its `Retry-After` instead of the backoff
    pub honor_retry_after: bool,
    /// The longest wait inside a call: a retry's wait is cut to it, and a
    /// 429 asking for longer is [`Step::RateLimited`]
    pub max_wait: Duration,
    /// `Some`: a 429 honours `Retry-After` and ends as
    /// [`Step::RateLimited`]. `None`: a 429 is an ordinary status (retried
    /// only if listed in `retry_statuses`).
    pub rate_limit: Option<RateLimit>,
    /// Statuses that mean the thing isn't there
    pub not_found: &'static [u16],
    /// When a 401 asks for fresh credentials
    pub reauth: Reauth,
}

impl Default for Policy {
    /// Markify spclient's rules: 4 tries; 0.5, 1, 2 s backoff (capped at
    /// 8 s); 5xx and network errors retried, honouring `Retry-After` up to
    /// 30 s; a 429 waits for `Retry-After` (else twice the backoff) and is
    /// `RateLimited` past 30 s or on the last try; 404 and 410 are
    /// `NotFound`; a 401 on the first try asks for fresh credentials.
    fn default() -> Self {
        Policy {
            attempts: 4,
            backoff: Backoff { base: Duration::from_millis(500), factor: 2, cap: Duration::from_secs(8) },
            retry_5xx: true,
            retry_statuses: &[],
            retry_transport: true,
            honor_retry_after: true,
            max_wait: Duration::from_secs(30),
            rate_limit: Some(RateLimit { default_wait: None }),
            not_found: &[404, 410],
            reauth: Reauth::FirstAttempt,
        }
    }
}

impl Policy {
    /// What to do after try number `attempt` (1-based) ended with
    /// `outcome`. `reauthed`: this request already took a [`Step::Reauth`].
    /// `retry_after`: the response's `Retry-After`, when it had one.
    pub fn step(&self, attempt: u32, reauthed: bool, outcome: Outcome, retry_after: Option<Duration>) -> Step {
        let last = attempt >= self.attempts;
        let backoff = self.backoff.delay(attempt.saturating_sub(1));
        match outcome {
            Outcome::Status(200..=299) => Step::Done,
            Outcome::Status(s) if self.not_found.contains(&s) => Step::NotFound,
            Outcome::Status(429) if self.rate_limit.is_some() => {
                let default = self.rate_limit.and_then(|r| r.default_wait).unwrap_or(backoff.saturating_mul(2));
                let wait = retry_after.unwrap_or(default);
                if last || wait > self.max_wait {
                    Step::RateLimited(wait)
                } else {
                    Step::Retry(wait)
                }
            }
            Outcome::Status(401) if self.reauths(attempt, reauthed) => Step::Reauth,
            outcome if !last && self.retries(outcome) => {
                let wait = if self.honor_retry_after { retry_after.unwrap_or(backoff) } else { backoff };
                Step::Retry(wait.min(self.max_wait))
            }
            _ => Step::Fail,
        }
    }

    fn reauths(&self, attempt: u32, reauthed: bool) -> bool {
        match self.reauth {
            Reauth::Never => false,
            Reauth::FirstAttempt => attempt == 1 && !reauthed,
            Reauth::Once => !reauthed,
        }
    }

    fn retries(&self, outcome: Outcome) -> bool {
        match outcome {
            Outcome::Transport => self.retry_transport,
            Outcome::Status(s) => (self.retry_5xx && (500..=599).contains(&s)) || self.retry_statuses.contains(&s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- Markify spclient's `next_step`, as it was before kiln-net, and its
    // tests (markify-core/src/api/spclient.rs), verbatim ----

    #[derive(Debug, PartialEq, Eq)]
    enum OldStep {
        Done,
        Retry(std::time::Duration),
        NotFound,
        RateLimited(std::time::Duration),
        Fail,
    }

    const ATTEMPTS: u32 = 4;
    const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

    fn old_next_step(status: Option<u16>, retry_after: Option<std::time::Duration>, attempt: u32) -> OldStep {
        use std::time::Duration;
        use OldStep as Step;
        let last = attempt >= ATTEMPTS;
        let backoff = Duration::from_millis(500 << (attempt.saturating_sub(1)).min(4));
        match status {
            Some(200..=299) => Step::Done,
            Some(404) | Some(410) => Step::NotFound,
            Some(429) => {
                let wait = retry_after.unwrap_or(backoff * 2);
                if last || wait > MAX_WAIT {
                    Step::RateLimited(wait)
                } else {
                    Step::Retry(wait)
                }
            }
            // A token may have just expired: once more
            Some(401) if attempt == 1 => Step::Retry(Duration::from_millis(200)),
            Some(500..=599) | None if !last => Step::Retry(retry_after.unwrap_or(backoff).min(MAX_WAIT)),
            _ => Step::Fail,
        }
    }

    /// `Policy::default()` driven the way spclient drives it: a 401 that
    /// asks for fresh credentials is a 200 ms retry
    fn next_step(status: Option<u16>, retry_after: Option<Duration>, attempt: u32) -> OldStep {
        let outcome = status.map(Outcome::Status).unwrap_or(Outcome::Transport);
        match Policy::default().step(attempt, false, outcome, retry_after) {
            Step::Done => OldStep::Done,
            Step::Retry(d) => OldStep::Retry(d),
            Step::Reauth => OldStep::Retry(Duration::from_millis(200)),
            Step::NotFound => OldStep::NotFound,
            Step::RateLimited(d) => OldStep::RateLimited(d),
            Step::Fail => OldStep::Fail,
        }
    }

    #[test]
    fn retry_rules() {
        use OldStep as Step;
        assert_eq!(next_step(Some(200), None, 1), Step::Done);
        assert_eq!(next_step(Some(404), None, 1), Step::NotFound);
        // 429: wait as told, give up past 30 s or on the last try
        assert_eq!(next_step(Some(429), Some(Duration::from_secs(3)), 1), Step::Retry(Duration::from_secs(3)));
        assert_eq!(next_step(Some(429), Some(Duration::from_secs(59)), 1), Step::RateLimited(Duration::from_secs(59)));
        assert_eq!(next_step(Some(429), None, 1), Step::Retry(Duration::from_secs(1)));
        assert!(matches!(next_step(Some(429), Some(Duration::from_secs(1)), ATTEMPTS), Step::RateLimited(_)));
        // 5xx and network errors back off: 0.5, 1, 2 s, then fail
        assert_eq!(next_step(Some(503), None, 1), Step::Retry(Duration::from_millis(500)));
        assert_eq!(next_step(None, None, 2), Step::Retry(Duration::from_secs(1)));
        assert_eq!(next_step(Some(502), None, 3), Step::Retry(Duration::from_secs(2)));
        assert_eq!(next_step(Some(502), None, ATTEMPTS), Step::Fail);
        // 401 once, other 4xx never
        assert!(matches!(next_step(Some(401), None, 1), Step::Retry(_)));
        assert_eq!(next_step(Some(401), None, 2), Step::Fail);
        assert_eq!(next_step(Some(400), None, 1), Step::Fail);
    }

    /// Every status, attempt and Retry-After against the old function
    #[test]
    fn default_policy_is_spclients_next_step_everywhere() {
        let waits = [None, Some(0), Some(1), Some(3), Some(29), Some(30), Some(31), Some(59), Some(3600)]
            .map(|s| s.map(Duration::from_secs));
        let waits = waits.iter().copied().chain([Some(Duration::from_millis(30_001)), Some(Duration::from_millis(1))]);
        let waits: Vec<_> = waits.collect();
        let attempts = (0..=12).chain([31, 32, 33, 1000, u32::MAX - 1, u32::MAX]);
        let mut n = 0;
        for attempt in attempts {
            for status in (0..=1000u16).map(Some).chain([None, Some(u16::MAX)]) {
                for &ra in &waits {
                    assert_eq!(
                        next_step(status, ra, attempt),
                        old_next_step(status, ra, attempt),
                        "status {status:?}, retry_after {ra:?}, attempt {attempt}"
                    );
                    n += 1;
                }
            }
        }
        assert!(n > 200_000);
    }

    #[test]
    fn backoff_saturates_at_its_cap() {
        let b = Backoff { base: Duration::from_millis(500), factor: 2, cap: Duration::from_secs(8) };
        let got: Vec<_> = (0..7).map(|n| b.delay(n).as_millis()).collect();
        assert_eq!(got, [500, 1000, 2000, 4000, 8000, 8000, 8000]);
        assert_eq!(b.delay(u32::MAX), Duration::from_secs(8));
        // The outbox's: 5 s · 2^n up to 5 min
        let outbox = Backoff { base: Duration::from_secs(5), factor: 2, cap: Duration::from_secs(300) };
        assert_eq!(outbox.delay(0), Duration::from_secs(5));
        assert_eq!(outbox.delay(5), Duration::from_secs(160));
        assert_eq!(outbox.delay(6), Duration::from_secs(300));
        assert_eq!(outbox.delay(64), Duration::from_secs(300));
    }

    #[test]
    fn reauth_once_on_any_try() {
        let p = Policy { reauth: Reauth::Once, ..Policy::default() };
        assert_eq!(p.step(2, false, Outcome::Status(401), None), Step::Reauth);
        assert_eq!(p.step(2, true, Outcome::Status(401), None), Step::Fail);
        let p = Policy { reauth: Reauth::Never, ..Policy::default() };
        assert_eq!(p.step(1, false, Outcome::Status(401), None), Step::Fail);
    }

    #[test]
    fn a_429_without_its_own_rules_is_an_ordinary_status() {
        let p = Policy { rate_limit: None, ..Policy::default() };
        assert_eq!(p.step(1, false, Outcome::Status(429), None), Step::Fail);
        let p = Policy { rate_limit: None, retry_statuses: &[429], honor_retry_after: false, ..Policy::default() };
        assert_eq!(p.step(1, false, Outcome::Status(429), Some(Duration::from_secs(9))), Step::Retry(Duration::from_millis(500)));
        assert_eq!(p.step(4, false, Outcome::Status(429), None), Step::Fail);
        let p = Policy { rate_limit: Some(RateLimit { default_wait: Some(Duration::from_secs(5)) }), ..Policy::default() };
        assert_eq!(p.step(1, false, Outcome::Status(429), None), Step::Retry(Duration::from_secs(5)));
    }
}
