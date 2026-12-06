//! What the account is playing on another device: `GET /me/player`.
//!
//! Spotify's desktop app shows a song that plays on the owner's phone or
//! speaker in its bar, with "Playing on Kitchen". Markify's engine (Soloist)
//! only reports its own playback, so the account's playback comes from the
//! Web API's player state, read-only.
//!
//! Three things live here, none of them touching the network:
//! - the response shape ([`PlaybackState`]) and [`parse_player`], which reads
//!   a 204 (nothing playing anywhere) as `None`;
//! - [`Remote`]: the state worth showing, or nothing when it's Markify's
//!   own device (its own state is better and arrives sooner), with the
//!   position run forward between polls;
//! - [`Poller`]: when to ask next. Every 5 s while the window has focus,
//!   once a minute in the background for ten minutes and then not at all,
//!   never while Markify itself plays, and backing off on errors and 429s
//!   (at least `Retry-After`).

use crate::api::{Context, Track};
use crate::source::{SourceError, SourceResult, WebApi, WebApiSource};
use serde::{Deserialize, Deserializer, Serialize};
use std::time::{Duration, Instant};

fn nd<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// `device` in `/me/player`
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    /// "Computer", "Smartphone", "Speaker", "TV", …
    #[serde(rename = "type", default, deserialize_with = "nd")]
    pub kind: String,
    /// Missing reads as active: `/me/player` describes the active device
    #[serde(default)]
    pub is_active: Option<bool>,
    #[serde(default, deserialize_with = "nd")]
    pub is_private_session: bool,
    #[serde(default, deserialize_with = "nd")]
    pub is_restricted: bool,
    #[serde(default)]
    pub volume_percent: Option<u32>,
}

/// `GET /me/player`
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybackState {
    #[serde(default)]
    pub device: Option<Device>,
    #[serde(default, deserialize_with = "nd")]
    pub is_playing: bool,
    #[serde(default)]
    pub progress_ms: Option<u64>,
    /// Server time of the last state change (not of this answer)
    #[serde(default, deserialize_with = "nd")]
    pub timestamp: i64,
    #[serde(default, deserialize_with = "nd")]
    pub shuffle_state: bool,
    /// "off", "context" or "track"
    #[serde(default, deserialize_with = "nd")]
    pub repeat_state: String,
    #[serde(default)]
    pub context: Option<Context>,
    /// "track", "episode", "ad", "unknown"
    #[serde(default, deserialize_with = "nd")]
    pub currently_playing_type: String,
    /// A track, or an episode (which comes through with `type: "episode"`)
    #[serde(default)]
    pub item: Option<Track>,
}

/// A `/me/player` body: an empty one (the 204 Spotify sends when nothing
/// plays on any device) is `None`
pub fn parse_player(body: &[u8]) -> SourceResult<Option<PlaybackState>> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(body).map(Some).map_err(|e| SourceError::Parse(format!("/me/player: {e}")))
}

/// The path asked for: music only, so episodes come back as `item: null`
/// rather than in a shape Markify doesn't draw
pub const PLAYER_PATH: &str = "/me/player?additional_types=track&market=from_token";

impl<A: WebApi> WebApiSource<A> {
    /// `GET /me/player`: what the account plays, on which device. `None`
    /// when nothing plays anywhere (204). Read-only.
    pub fn player(&self) -> SourceResult<Option<PlaybackState>> {
        parse_player(&self.0.get(PLAYER_PATH)?)
    }
}

/// What kind of device it is, for its glyph
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Computer,
    Phone,
    Speaker,
    Tv,
    Car,
    Console,
}

impl DeviceKind {
    pub fn from_type(kind: &str) -> DeviceKind {
        match kind.to_ascii_lowercase().as_str() {
            "computer" => DeviceKind::Computer,
            "smartphone" | "tablet" => DeviceKind::Phone,
            "tv" | "castvideo" | "stb" => DeviceKind::Tv,
            "automobile" => DeviceKind::Car,
            "gameconsole" => DeviceKind::Console,
            // Speaker, CastAudio, AVR, AudioDongle, Unknown, …
            _ => DeviceKind::Speaker,
        }
    }
}

/// Another device's playback, as worth showing
#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub device_name: String,
    pub device_kind: DeviceKind,
    pub track: Track,
    pub playing: bool,
    /// The position when the answer arrived (`fetched_at`)
    pub progress_ms: u64,
    pub fetched_at: Instant,
    pub shuffle: bool,
    /// "off", "context" or "track"
    pub repeat: String,
    pub context_uri: Option<String>,
}

