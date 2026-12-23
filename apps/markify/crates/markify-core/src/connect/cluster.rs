//! The cluster: every Spotify Connect device on the account, which one is
//! active, and what it plays, as Spotify pushes it (`connect.proto`'s
//! `Cluster`, inside a `ClusterUpdate` on the dealer, or as the answer to
//! the registration PUT).
//!
//! [`Cluster::parse_update`] and [`Cluster::parse`] turn the protobuf into
//! Markify's own model. Nothing here talks to the network.

use librespot_protocol::connect as pb;
use librespot_protocol::devices::DeviceType;
use librespot_protocol::player as pbp;
use protobuf::Message;
use std::collections::HashMap;

/// What kind of device, for its glyph
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Computer,
    Phone,
    Speaker,
    Tv,
    Car,
    Console,
}

impl DeviceKind {
    pub fn from_type(t: DeviceType) -> DeviceKind {
        use DeviceType::*;
        match t {
            COMPUTER | CHROMEBOOK => DeviceKind::Computer,
            SMARTPHONE | TABLET | SMARTWATCH => DeviceKind::Phone,
            TV | STB | CAST_VIDEO => DeviceKind::Tv,
            AUTOMOBILE | CAR_THING => DeviceKind::Car,
            GAME_CONSOLE => DeviceKind::Console,
            // Speakers, AVRs, dongles, cast audio, unknown
            _ => DeviceKind::Speaker,
        }
    }
}

/// One Connect device
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    /// 0.0..=1.0 (Connect volumes are 0..=65535)
    pub volume: f32,
    /// Hidden devices (observers like Markify's own controller, the web
    /// player before it plays) aren't offered in pickers
    pub hidden: bool,
    /// Can be a player at all (observers can't)
    pub can_play: bool,
    /// Takes `set_options` (shuffle and repeat in one command)
    pub set_options: bool,
    /// It says its volume can't be changed (`disable_volume`)
    pub fixed_volume: bool,
}

/// Who put a track in "next"
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Provider {
    /// Queued by hand ("Next in queue")
    Queue,
    /// The album, playlist or list playing
    #[default]
    Context,
    /// Spotify's autoplay, after the context ends
    Autoplay,
    Other(String),
}

impl Provider {
    pub fn parse(s: &str) -> Provider {
        match s {
            "queue" => Provider::Queue,
            "context" => Provider::Context,
            "autoplay" => Provider::Autoplay,
            other => Provider::Other(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Provider::Queue => "queue",
            Provider::Context => "context",
            Provider::Autoplay => "autoplay",
            Provider::Other(s) => s,
        }
    }
}

/// One entry of `next_tracks` / `prev_tracks`, or the current track.
/// Keeps what `set_queue` must send back unchanged (uid, metadata).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub uri: String,
    pub uid: String,
    pub provider: Provider,
    pub metadata: HashMap<String, String>,
}

impl Entry {
    pub fn from_pb(t: &pbp::ProvidedTrack) -> Entry {
        let mut provider = Provider::parse(&t.provider);
        // Older clients mark queued and autoplay entries in the metadata only
        if t.metadata.get("is_queued").is_some_and(|v| v == "true") && provider != Provider::Autoplay {
            provider = Provider::Queue;
        } else if t.metadata.get("autoplay.is_autoplay").is_some_and(|v| v == "true") {
            provider = Provider::Autoplay;
        }
        Entry { uri: t.uri.clone(), uid: t.uid.clone(), provider, metadata: t.metadata.clone() }
    }

    /// A song (or episode) to show; not a delimiter, page marker or hidden entry
    pub fn is_playable_item(&self) -> bool {
        let item = ["spotify:track:", "spotify:episode:", "spotify:local:"].iter().any(|p| self.uri.starts_with(p));
        item && self.metadata.get("hidden").is_none_or(|v| v != "true")
    }

    /// A display hint some clients put in the metadata (`title`)
    pub fn title(&self) -> Option<&str> {
        self.metadata.get("title").map(String::as_str).filter(|s| !s.is_empty())
    }
}

