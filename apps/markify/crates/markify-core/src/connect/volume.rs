//! The volume of a device that isn't Markify's own: the slider's values on
//! their way to Spotify.
//!
//! A drag asks for many values. They go one at a time, at most one every
//! [`EVERY`], and only the newest that hasn't gone matters, so the last one
//! always goes. A device whose request Spotify refuses isn't asked again
//! until Markify is restarted ([`Volumes::refused`]); no answer, a server
//! error or a 429 says nothing about the device, so it stays allowed.

use super::link::{Link, Refused};
use crate::api::RateLimited;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The shortest time between two requests
pub const EVERY: Duration = Duration::from_millis(150);
/// After a request that got no answer (or a 5xx), the next waits this long
const AFTER_FAILURE: Duration = Duration::from_secs(1);
/// Spotify asking for a wait up to this long is sat out; a longer one drops
/// the value (a volume that changes a minute after the drag is worse than
/// one that doesn't)
const SHORT_WAIT: Duration = Duration::from_secs(2);
/// Times one value goes out again after a short wait
const TRIES: u8 = 3;

/// Connect volumes are 0..=65535
pub fn wire(volume: f32) -> u16 {
    (volume.clamp(0., 1.) * 65_535.).round() as u16
}

/// How the last value asked of a device went
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sent {
    /// Nothing was asked of it
    Never,
    /// Waiting to go, or on its way
    Sending,
    /// Spotify took it, then
    Taken(Instant),
    /// It didn't go through; the device may take the next one
    Failed,
    /// Spotify refused: the device isn't asked again
    Refused,
}

struct Wish {
    device: String,
    volume: u16,
    tries: u8,
}

#[derive(Default)]
struct State {
    /// What's still to go: the newest value for each device
    wanted: Vec<Wish>,
    /// The device whose request is on its way
    sending: Option<String>,
    /// How each device's last finished request went
    done: HashMap<String, Sent>,
    refused: HashSet<String>,
    not_before: Option<Instant>,
    stop: bool,
}

#[derive(Default)]
pub struct Volumes {
    state: Mutex<State>,
    wake: Condvar,
}

/// What a finished request means for the player
pub enum Outcome {
    Taken,
    /// This device doesn't take volume changes
    Refused,
    /// Nothing about the device: the network, a 5xx, a long 429
    Failed(String),
}

impl Volumes {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ask for `volume` on `device`, in place of any value for it that
    /// hasn't gone yet. False if it won't be sent.
    pub fn want(&self, device: &str, volume: u16) -> bool {
        let mut s = self.state();
        let long_wait = s.not_before.is_some_and(|t| t.saturating_duration_since(Instant::now()) > SHORT_WAIT);
        if s.stop || long_wait || s.refused.contains(device) {
            return false;
        }
        s.wanted.retain(|w| w.device != device);
        s.wanted.push(Wish { device: device.into(), volume, tries: 0 });
        self.wake.notify_all();
        true
    }

    pub fn sent(&self, device: &str) -> Sent {
        let s = self.state();
        if s.refused.contains(device) {
            Sent::Refused
        } else if s.sending.as_deref() == Some(device) || s.wanted.iter().any(|w| w.device == device) {
            Sent::Sending
        } else {
            s.done.get(device).copied().unwrap_or(Sent::Never)
        }
    }

    /// Spotify refused a volume for `device` in this run
    pub fn refused(&self, device: &str) -> bool {
        self.state().refused.contains(device)
    }

    /// Send nothing more; [`Volumes::run`] returns
    pub fn stop(&self) {
        let mut s = self.state();
        s.stop = true;
        s.wanted.clear();
        self.wake.notify_all();
    }

    /// The next value to go, once it may. None: stopped.
    fn next(&self) -> Option<Wish> {
        let mut s = self.state();
        loop {
            if s.stop {
                return None;
            }
            let wait = s.not_before.map(|t| t.saturating_duration_since(Instant::now())).filter(|d| !d.is_zero());
            s = match wait {
                _ if s.wanted.is_empty() => self.wake.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(d) => self.wake.wait_timeout(s, d).unwrap_or_else(|e| e.into_inner()).0,
                None => {
                    let w = s.wanted.remove(0);
                    s.sending = Some(w.device.clone());
                    return Some(w);
                }
            };
        }
    }

    /// Send what's wanted, until [`Volumes::stop`]. `told` hears how each
    /// request went. A request with no answer in `timeout()` is left behind
    /// (librespot's HTTP client has no timeout of its own).
    pub fn run(&self, link: &Arc<dyn Link>, me: &str, timeout: impl Fn() -> Duration, told: impl Fn(&str, Outcome)) {
        while let Some(wish) = self.next() {
            let started = Instant::now();
            log::info!("[connect] > volume {} to {}", wish.volume, wish.device);
            let (tx, rx) = channel();
            let (l, from, to, volume) = (link.clone(), me.to_string(), wish.device.clone(), wish.volume);
            let spawned = std::thread::Builder::new().name("markify-connect-put".into()).spawn(move || {
                let _ = tx.send(l.set_volume(&from, &to, volume));
            });
            let limit = timeout();
            let result = match spawned {
                Ok(_) => rx.recv_timeout(limit).unwrap_or_else(|_| Err(anyhow::anyhow!("no answer in {limit:?}"))),
                Err(e) => Err(e.into()),
            };
            let device = wish.device.clone();
            let outcome = self.finish(wish, started, result);
            if let Some(o) = outcome {
                told(&device, o);
            }
        }
    }