impl Remote {
    /// What to show from an answer that arrived at `at`. Nothing when
    /// nothing plays, when it's `own_device` (Markify's own engine: its own
    /// reports win), when the device isn't the active one, or when it's not
    /// a song (episodes, ads).
    pub fn from_state(state: Option<PlaybackState>, own_device: &str, at: Instant) -> Option<Remote> {
        let state = state?;
        let device = state.device?;
        if device.name == own_device || device.is_active == Some(false) {
            return None;
        }
        let track = state.item.filter(Track::is_music)?;
        if !matches!(state.currently_playing_type.as_str(), "" | "track") {
            return None;
        }
        Some(Remote {
            device_kind: DeviceKind::from_type(&device.kind),
            device_name: if device.name.trim().is_empty() { "another device".into() } else { device.name },
            progress_ms: state.progress_ms.unwrap_or(0).min(track.duration_ms),
            track,
            playing: state.is_playing,
            fetched_at: at,
            shuffle: state.shuffle_state,
            repeat: state.repeat_state,
            context_uri: state.context.map(|c| c.uri).filter(|u| !u.is_empty()),
        })
    }

    /// The position at `now`: run forward from the answer while playing,
    /// and never past the end of the song
    pub fn position_at(&self, now: Instant) -> u64 {
        let ran = if self.playing { now.saturating_duration_since(self.fetched_at).as_millis() as u64 } else { 0 };
        self.progress_ms.saturating_add(ran).min(self.track.duration_ms)
    }

    /// How long until the song ends there (playing only): the next song is
    /// worth asking about then rather than at the next tick
    pub fn ends_in(&self, now: Instant) -> Option<Duration> {
        self.playing.then(|| Duration::from_millis(self.track.duration_ms.saturating_sub(self.position_at(now))))
    }
}

/// How often to ask, while the window has focus
pub const FOCUSED_EVERY: Duration = Duration::from_secs(5);
/// …and while it's in the background
pub const BACKGROUND_EVERY: Duration = Duration::from_secs(60);
/// The background stops asking after this long (a window left behind
/// others, or hidden, all evening)
pub const BACKGROUND_FOR: Duration = Duration::from_secs(10 * 60);
/// Errors back off from `FOCUSED_EVERY`, doubling, to at most this
pub const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// What the poller needs to know about the app
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conditions {
    /// Markify itself is playing (or loading) a song: it's the active
    /// device, and its own state is what shows
    pub local_active: bool,
    /// The window has focus
    pub focused: bool,
}

/// How a poll went
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// An answer; for a song playing elsewhere, how long until it ends
    Answer { ends_in: Option<Duration> },
    Failed(SourceError),
}

/// When to ask `/me/player` next. Pure: the caller ticks it with the time.
#[derive(Clone, Debug, Default)]
pub struct Poller {
    /// Not before then (`None`: as soon as the conditions allow)
    next_at: Option<Instant>,
    /// Errors in a row
    failures: u32,
    in_flight: bool,
    /// When the window lost focus (while it doesn't have it)
    blurred_at: Option<Instant>,
    /// The answer can't change by asking again (403: the token may not read
    /// playback state): stop for this run
    off: bool,
}

impl Poller {
    pub fn new() -> Poller {
        Poller::default()
    }

    /// Whether to ask now
    pub fn due(&self, now: Instant, c: Conditions) -> bool {
        if self.off || self.in_flight || c.local_active {
            return false;
        }
        if !c.focused && self.blurred_at.is_some_and(|b| now.saturating_duration_since(b) >= BACKGROUND_FOR) {
            return false;
        }
        self.next_at.is_none_or(|t| now >= t)
    }

    /// A poll went out
    pub fn started(&mut self) {
        self.in_flight = true;
    }

    /// Its answer (or failure) came back at `now`
    pub fn finished(&mut self, now: Instant, outcome: &Outcome, c: Conditions) {
        self.in_flight = false;
        let every = if c.focused { FOCUSED_EVERY } else { BACKGROUND_EVERY };
        let wait = match outcome {
            Outcome::Answer { ends_in } => {
                self.failures = 0;
                match ends_in {
                    // A second after the song ends there, to catch the next one
                    Some(left) => every.min(*left + Duration::from_secs(1)).max(Duration::from_secs(1)),
                    None => every,
                }
            }
            Outcome::Failed(e) => {
                if matches!(e, SourceError::Forbidden | SourceError::Unsupported) {
                    self.off = true;
                }
                self.failures = self.failures.saturating_add(1);
                let backoff = FOCUSED_EVERY.saturating_mul(1 << self.failures.min(8)).min(MAX_BACKOFF).max(every);
                match e {
                    SourceError::RateLimited { retry_after } => backoff.max(*retry_after),
                    _ => backoff,
                }
            }
        };
        self.next_at = Some(now + wait);
    }