/// What can't be done right now (`Restrictions`: each non-empty reasons
/// list forbids its action)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restrictions {
    pub pausing: bool,
    pub resuming: bool,
    pub seeking: bool,
    pub skipping_next: bool,
    pub skipping_prev: bool,
    pub shuffle: bool,
    pub repeat_context: bool,
    pub repeat_track: bool,
    pub set_queue: bool,
    pub add_to_queue: bool,
    pub remote_control: bool,
}

impl Restrictions {
    fn from_pb(r: &pbp::Restrictions) -> Restrictions {
        Restrictions {
            pausing: !r.disallow_pausing_reasons.is_empty(),
            resuming: !r.disallow_resuming_reasons.is_empty(),
            seeking: !r.disallow_seeking_reasons.is_empty(),
            skipping_next: !r.disallow_skipping_next_reasons.is_empty(),
            skipping_prev: !r.disallow_skipping_prev_reasons.is_empty(),
            shuffle: !r.disallow_toggling_shuffle_reasons.is_empty(),
            repeat_context: !r.disallow_toggling_repeat_context_reasons.is_empty(),
            repeat_track: !r.disallow_toggling_repeat_track_reasons.is_empty(),
            set_queue: !r.disallow_set_queue_reasons.is_empty(),
            add_to_queue: !r.disallow_add_to_queue_reasons.is_empty(),
            remote_control: !r.disallow_remote_control_reasons.is_empty(),
        }
    }
}

/// The player state of the active session
#[derive(Clone, Debug, PartialEq)]
pub struct Playback {
    pub track: Entry,
    pub context_uri: Option<String>,
    pub playing: bool,
    pub paused: bool,
    pub buffering: bool,
    /// Position at [`Playback::timestamp_ms`] (server time, ms since the epoch)
    pub position_ms: i64,
    pub timestamp_ms: i64,
    pub duration_ms: i64,
    pub speed: f64,
    pub shuffle: bool,
    pub repeat_context: bool,
    pub repeat_track: bool,
    /// Everything in `next_tracks`, delimiters and hidden entries included,
    /// in order: `set_queue` sends it back whole
    pub next: Vec<Entry>,
    pub prev: Vec<Entry>,
    pub queue_revision: String,
    pub session_id: String,
    pub restrictions: Restrictions,
}

impl Playback {
    /// Playing and not paused (Spotify sets both flags: `is_playing` stays
    /// true while paused)
    pub fn is_running(&self) -> bool {
        self.playing && !self.paused
    }

    /// The position at server time `now_ms`, run forward while playing
    pub fn position_at(&self, now_ms: i64) -> u32 {
        let mut ms = self.position_ms;
        if self.is_running() && now_ms > self.timestamp_ms && self.timestamp_ms > 0 {
            let speed = if self.speed > 0. { self.speed } else { 1. };
            ms += ((now_ms - self.timestamp_ms) as f64 * speed) as i64;
        }
        if self.duration_ms > 0 {
            ms = ms.min(self.duration_ms);
        }
        ms.clamp(0, u32::MAX as i64) as u32
    }
}

/// The whole account, as of one push
#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    /// Empty: nothing is active (nothing plays anywhere)
    pub active_device_id: Option<String>,
    /// Visible and hidden devices, by name
    pub devices: Vec<Device>,
    /// None when the cluster has no track at all
    pub playback: Option<Playback>,
    /// When the server sent it (ms since the epoch; 0 if it didn't say)
    pub server_ms: i64,
    /// Which devices changed, for logs (`ClusterUpdate.devices_that_changed`)
    pub changed: Vec<String>,
}

impl Cluster {
    /// A `ClusterUpdate` pushed on `hm://connect-state/v1/cluster` (the
    /// dealer has already undone base64 and gzip)
    pub fn parse_update(bytes: &[u8]) -> anyhow::Result<Cluster> {
        let update = pb::ClusterUpdate::parse_from_bytes(bytes)?;
        let mut c = Cluster::from_pb(update.cluster.as_ref().unwrap_or(pb::Cluster::default_instance()));
        c.changed = update.devices_that_changed.clone();
        Ok(c)
    }

    /// A bare `Cluster` (the answer to the registration PUT)
    pub fn parse(bytes: &[u8]) -> anyhow::Result<Cluster> {
        Ok(Cluster::from_pb(&pb::Cluster::parse_from_bytes(bytes)?))
    }