    /// Note how a request went. None: the same value goes again.
    fn finish(&self, wish: Wish, started: Instant, result: anyhow::Result<()>) -> Option<Outcome> {
        let mut s = self.state();
        s.sending = None;
        let now = Instant::now();
        s.not_before = Some(started + EVERY);
        let Err(e) = result else {
            s.done.insert(wish.device, Sent::Taken(now));
            return Some(Outcome::Taken);
        };
        if let Some(RateLimited { retry_after }) = e.downcast_ref::<RateLimited>() {
            let wait = (*retry_after).max(AFTER_FAILURE);
            log::warn!("[connect] volume: Spotify asked to wait {wait:?}");
            s.not_before = Some(now + wait);
            if wait <= SHORT_WAIT && wish.tries < TRIES && !s.stop {
                if !s.wanted.iter().any(|w| w.device == wish.device) {
                    s.wanted.push(Wish { tries: wish.tries + 1, ..wish });
                }
                return None;
            }
            s.wanted.clear();
            s.done.insert(wish.device, Sent::Failed);
            return Some(Outcome::Failed(e.to_string()));
        }
        // A 401 or a 408 is about the request, not the device
        let refused = e.downcast_ref::<Refused>().is_some_and(|r| (400..500).contains(&r.status) && !matches!(r.status, 401 | 408));
        if refused {
            log::warn!("[connect] volume: {e:#}; {} isn't asked again in this run", wish.device);
            s.wanted.retain(|w| w.device != wish.device);
            s.refused.insert(wish.device);
            return Some(Outcome::Refused);
        }
        log::warn!("[connect] volume: {e:#}");
        s.not_before = Some(now + AFTER_FAILURE);
        s.done.insert(wish.device, Sent::Failed);
        Some(Outcome::Failed(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_on_the_wire() {
        assert_eq!((wire(0.), wire(0.5), wire(1.)), (0, 32_768, 65_535));
        assert_eq!((wire(-1.), wire(7.), wire(f32::NAN)), (0, 65_535, 0));
    }

    fn wish(v: &Volumes, device: &str, volume: u16) -> Wish {
        assert!(v.want(device, volume));
        v.next().unwrap()
    }

    fn refusal(status: u16) -> anyhow::Error {
        Refused { status, path: "/connect-state/v1/connect/volume".into() }.into()
    }

    #[test]
    fn only_the_newest_value_waits_for_each_device() {
        let v = Volumes::default();
        for n in 1..=5 {
            v.want("a", n);
        }
        v.want("b", 9);
        v.want("a", 6);
        let s = v.state();
        assert_eq!(s.wanted.iter().map(|w| (w.device.as_str(), w.volume)).collect::<Vec<_>>(), [("b", 9), ("a", 6)]);
    }

    #[test]
    fn a_4xx_is_about_the_device_and_the_rest_isnt() {
        for status in [400, 403, 404, 405, 422] {
            let v = Volumes::default();
            let w = wish(&v, "a", 1);
            v.want("a", 2);
            assert!(matches!(v.finish(w, Instant::now(), Err(refusal(status))), Some(Outcome::Refused)), "{status}");
            assert_eq!(v.sent("a"), Sent::Refused);
            assert!(!v.want("a", 3), "{status}: not asked again");
            assert!(v.state().wanted.is_empty(), "what waited is dropped too");
            assert!(v.want("b", 3), "other devices are");
        }
        for e in [refusal(401), refusal(408), refusal(500), refusal(503), anyhow::anyhow!("no route to host")] {
            let v = Volumes::default();
            let w = wish(&v, "a", 1);
            assert!(matches!(v.finish(w, Instant::now(), Err(e)), Some(Outcome::Failed(_))));
            assert!(!v.refused("a"));
            assert!(v.want("a", 2));
        }
    }

    #[test]
    fn a_429_waits_a_little_or_gives_up() {
        let limited = |s| RateLimited { retry_after: Duration::from_secs(s) }.into();
        let v = Volumes::default();
        let w = wish(&v, "a", 1);
        assert!(v.finish(w, Instant::now(), Err(limited(1))).is_none(), "the same value goes again");
        assert_eq!(v.sent("a"), Sent::Sending);
        // A newer value takes its place
        let v = Volumes::default();
        let w = wish(&v, "a", 1);
        v.want("a", 2);
        assert!(v.finish(w, Instant::now(), Err(limited(1))).is_none());
        assert_eq!(v.state().wanted.iter().map(|w| w.volume).collect::<Vec<_>>(), [2]);
        // A long wait: nothing goes out later, and nothing new is taken on
        let v = Volumes::default();
        let w = wish(&v, "a", 1);
        assert!(matches!(v.finish(w, Instant::now(), Err(limited(60))), Some(Outcome::Failed(_))));
        assert_eq!(v.sent("a"), Sent::Failed);
        assert!(!v.want("a", 2) && !v.refused("a"));
    }
}