    /// The window gained or lost focus. Gaining it asks right away (unless
    /// Spotify asked to wait, or errors are backing off).
    pub fn focus(&mut self, now: Instant, focused: bool) {
        if focused {
            self.blurred_at = None;
            if self.failures == 0 {
                self.next_at = Some(now);
            }
        } else if self.blurred_at.is_none() {
            self.blurred_at = Some(now);
        }
    }

    /// Markify stopped playing (playback moved away, or it was paused):
    /// worth asking soon who plays now
    pub fn local_stopped(&mut self, now: Instant) {
        if self.failures == 0 {
            let soon = now + Duration::from_secs(1);
            self.next_at = Some(self.next_at.map_or(soon, |t| t.min(soon)));
        }
    }

    /// Asking was turned off for this run (a 403)
    pub fn is_off(&self) -> bool {
        self.off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYING: &str = include_str!("../tests/fixtures/me_player.json");
    const OURS: &str = include_str!("../tests/fixtures/me_player_markify.json");
    const EPISODE: &str = include_str!("../tests/fixtures/me_player_episode.json");

    fn focused() -> Conditions {
        Conditions { local_active: false, focused: true }
    }

    #[test]
    fn reads_another_devices_playback() {
        let s = parse_player(PLAYING.as_bytes()).unwrap().unwrap();
        let d = s.device.as_ref().unwrap();
        assert_eq!((d.name.as_str(), d.kind.as_str(), d.is_active, d.volume_percent), ("Pixel 9", "Smartphone", Some(true), Some(64)));
        assert!(s.is_playing && s.shuffle_state);
        assert_eq!((s.progress_ms, s.repeat_state.as_str()), (Some(83_412), "context"));
        let t = s.item.as_ref().unwrap();
        assert_eq!((t.name.as_str(), t.duration_ms, t.artists.len()), ("The Funeral", 330_506, 2));
        assert_eq!(t.album.as_ref().unwrap().images.len(), 3);

        let at = Instant::now();
        let r = Remote::from_state(Some(s), "Markify", at).unwrap();
        assert_eq!((r.device_name.as_str(), r.device_kind), ("Pixel 9", DeviceKind::Phone));
        assert_eq!(r.context_uri.as_deref(), Some("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"));
        assert_eq!((r.progress_ms, r.playing, r.repeat.as_str()), (83_412, true, "context"));
    }

    #[test]
    fn nothing_playing_anywhere_is_none() {
        assert_eq!(parse_player(b"").unwrap(), None);
        assert_eq!(parse_player(b" \n").unwrap(), None);
        assert_eq!(Remote::from_state(None, "Markify", Instant::now()), None);
        assert!(matches!(parse_player(b"<html>"), Err(SourceError::Parse(_))));
    }

    #[test]
    fn markifys_own_device_is_ignored() {
        let s = parse_player(OURS.as_bytes()).unwrap();
        assert_eq!(s.as_ref().unwrap().device.as_ref().unwrap().name, "Markify");
        assert_eq!(Remote::from_state(s, "Markify", Instant::now()), None);
    }

    #[test]
    fn an_inactive_device_or_an_episode_is_not_shown() {
        let mut s = parse_player(PLAYING.as_bytes()).unwrap().unwrap();
        s.device.as_mut().unwrap().is_active = Some(false);
        assert_eq!(Remote::from_state(Some(s), "Markify", Instant::now()), None);
        let e = parse_player(EPISODE.as_bytes()).unwrap();
        assert_eq!(e.as_ref().unwrap().currently_playing_type, "episode");
        assert_eq!(Remote::from_state(e, "Markify", Instant::now()), None);
    }

    #[test]
    fn device_kinds() {
        for (t, k) in [
            ("Computer", DeviceKind::Computer),
            ("Smartphone", DeviceKind::Phone),
            ("Tablet", DeviceKind::Phone),
            ("Speaker", DeviceKind::Speaker),
            ("CastAudio", DeviceKind::Speaker),
            ("TV", DeviceKind::Tv),
            ("Automobile", DeviceKind::Car),
            ("GameConsole", DeviceKind::Console),
            ("Something new", DeviceKind::Speaker),
        ] {
            assert_eq!(DeviceKind::from_type(t), k, "{t}");
        }
    }

    #[test]
    fn the_position_runs_forward_while_playing_and_stops_at_the_end() {
        let at = Instant::now();
        let mut r = Remote::from_state(parse_player(PLAYING.as_bytes()).unwrap(), "Markify", at).unwrap();
        assert_eq!(r.position_at(at), 83_412);
        assert_eq!(r.position_at(at + Duration::from_millis(2_500)), 85_912);
        assert_eq!(r.position_at(at + Duration::from_secs(3_600)), 330_506);
        assert_eq!(r.ends_in(at), Some(Duration::from_millis(330_506 - 83_412)));
        // A clock that went backwards doesn't rewind it
        assert_eq!(r.position_at(at - Duration::from_millis(1)), 83_412);
        r.playing = false;
        assert_eq!(r.position_at(at + Duration::from_secs(10)), 83_412);
        assert_eq!(r.ends_in(at), None);
    }

    #[test]
    fn polls_every_few_seconds_with_focus_and_rarely_without() {
        let t0 = Instant::now();
        let mut p = Poller::new();
        assert!(p.due(t0, focused()));
        p.started();
        assert!(!p.due(t0, focused()), "one at a time");
        p.finished(t0, &Outcome::Answer { ends_in: None }, focused());
        assert!(!p.due(t0 + Duration::from_secs(4), focused()));
        assert!(p.due(t0 + FOCUSED_EVERY, focused()));

        let bg = Conditions { local_active: false, focused: false };
        p.focus(t0, false);
        p.finished(t0, &Outcome::Answer { ends_in: None }, bg);
        assert!(!p.due(t0 + Duration::from_secs(30), bg));
        assert!(p.due(t0 + BACKGROUND_EVERY, bg));
        // Left in the background: it stops
        assert!(!p.due(t0 + BACKGROUND_FOR, bg));
        // Focus brings it back at once
        p.focus(t0 + BACKGROUND_FOR, true);
        assert!(p.due(t0 + BACKGROUND_FOR, focused()));
    }

    #[test]
    fn never_while_markify_plays() {
        let t0 = Instant::now();
        let p = Poller::new();
        assert!(!p.due(t0, Conditions { local_active: true, focused: true }));
    }

    #[test]
    fn asks_soon_after_a_song_ends_there_or_markify_stops() {
        let t0 = Instant::now();
        let mut p = Poller::new();
        p.started();
        p.finished(t0, &Outcome::Answer { ends_in: Some(Duration::from_millis(1_500)) }, focused());
        assert!(!p.due(t0 + Duration::from_millis(2_400), focused()));
        assert!(p.due(t0 + Duration::from_millis(2_500), focused()));

        let mut p = Poller::new();
        p.finished(t0, &Outcome::Answer { ends_in: None }, Conditions { local_active: false, focused: false });
        p.local_stopped(t0);
        assert!(p.due(t0 + Duration::from_secs(1), focused()));
    }

    #[test]
    fn backs_off_on_errors_and_honours_retry_after() {
        let t0 = Instant::now();
        let mut p = Poller::new();
        let limited = Outcome::Failed(SourceError::RateLimited { retry_after: Duration::from_secs(59) });
        p.finished(t0, &limited, focused());
        assert!(!p.due(t0 + Duration::from_secs(58), focused()));
        // Focus doesn't jump the queue while Spotify asked to wait
        p.focus(t0 + Duration::from_secs(1), true);
        assert!(!p.due(t0 + Duration::from_secs(2), focused()));
        assert!(p.due(t0 + Duration::from_secs(59), focused()));

        // Errors in a row double, up to the cap
        let mut p = Poller::new();
        let net = Outcome::Failed(SourceError::Network("down".into()));
        let mut waits = Vec::new();
        for _ in 0..10 {
            p.finished(t0, &net, focused());
            let mut s = 0;
            while !p.due(t0 + Duration::from_secs(s), focused()) {
                s += 1;
            }
            waits.push(s);
        }
        assert_eq!(&waits[..4], &[10, 20, 40, 80]);
        assert_eq!(*waits.last().unwrap(), MAX_BACKOFF.as_secs());
        // An answer resets it
        p.finished(t0, &Outcome::Answer { ends_in: None }, focused());
        assert!(p.due(t0 + FOCUSED_EVERY, focused()));
    }

    #[test]
    fn a_403_stops_asking_for_this_run() {
        let t0 = Instant::now();
        let mut p = Poller::new();
        p.finished(t0, &Outcome::Failed(SourceError::Forbidden), focused());
        p.focus(t0, true);
        assert!(p.is_off());
        assert!(!p.due(t0 + Duration::from_secs(3_600), focused()));
    }

    #[test]
    fn the_source_reads_the_player_path() {
        struct One(&'static str);
        impl WebApi for One {
            fn get(&self, path: &str) -> SourceResult<Vec<u8>> {
                assert_eq!(path, PLAYER_PATH);
                Ok(self.0.as_bytes().to_vec())
            }
        }
        assert!(WebApiSource(One(PLAYING)).player().unwrap().is_some());
        assert_eq!(WebApiSource(One("")).player().unwrap(), None);
    }
}