    pub fn from_pb(c: &pb::Cluster) -> Cluster {
        let mut devices: Vec<Device> = c
            .device
            .iter()
            .map(|(key, d)| {
                let caps = d.capabilities.as_ref();
                Device {
                    id: if d.device_id.is_empty() { key.clone() } else { d.device_id.clone() },
                    name: d.name.clone(),
                    kind: DeviceKind::from_type(d.device_type.enum_value_or(DeviceType::UNKNOWN)),
                    volume: (d.volume.min(65_535) as f32 / 65_535.).clamp(0., 1.),
                    hidden: caps.is_some_and(|c| c.hidden),
                    can_play: caps.is_none_or(|c| c.can_be_player) && d.can_play,
                    set_options: caps.is_some_and(|c| c.supports_set_options_command),
                    fixed_volume: caps.is_some_and(|c| c.disable_volume),
                }
            })
            .collect();
        devices.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        let playback = c.player_state.as_ref().and_then(|p| {
            let track = p.track.as_ref().filter(|t| !t.uri.is_empty())?;
            let options = p.options.as_ref();
            Some(Playback {
                track: Entry::from_pb(track),
                context_uri: Some(p.context_uri.clone()).filter(|u| !u.is_empty()),
                playing: p.is_playing,
                paused: p.is_paused,
                buffering: p.is_buffering,
                position_ms: if p.position_as_of_timestamp != 0 { p.position_as_of_timestamp } else { p.position },
                timestamp_ms: p.timestamp,
                duration_ms: p.duration,
                speed: p.playback_speed,
                shuffle: options.is_some_and(|o| o.shuffling_context),
                repeat_context: options.is_some_and(|o| o.repeating_context),
                repeat_track: options.is_some_and(|o| o.repeating_track),
                next: p.next_tracks.iter().map(Entry::from_pb).collect(),
                prev: p.prev_tracks.iter().map(Entry::from_pb).collect(),
                queue_revision: p.queue_revision.clone(),
                session_id: p.session_id.clone(),
                restrictions: p.restrictions.as_ref().map(Restrictions::from_pb).unwrap_or_default(),
            })
        });
        Cluster {
            active_device_id: Some(c.active_device_id.clone()).filter(|s| !s.is_empty()),
            devices,
            playback,
            server_ms: c.server_timestamp_ms,
            changed: Vec::new(),
        }
    }

    pub fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    /// The device playing (or paused) now, if any
    pub fn active(&self) -> Option<&Device> {
        self.device(self.active_device_id.as_deref()?)
    }

    /// The playback, while some device is active. Spotify keeps the last
    /// session's state after everything stops; that isn't "playing".
    pub fn active_playback(&self) -> Option<&Playback> {
        self.active_device_id.as_ref().and(self.playback.as_ref())
    }

    /// Devices worth offering in a picker: visible ones that can play
    pub fn pickable(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|d| !d.hidden && d.can_play)
    }
}

/// Liked Songs has two spellings: Markify's `spotify:collection:tracks`,
/// and `spotify:user:<name>:collection` in Spotify's own clients
pub fn same_context(a: &str, b: &str) -> bool {
    fn norm(u: &str) -> &str {
        if u == "spotify:collection:tracks" || (u.starts_with("spotify:user:") && u.ends_with(":collection")) {
            "spotify:collection:tracks"
        } else {
            u
        }
    }
    norm(a) == norm(b)
}

/// A context URI for the log: Liked Songs' `spotify:user:<name>:collection`
/// names the account, so the name is left out (`spotify:user:…:collection`)
pub fn loggable(uri: &str) -> String {
    match uri.strip_prefix("spotify:user:").and_then(|rest| rest.strip_suffix(":collection")) {
        Some(_) => "spotify:user:…:collection".into(),
        None => uri.to_string(),
    }
}

