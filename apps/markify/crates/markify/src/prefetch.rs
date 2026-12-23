//! Artist pages before they're opened: the ones seen lately, kept a while
//! (Back and a second visit draw at once), and the one under the pointer or
//! the keyboard's card, fetched ahead of the click.
//!
//! An artist page costs two metadata round trips (~150-250 ms warm). The
//! pointer usually rests on a name or card longer than that before the
//! click, so a page fetched after a short dwell is often there by then.
//! Prefetching is held back: one at a time, only after [`DWELL`], and at
//! most [`PER_MINUTE`] a minute (sweeping the pointer down a list starts
//! none, or a few).

use markify_core::{Artist, ArtistPage};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long the pointer (or the keyboard's card) rests on an artist before
/// their page is fetched
pub const DWELL: Duration = Duration::from_millis(150);
/// How long a page is shown as it was fetched before it's asked for again
pub const TTL: Duration = Duration::from_secs(10 * 60);
/// Pages kept
const CAP: usize = 24;
/// Prefetches started in any minute
pub const PER_MINUTE: usize = 12;

/// Artist pages fetched lately, newest last
#[derive(Default)]
pub struct ArtistPages {
    entries: VecDeque<(Instant, Rc<ArtistPage>)>,
}

impl ArtistPages {
    /// The page, if it was fetched within [`TTL`] of `now`
    pub fn get(&mut self, uri: &str, now: Instant) -> Option<Rc<ArtistPage>> {
        self.entries.retain(|(at, _)| now.saturating_duration_since(*at) < TTL);
        self.entries.iter().find(|(_, p)| p.artist.uri == uri).map(|(_, p)| p.clone())
    }

    pub fn put(&mut self, page: Rc<ArtistPage>, now: Instant) {
        self.entries.retain(|(_, p)| p.artist.uri != page.artist.uri);
        self.entries.push_back((now, page));
        while self.entries.len() > CAP {
            self.entries.pop_front();
        }
    }
}

/// "Fans also like" for the artist pages seen lately, newest last: asked
/// for once a page is up, and kept as long as the app runs (up to [`CAP`])
#[derive(Default)]
pub struct Related {
    entries: VecDeque<(String, Rc<Vec<Artist>>)>,
    in_flight: Option<String>,
}

impl Related {
    pub fn get(&self, uri: &str) -> Option<Rc<Vec<Artist>>> {
        self.entries.iter().find(|(u, _)| u == uri).map(|(_, a)| a.clone())
    }

    /// Whether to ask for `uri`'s now: not known, and not being asked for
    pub fn may_start(&mut self, uri: &str) -> bool {
        if self.get(uri).is_some() || self.in_flight.as_deref() == Some(uri) {
            return false;
        }
        self.in_flight = Some(uri.to_string());
        true
    }

    /// The answer, or None when it failed: the next visit asks again
    pub fn finished(&mut self, uri: &str, artists: Option<Vec<Artist>>) {
        if self.in_flight.as_deref() == Some(uri) {
            self.in_flight = None;
        }
        if let Some(artists) = artists {
            self.entries.retain(|(u, _)| u != uri);
            self.entries.push_back((uri.to_string(), Rc::new(artists)));
            while self.entries.len() > CAP {
                self.entries.pop_front();
            }
        }
    }
}

/// Which artist the pointer or keyboard rests on, and the prefetch running
#[derive(Default)]
pub struct Prefetch {
    /// The artist under the pointer or the keyboard's card
    wanted: Option<String>,
    in_flight: Option<String>,
    /// When the prefetches of the last minute started
    started: VecDeque<Instant>,
    /// The page (by `page_seq`) that opened while its prefetch was running
    /// and shows the prefetch's result instead of fetching again
    pub adopt: Option<u64>,
}

impl Prefetch {
    /// The pointer moved onto (`on`) or off an artist. True when a dwell
    /// should start for them.
    pub fn hover(&mut self, uri: &str, on: bool) -> bool {
        if on {
            let new = self.wanted.as_deref() != Some(uri);
            self.wanted = Some(uri.to_string());
            new
        } else {
            if self.wanted.as_deref() == Some(uri) {
                self.wanted = None;
            }
            false
        }
    }

    /// The keyboard moved to a card: an artist's (a dwell starts when it's
    /// new) or something else
    pub fn focus(&mut self, uri: Option<&str>) -> bool {
        match uri {
            Some(uri) => self.hover(uri, true),
            None => {
                self.wanted = None;
                false
            }
        }
    }

    /// After the dwell: whether to fetch `uri` now (it's still wanted,
    /// nothing else is running, and the minute's budget isn't spent)
    pub fn may_start(&mut self, uri: &str, now: Instant) -> bool {
        while self.started.front().is_some_and(|at| now.saturating_duration_since(*at) >= Duration::from_secs(60)) {
            self.started.pop_front();
        }
        if self.wanted.as_deref() != Some(uri) || self.in_flight.is_some() || self.started.len() >= PER_MINUTE {
            return false;
        }
        self.in_flight = Some(uri.to_string());
        self.started.push_back(now);
        true
    }

    pub fn in_flight(&self) -> Option<&str> {
        self.in_flight.as_deref()
    }

    pub fn finished(&mut self) {
        self.in_flight = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use markify_core::Artist;

    fn page(uri: &str) -> Rc<ArtistPage> {
        Rc::new(ArtistPage { artist: Artist { uri: uri.into(), ..Default::default() }, ..Default::default() })
    }

    #[test]
    fn related_artists_are_asked_for_once_and_again_after_a_failure() {
        let mut r = Related::default();
        assert!(r.may_start("a"));
        assert!(!r.may_start("a"), "on its way");
        r.finished("a", None);
        assert!(r.get("a").is_none());
        assert!(r.may_start("a"), "it failed: asked again");
        r.finished("a", Some(vec![]));
        assert!(!r.may_start("a"), "none is an answer");
        // Another page opened meanwhile: both answers are kept
        assert!(r.may_start("b") && r.may_start("c"));
        r.finished("b", Some(vec![Artist::default()]));
        assert!(!r.may_start("c"), "c is still on its way");
        r.finished("c", Some(vec![]));
        assert_eq!(r.get("b").unwrap().len(), 1);
        for i in 0..CAP {
            r.finished(&format!("x{i}"), Some(vec![]));
        }
        assert!(r.get("a").is_none() && r.entries.len() == CAP);
    }

    #[test]
    fn pages_expire_and_stay_capped() {
        let t0 = Instant::now();
        let mut pages = ArtistPages::default();
        pages.put(page("a"), t0);
        assert!(pages.get("a", t0 + Duration::from_secs(60)).is_some());
        assert!(pages.get("b", t0).is_none());
        assert!(pages.get("a", t0 + TTL).is_none(), "expired");
        for i in 0..CAP + 5 {
            pages.put(page(&i.to_string()), t0);
        }
        assert!(pages.get("0", t0).is_none(), "the oldest went first");
        assert!(pages.get(&(CAP + 4).to_string(), t0).is_some());
        // Fetched again: one entry, the newer
        pages.put(page("x"), t0);
        pages.put(page("x"), t0 + Duration::from_secs(1));
        assert_eq!(pages.entries.iter().filter(|(_, p)| p.artist.uri == "x").count(), 1);
    }

    #[test]
    fn prefetch_needs_the_pointer_to_stay() {
        let t = Instant::now();
        let mut p = Prefetch::default();
        assert!(p.hover("a", true), "a dwell starts");
        assert!(!p.hover("a", true), "not twice for the same artist");
        p.hover("a", false);
        assert!(!p.may_start("a", t), "the pointer left before the dwell ended");
        // Leaving one name after entering the next (events in either order)
        p.hover("b", true);
        p.hover("a", false);
        assert!(p.may_start("b", t));
    }

    #[test]
    fn one_prefetch_at_a_time() {
        let t = Instant::now();
        let mut p = Prefetch::default();
        p.hover("a", true);
        assert!(p.may_start("a", t));
        assert_eq!(p.in_flight(), Some("a"));
        p.hover("b", true);
        assert!(!p.may_start("b", t), "a is still running");
        p.finished();
        assert!(p.may_start("b", t));
    }

    #[test]
    fn prefetches_are_capped_per_minute() {
        let t = Instant::now();
        let mut p = Prefetch::default();
        for i in 0..PER_MINUTE {
            let uri = i.to_string();
            p.hover(&uri, true);
            assert!(p.may_start(&uri, t));
            p.finished();
        }
        p.hover("late", true);
        assert!(!p.may_start("late", t + Duration::from_secs(30)), "the minute's budget is spent");
        assert!(p.may_start("late", t + Duration::from_secs(61)));
    }

    #[test]
    fn keyboard_focus_wants_artists_only() {
        let t = Instant::now();
        let mut p = Prefetch::default();
        assert!(p.focus(Some("a")));
        assert!(!p.focus(None));
        assert!(!p.may_start("a", t), "the cursor moved on to an album");
    }
}