/// The context as Markify spells it
pub fn markify_context(uri: &str) -> String {
    if same_context(uri, "spotify:collection:tracks") {
        "spotify:collection:tracks".into()
    } else {
        uri.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::fake;

    #[test]
    fn a_cluster_update_reads_whole() {
        let bytes = fake::update_bytes(&fake::sample_cluster());
        let c = Cluster::parse_update(&bytes).unwrap();
        assert_eq!(c.active_device_id.as_deref(), Some(fake::PHONE_ID));
        assert_eq!(c.changed, [fake::PHONE_ID]);
        let names: Vec<_> = c.devices.iter().map(|d| (d.name.as_str(), d.kind, d.hidden)).collect();
        assert_eq!(
            names,
            [
                ("Kitchen", DeviceKind::Speaker, false),
                ("Markify", DeviceKind::Computer, false),
                ("Markify controller", DeviceKind::Computer, true),
                ("Pixel 9", DeviceKind::Phone, false),
            ]
        );
        assert_eq!(c.active().unwrap().name, "Pixel 9");
        assert!((c.device(fake::PHONE_ID).unwrap().volume - 0.5).abs() < 0.01);
        assert_eq!(c.pickable().count(), 3, "the hidden observer isn't offered");
        let p = c.active_playback().unwrap();
        assert_eq!(p.track.uri, "spotify:track:a2");
        assert_eq!(p.context_uri.as_deref(), Some("spotify:album:a"));
        assert!(p.is_running());
        assert!(p.shuffle && !p.repeat_context && p.repeat_track);
        assert_eq!(p.queue_revision, "rev-1");
        // Queued first, then the album, the delimiter, then autoplay
        let next: Vec<_> = p.next.iter().map(|e| (e.uri.as_str(), e.provider.clone(), e.is_playable_item())).collect();
        assert_eq!(
            next,
            [
                ("spotify:track:q1", Provider::Queue, true),
                ("spotify:track:a3", Provider::Context, true),
                ("spotify:track:a4", Provider::Context, true),
                ("spotify:delimiter", Provider::Context, false),
                ("spotify:track:x1", Provider::Autoplay, true),
            ]
        );
        assert_eq!(p.prev.len(), 1);
        assert!(p.restrictions.skipping_prev, "the sample can't skip back");
        assert!(!p.restrictions.set_queue);
    }

    #[test]
    fn the_position_runs_forward_from_the_servers_timestamp() {
        let c = Cluster::parse_update(&fake::update_bytes(&fake::sample_cluster())).unwrap();
        let p = c.playback.unwrap();
        assert_eq!(p.position_at(p.timestamp_ms), 60_000);
        assert_eq!(p.position_at(p.timestamp_ms + 2_500), 62_500);
        assert_eq!(p.position_at(p.timestamp_ms + 10_000_000), 200_000, "never past the end");
        let paused = Playback { paused: true, ..p.clone() };
        assert_eq!(paused.position_at(p.timestamp_ms + 2_500), 60_000);
    }

    #[test]
    fn nothing_active_is_nothing_playing() {
        let mut pbc = fake::sample_cluster();
        pbc.active_device_id.clear();
        let c = Cluster::parse(&pbc.write_to_bytes().unwrap()).unwrap();
        assert!(c.active().is_none());
        assert!(c.active_playback().is_none());
        assert!(c.playback.is_some(), "the last session's state is still there");
        assert!(Cluster::parse(&[]).unwrap().playback.is_none());
    }

    #[test]
    fn queued_and_autoplay_marks_in_the_metadata_count_too() {
        let mut t = pbp::ProvidedTrack { uri: "spotify:track:z".into(), provider: "context".into(), ..Default::default() };
        t.metadata.insert("is_queued".into(), "true".into());
        assert_eq!(Entry::from_pb(&t).provider, Provider::Queue);
        let mut t = pbp::ProvidedTrack { uri: "spotify:track:z".into(), ..Default::default() };
        t.metadata.insert("autoplay.is_autoplay".into(), "true".into());
        assert_eq!(Entry::from_pb(&t).provider, Provider::Autoplay);
        let mut hidden = pbp::ProvidedTrack { uri: "spotify:track:z".into(), ..Default::default() };
        hidden.metadata.insert("hidden".into(), "true".into());
        assert!(!Entry::from_pb(&hidden).is_playable_item());
    }

    #[test]
    fn liked_songs_has_two_spellings() {
        assert!(same_context("spotify:collection:tracks", "spotify:user:someone:collection"));
        assert!(!same_context("spotify:album:a", "spotify:collection:tracks"));
        assert_eq!(markify_context("spotify:user:x:collection"), "spotify:collection:tracks");
    }
}
