//! A pretend Spotify for tests and fixture runs: a [`Link`] that keeps a
//! cluster of its own, acts on commands the way a Connect device would
//! (following librespot-connect's handling in `spirc.rs` and
//! `state/tracks.rs`), and pushes `ClusterUpdate`s built from the protos.
//! It records every request, so tests can check exactly what was sent.
//! Nothing leaves the process.

use super::cluster::{Entry, Provider};
use super::link::{Channel, Link, Push, Refused};
use crate::soloist::SpeakerName;
use anyhow::{anyhow, Result};
use librespot_protocol::connect as pb;
use librespot_protocol::devices::DeviceType;
use librespot_protocol::player as pbp;
use protobuf::{EnumOrUnknown, Message, MessageField};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

pub const PHONE_ID: &str = "phone0000000000000000000000000000000pixel";
pub const SOLOIST_ID: &str = "soloist00000000000000000000000000markify";
/// What this Mac's speaker is called on it
pub const SPEAKER_NAME: &str = "Sam’s MacBook Markify";
pub const KITCHEN_ID: &str = "speaker00000000000000000000000000kitchen";

/// One request the fake received
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Register { connection_id: String, device_id: String, body: Vec<u8> },
    Command { from: String, to: String, body: Value },
    Transfer { from: String, to: String, body: Value },
    /// Sent `at` that moment
    Volume { from: String, to: String, volume: u16, at: std::time::Instant },
    Unregister { device_id: String },
}

impl Request {
    /// A command's endpoint (`"play"`, `"set_queue"`), if it is one
    pub fn endpoint(&self) -> Option<&str> {
        match self {
            Request::Command { body, .. } => body["command"]["endpoint"].as_str(),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct FakeDevice {
    id: String,
    name: String,
    kind: DeviceType,
    volume: u32,
    hidden: bool,
    can_play: bool,
    /// Its volume can't be changed, and it says so
    fixed_volume: bool,
}

#[derive(Clone, Default)]
struct Play {
    context_uri: String,
    current: Entry,
    next: Vec<Entry>,
    prev: Vec<Entry>,
    /// Position at `at_ms`
    position_ms: i64,
    at_ms: i64,
    playing: bool,
    shuffle: bool,
    repeat_context: bool,
    repeat_track: bool,
    revision: u64,
}

struct World {
    devices: Vec<FakeDevice>,
    active: Option<String>,
    play: Option<Play>,
    /// Context URI → its songs
    contexts: HashMap<String, Vec<String>>,
    durations: HashMap<String, i64>,
    autoplay: Vec<String>,
    subscribers: Vec<Sender<Push>>,
    requests: Vec<Request>,
    connections: u32,
    queued: u32,
    /// Fixed server time (ms), so positions don't move; None: the clock
    frozen_ms: Option<i64>,
    /// Commands answer with this error (tests)
    refuse: Option<String>,
    /// What the cluster says about an item, by URI (an episode's title)
    meta: HashMap<String, HashMap<String, String>>,
    /// The dealer can't be reached: channels don't open
    unreachable: bool,
    /// Contexts Spotify reports under another name once played (Liked
    /// Songs, played as the account's collection, shows as a playlist)
    renamed: HashMap<String, String>,
    /// Volume requests answer with this status (None: they work; 0: no answer)
    refuse_volume: Option<u16>,
    /// A volume request answers after this long
    volume_takes: std::time::Duration,
    /// A volume Spotify took shows in the cluster only when
    /// [`FakeSpotify::show_volumes`] says so
    volumes_lag: bool,
}

/// The pretend Spotify. Cheap to clone; clones share one world.
#[derive(Clone)]
pub struct FakeSpotify {
    world: Arc<Mutex<World>>,
}

impl Default for FakeSpotify {
    fn default() -> Self {
        FakeSpotify::new()
    }
}

impl FakeSpotify {
    /// An account with Markify's Soloist, a phone and a kitchen speaker,
    /// nothing playing
    pub fn new() -> FakeSpotify {
        let device = |id: &str, name: &str, kind, volume| FakeDevice {
            id: id.into(),
            name: name.into(),
            kind,
            volume,
            hidden: false,
            can_play: true,
            fixed_volume: false,
        };
        FakeSpotify {
            world: Arc::new(Mutex::new(World {
                devices: vec![
                    device(SOLOIST_ID, SPEAKER_NAME, DeviceType::COMPUTER, 0),
                    device(PHONE_ID, "Pixel 9", DeviceType::SMARTPHONE, 32_768),
                    device(KITCHEN_ID, "Kitchen", DeviceType::SPEAKER, 20_000),
                ],
                active: None,
                play: None,
                contexts: HashMap::new(),
                durations: HashMap::new(),
                autoplay: Vec::new(),
                subscribers: Vec::new(),
                requests: Vec::new(),
                connections: 0,
                queued: 0,
                frozen_ms: None,
                refuse: None,
                meta: HashMap::new(),
                unreachable: false,
                renamed: HashMap::new(),
                refuse_volume: None,
                volume_takes: std::time::Duration::ZERO,
                volumes_lag: false,
            })),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        f(&mut self.world.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// A context's songs, for `play` and the phone
    pub fn add_context(&self, uri: &str, tracks: Vec<String>) {
        self.with(|w| w.contexts.insert(uri.to_string(), tracks));
    }

    /// `uri`, once playing, shows in the cluster as `shown` (as Spotify
    /// shows Liked Songs under a playlist URI of its own)
    pub fn rename_context(&self, uri: &str, shown: &str) {
        self.with(|w| w.renamed.insert(uri.to_string(), shown.to_string()));
    }

    pub fn set_duration(&self, uri: &str, ms: i64) {
        self.with(|w| w.durations.insert(uri.to_string(), ms));
    }

    /// What the cluster says about `uri` in its metadata (`title`,
    /// `album_title`: how Spotify names an episode and its show)
    pub fn describe(&self, uri: &str, meta: &[(&str, &str)]) {
        self.with(|w| w.meta.insert(uri.to_string(), meta.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
    }

    /// Another device on the account (a second "Markify", Soloist under
    /// another id)
    pub fn add_device(&self, id: &str, name: &str) {
        self.with(|w| {
            w.devices.push(FakeDevice { id: id.into(), name: name.into(), kind: DeviceType::COMPUTER, volume: 0, hidden: false, can_play: true, fixed_volume: false });
            w.push(id);
        });
    }

    pub fn remove_device(&self, id: &str) {
        self.with(|w| {
            w.devices.retain(|d| d.id != id);
            w.push(id);
        });
    }

    /// What autoplay adds after a context
    pub fn set_autoplay(&self, tracks: Vec<String>) {
        self.with(|w| w.autoplay = tracks);
    }

    /// Hold the server clock still (deterministic positions)
    pub fn freeze_clock(&self, ms: i64) {
        self.with(|w| w.frozen_ms = Some(ms));
    }

    /// The clock runs again
    pub fn thaw_clock(&self) {
        self.with(|w| w.frozen_ms = None);
    }

    /// Songs end and the next one starts by itself, as on a real device,
    /// for as long as the fake lives
    pub fn play_through(&self) {
        let world = Arc::downgrade(&self.world);
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let Some(world) = world.upgrade() else { return };
            let mut w = world.lock().unwrap_or_else(|e| e.into_inner());
            let over = w.play.as_ref().is_some_and(|p| p.playing && w.position(p) >= w.duration(&p.current.uri));
            if over {
                w.skip_next(None);
                let id = w.active.clone().unwrap_or_default();
                w.push(&id);
            }
        });
    }

    /// Commands fail with `why` until called with None
    pub fn refuse_commands(&self, why: Option<&str>) {
        self.with(|w| w.refuse = why.map(str::to_string));
    }

    /// Volume requests answer with this HTTP status until called with None
    /// (0: the network fails)
    pub fn refuse_volume(&self, status: Option<u16>) {
        self.with(|w| w.refuse_volume = status);
    }

    /// Volume requests take this long to answer
    pub fn volume_takes(&self, d: std::time::Duration) {
        self.with(|w| w.volume_takes = d);
    }

    /// A volume that was taken doesn't show in the cluster, until
    /// [`FakeSpotify::show_volumes`]
    pub fn hold_volumes(&self) {
        self.with(|w| w.volumes_lag = true);
    }

    /// The cluster says what the devices' volumes are now
    pub fn show_volumes(&self) {
        self.with(|w| {
            w.volumes_lag = false;
            let id = w.active.clone().unwrap_or_default();
            w.push(&id);
        });
    }

    /// Someone turns device `id` to `volume` on the device itself
    pub fn turn(&self, id: &str, volume: u16) {
        self.with(|w| {
            if let Some(d) = w.devices.iter_mut().find(|d| d.id == id) {
                d.volume = volume.into();
            }
            w.push(id);
        });
    }

    /// Device `id` says its volume can't be changed
    pub fn fix_volume(&self, id: &str) {
        self.with(|w| {
            if let Some(d) = w.devices.iter_mut().find(|d| d.id == id) {
                d.fixed_volume = true;
            }
            w.push(id);
        });
    }

    /// The volume requests received: to whom, what, when
    pub fn volumes(&self) -> Vec<(String, u16, std::time::Instant)> {
        self.requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Volume { to, volume, at, .. } => Some((to, volume, at)),
                _ => None,
            })
            .collect()
    }

    pub fn requests(&self) -> Vec<Request> {
        self.with(|w| w.requests.clone())
    }

    /// The commands received, as (endpoint, to)
    pub fn commands(&self) -> Vec<(String, String)> {
        self.requests()
            .iter()
            .filter_map(|r| match r {
                Request::Command { to, body, .. } => Some((body["command"]["endpoint"].as_str().unwrap_or("").to_string(), to.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn active(&self) -> Option<String> {
        self.with(|w| w.active.clone())
    }

    /// The playing song's URI
    pub fn current(&self) -> Option<String> {
        self.with(|w| w.play.as_ref().map(|p| p.current.uri.clone()))
    }

    /// "Next", as URIs (delimiters included)
    pub fn next_uris(&self) -> Vec<String> {
        self.with(|w| w.play.as_ref().map(|p| p.next.iter().map(|e| e.uri.clone()).collect()).unwrap_or_default())
    }

    pub fn is_playing(&self) -> bool {
        self.with(|w| w.play.as_ref().is_some_and(|p| p.playing))
    }

    /// Someone picks `context` on device `id` (a phone, from the outside),
    /// starting at `index`, `position_ms` in
    pub fn play_on(&self, id: &str, context: &str, index: usize, position_ms: i64, playing: bool) {
        self.with(|w| {
            let tracks = w.contexts.get(context).cloned().unwrap_or_default();
            w.active = Some(id.to_string());
            w.start(Some(context.to_string()), &tracks, index, position_ms, playing);
            w.push(id);
        });
    }

    /// Someone queues `uri` from the outside
    pub fn queue_from_outside(&self, uri: &str) {
        self.with(|w| {
            w.add_to_queue(uri);
            let id = w.active.clone().unwrap_or_default();
            w.push(&id);
        });
    }

    /// The active device goes away
    pub fn stop_everything(&self) {
        self.with(|w| {
            let id = w.active.take().unwrap_or_default();
            if let Some(p) = &mut w.play {
                p.playing = false;
            }
            w.push(&id);
        });
    }

    /// The dealer drops every channel (they must open again)
    pub fn drop_channels(&self) {
        self.with(|w| {
            for s in w.subscribers.drain(..) {
                let _ = s.send(Push::Closed("the fake dropped it".into()));
            }
        });
    }

    /// The network goes away (`true`: open channels close, new ones fail)
    /// or comes back
    pub fn set_unreachable(&self, down: bool) {
        self.with(|w| w.unreachable = down);
        if down {
            self.drop_channels();
        }
    }

    /// Push raw bytes as a cluster update (unreadable ones, too)
    pub fn push_raw(&self, bytes: Vec<u8>) {
        self.with(|w| w.subscribers.retain(|s| s.send(Push::Cluster(bytes.clone())).is_ok()));
    }

    /// The cluster as it is now
    pub fn cluster(&self) -> pb::Cluster {
        self.with(|w| w.cluster())
    }
}

impl World {
    fn now_ms(&self) -> i64 {
        self.frozen_ms.unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
        })
    }

    fn duration(&self, uri: &str) -> i64 {
        self.durations.get(uri).copied().unwrap_or(200_000)
    }

    fn entry(uri: &str, uid: String, provider: Provider) -> Entry {
        let mut metadata = HashMap::new();
        match provider {
            Provider::Queue => {
                metadata.insert("is_queued".into(), "true".into());
            }
            Provider::Autoplay => {
                metadata.insert("autoplay.is_autoplay".into(), "true".into());
            }
            _ => {}
        }
        Entry { uri: uri.into(), uid, provider, metadata }
    }

    fn delimiter() -> Entry {
        let mut e = World::entry("spotify:delimiter", "delimiter0".into(), Provider::Context);
        e.metadata.insert("hidden".into(), "true".into());
        e
    }

    /// Start `tracks` at `index`; what was queued stays queued (as in Spotify)
    fn start(&mut self, context: Option<String>, tracks: &[String], index: usize, position_ms: i64, playing: bool) {
        let index = index.min(tracks.len().saturating_sub(1));
        let queued: Vec<Entry> = self
            .play
            .as_ref()
            .map(|p| p.next.iter().filter(|e| e.provider == Provider::Queue).cloned().collect())
            .unwrap_or_default();
        let ctx = |i: usize, uri: &String| World::entry(uri, format!("ctx{i}"), Provider::Context);
        let mut next = queued;
        next.extend(tracks.iter().enumerate().skip(index + 1).map(|(i, u)| ctx(i, u)));
        if !self.autoplay.is_empty() {
            next.push(World::delimiter());
            next.extend(self.autoplay.iter().enumerate().map(|(i, u)| World::entry(u, format!("auto{i}"), Provider::Autoplay)));
        }
        let revision = self.play.as_ref().map(|p| p.revision + 1).unwrap_or(1);
        let (shuffle, repeat_context, repeat_track) =
            self.play.as_ref().map(|p| (p.shuffle, p.repeat_context, p.repeat_track)).unwrap_or_default();
        self.play = tracks.get(index).map(|uri| Play {
            context_uri: context.map(|c| self.renamed.get(&c).cloned().unwrap_or(c)).unwrap_or_default(),
            current: ctx(index, uri),
            next,
            prev: tracks.iter().enumerate().take(index).map(|(i, u)| ctx(i, u)).collect(),
            position_ms,
            at_ms: self.now_ms(),
            playing,
            shuffle,
            repeat_context,
            repeat_track,
            revision,
        });
    }

    fn position(&self, p: &Play) -> i64 {
        let mut ms = p.position_ms;
        if p.playing {
            ms += self.now_ms() - p.at_ms;
        }
        ms.min(self.duration(&p.current.uri))
    }

    fn settle(&mut self) {
        let now = self.now_ms();
        let Some(mut p) = self.play.take() else { return };
        p.position_ms = self.position(&p);
        p.at_ms = now;
        self.play = Some(p);
    }

    fn add_to_queue(&mut self, uri: &str) {
        let uid = format!("q{}", self.queued);
        self.queued += 1;
        if let Some(p) = &mut self.play {
            let at = p.next.iter().position(|e| e.provider != Provider::Queue).unwrap_or(p.next.len());
            p.next.insert(at, World::entry(uri, uid, Provider::Queue));
            p.revision += 1;
        }
    }

    fn skip_next(&mut self, to_uid: Option<&str>) {
        let Some(mut p) = self.play.take() else { return };
        if let Some(uid) = to_uid {
            while p.next.first().is_some_and(|e| e.uid != uid) {
                let e = p.next.remove(0);
                if e.provider == Provider::Context && e.uri != "spotify:delimiter" {
                    p.prev.push(e);
                }
            }
        }
        while p.next.first().is_some_and(|e| e.uri == "spotify:delimiter") {
            p.next.remove(0);
        }
        if p.next.is_empty() {
            p.playing = false;
            p.position_ms = self.duration(&p.current.uri);
        } else {
            let was = std::mem::replace(&mut p.current, p.next.remove(0));
            if was.provider == Provider::Context {
                p.prev.push(was);
            }
            p.position_ms = 0;
        }
        p.at_ms = self.now_ms();
        p.revision += 1;
        self.play = Some(p);
    }

    fn skip_prev(&mut self) {
        let now = self.now_ms();
        let position = self.play.as_ref().map(|p| self.position(p)).unwrap_or(0);
        let Some(p) = &mut self.play else { return };
        if position > 3_000 || p.prev.is_empty() {
            p.position_ms = 0;
        } else {
            let back = p.prev.pop().expect("checked");
            let was = std::mem::replace(&mut p.current, back);
            p.next.insert(0, was);
            p.position_ms = 0;
            p.revision += 1;
        }
        p.at_ms = now;
    }

    /// Act on one command, as the target device would
    fn command(&mut self, to: &str, body: &Value) -> Result<()> {
        let c = &body["command"];
        let endpoint = c["endpoint"].as_str().ok_or_else(|| anyhow!("no endpoint"))?;
        // A device only takes commands while active, except play
        if endpoint != "play" && self.active.as_deref() != Some(to) {
            return Err(anyhow!("HTTP 404: {to} isn't the active device"));
        }
        self.settle();
        match endpoint {
            "play" => {
                let context = &c["context"];
                let (uri, tracks) = match context["uri"].as_str() {
                    Some(uri) => (Some(uri.to_string()), self.contexts.get(uri).cloned().unwrap_or_default()),
                    None => (
                        None,
                        context["pages"][0]["tracks"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|t| t["uri"].as_str().map(str::to_string)).collect())
                            .unwrap_or_default(),
                    ),
                };
                let skip = &c["options"]["skip_to"];
                let index = skip["track_uri"]
                    .as_str()
                    .and_then(|u| {
                        let by_index = skip["track_index"].as_u64().map(|i| i as usize);
                        // The index wins when it names the same song (a song twice)
                        by_index.filter(|i| tracks.get(*i).is_some_and(|t| t == u)).or_else(|| tracks.iter().position(|t| t == u))
                    })
                    .or_else(|| skip["track_index"].as_u64().map(|i| i as usize))
                    .unwrap_or(0);
                if tracks.is_empty() {
                    return Err(anyhow!("HTTP 400: nothing to play in that context"));
                }
                let seek = c["options"]["seek_to"].as_i64().unwrap_or(0);
                self.active = Some(to.to_string());
                self.start(uri, &tracks, index, seek, true);
            }
            "pause" => {
                if let Some(p) = &mut self.play {
                    p.playing = false;
                }
            }
            "resume" => {
                if let Some(p) = &mut self.play {
                    p.playing = true;
                }
            }
            "skip_next" => {
                let uid = c["track"]["uid"].as_str().map(str::to_string);
                self.skip_next(uid.as_deref());
            }
            "skip_prev" => self.skip_prev(),
            "seek_to" => {
                if let Some(p) = &mut self.play {
                    p.position_ms = c["value"].as_i64().unwrap_or(0);
                }
            }
            "set_shuffling_context" | "set_repeating_context" | "set_repeating_track" | "set_options" => {
                if let Some(p) = &mut self.play {
                    let set = |key: &str, field: &mut bool| {
                        if let Some(v) = c[key].as_bool() {
                            *field = v;
                        }
                    };
                    match endpoint {
                        "set_shuffling_context" => set("value", &mut p.shuffle),
                        "set_repeating_context" => set("value", &mut p.repeat_context),
                        "set_repeating_track" => set("value", &mut p.repeat_track),
                        _ => {
                            set("shuffling_context", &mut p.shuffle);
                            set("repeating_context", &mut p.repeat_context);
                            set("repeating_track", &mut p.repeat_track);
                        }
                    }
                }
            }
            "add_to_queue" => {
                let uri = c["track"]["uri"].as_str().ok_or_else(|| anyhow!("HTTP 400: no track"))?.to_string();
                self.add_to_queue(&uri);
            }
            "set_queue" => {
                let entries = |v: &Value| -> Vec<Entry> {
                    v.as_array()
                        .map(|a| {
                            a.iter()
                                .map(|t| {
                                    let mut e = World::entry(
                                        t["uri"].as_str().unwrap_or(""),
                                        t["uid"].as_str().unwrap_or("").to_string(),
                                        Provider::parse(t["provider"].as_str().unwrap_or("")),
                                    );
                                    if let Some(m) = t["metadata"].as_object() {
                                        e.metadata = m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect();
                                    }
                                    e
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let revision = c["queue_revision"].as_str().unwrap_or("");
                let (next, prev) = (entries(&c["next_tracks"]), entries(&c["prev_tracks"]));
                let Some(p) = &mut self.play else { return Err(anyhow!("HTTP 400: nothing playing")) };
                if revision != p.revision.to_string() {
                    return Err(anyhow!("HTTP 409: stale queue revision {revision}"));
                }
                // New queued entries get their uid from the player, as librespot's add_to_queue does
                p.next = next
                    .into_iter()
                    .map(|mut e| {
                        if e.uid.is_empty() {
                            e.uid = format!("q{}", self.queued);
                            self.queued += 1;
                        }
                        e
                    })
                    .collect();
                p.prev = prev;
                p.revision += 1;
            }
            other => return Err(anyhow!("HTTP 400: unknown endpoint {other}")),
        }
        self.push(to);
        Ok(())
    }

    fn cluster(&self) -> pb::Cluster {
        let mut c = pb::Cluster {
            active_device_id: self.active.clone().unwrap_or_default(),
            server_timestamp_ms: self.now_ms(),
            changed_timestamp_ms: self.now_ms(),
            ..Default::default()
        };
        for d in &self.devices {
            c.device.insert(
                d.id.clone(),
                pb::DeviceInfo {
                    can_play: d.can_play,
                    volume: d.volume,
                    name: d.name.clone(),
                    device_id: d.id.clone(),
                    device_type: EnumOrUnknown::new(d.kind),
                    capabilities: MessageField::some(pb::Capabilities {
                        can_be_player: d.can_play,
                        hidden: d.hidden,
                        is_controllable: true,
                        supports_set_options_command: d.id == SOLOIST_ID,
                        disable_volume: d.fixed_volume,
                        volume_steps: 64,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            );
        }
        if let Some(p) = &self.play {
            let provided = |e: &Entry| {
                let mut metadata = e.metadata.clone();
                if let Some(m) = self.meta.get(&e.uri) {
                    metadata.extend(m.clone());
                }
                pbp::ProvidedTrack {
                    uri: e.uri.clone(),
                    uid: e.uid.clone(),
                    provider: e.provider.as_str().to_string(),
                    metadata,
                    ..Default::default()
                }
            };
            c.player_state = MessageField::some(pbp::PlayerState {
                timestamp: self.now_ms(),
                context_uri: p.context_uri.clone(),
                track: MessageField::some(provided(&p.current)),
                playback_speed: 1.,
                position_as_of_timestamp: self.position(p),
                duration: self.duration(&p.current.uri),
                is_playing: true,
                is_paused: !p.playing,
                options: MessageField::some(pbp::ContextPlayerOptions {
                    shuffling_context: p.shuffle,
                    repeating_context: p.repeat_context,
                    repeating_track: p.repeat_track,
                    ..Default::default()
                }),
                next_tracks: p.next.iter().map(provided).collect(),
                prev_tracks: p.prev.iter().map(provided).collect(),
                queue_revision: p.revision.to_string(),
                session_id: "fake-session".into(),
                ..Default::default()
            });
        }
        c
    }

    /// Tell every open channel
    fn push(&mut self, changed: &str) {
        let update = pb::ClusterUpdate {
            cluster: MessageField::some(self.cluster()),
            update_reason: EnumOrUnknown::new(pb::ClusterUpdateReason::DEVICE_STATE_CHANGED),
            devices_that_changed: vec![changed.to_string()],
            ..Default::default()
        };
        let bytes = update.write_to_bytes().unwrap_or_default();
        self.subscribers.retain(|s| s.send(Push::Cluster(bytes.clone())).is_ok());
    }
}

impl Link for FakeSpotify {
    fn username(&self) -> Option<String> {
        Some("owner".into())
    }

    fn open(&self) -> Result<Channel> {
        if self.with(|w| w.unreachable) {
            anyhow::bail!("the dealer can't be reached");
        }
        let (tx, rx) = channel();
        self.with(|w| {
            w.connections += 1;
            let _ = tx.send(Push::ConnectionId(format!("fake-connection-{}", w.connections)));
            w.subscribers.push(tx);
        });
        Ok(Channel { pushes: rx, closed: Arc::new(AtomicBool::new(false)) })
    }

    fn register(&self, connection_id: &str, device_id: &str, request: &[u8]) -> Result<Vec<u8>> {
        self.with(|w| {
            w.requests.push(Request::Register {
                connection_id: connection_id.into(),
                device_id: device_id.into(),
                body: request.to_vec(),
            });
            let r = pb::PutStateRequest::parse_from_bytes(request)?;
            let caps = r.device.device_info.capabilities.as_ref();
            if !w.devices.iter().any(|d| d.id == device_id) {
                w.devices.push(FakeDevice {
                    id: device_id.into(),
                    name: String::new(),
                    kind: DeviceType::OBSERVER,
                    volume: 0,
                    hidden: caps.is_some_and(|c| c.hidden),
                    can_play: caps.is_some_and(|c| c.can_be_player),
                    fixed_volume: false,
                });
            }
            Ok(w.cluster().write_to_bytes()?)
        })
    }

    fn command(&self, from: &str, to: &str, body: &Value) -> Result<()> {
        self.with(|w| {
            w.requests.push(Request::Command { from: from.into(), to: to.into(), body: body.clone() });
            if let Some(why) = &w.refuse {
                return Err(anyhow!("{why}"));
            }
            w.command(to, body)
        })
    }

    fn transfer(&self, from: &str, to: &str, body: &Value) -> Result<()> {
        self.with(|w| {
            w.requests.push(Request::Transfer { from: from.into(), to: to.into(), body: body.clone() });
            if let Some(why) = &w.refuse {
                return Err(anyhow!("{why}"));
            }
            if !w.devices.iter().any(|d| d.id == to && d.can_play) {
                return Err(anyhow!("HTTP 404: no device {to}"));
            }
            w.settle();
            w.active = Some(to.to_string());
            w.push(to);
            Ok(())
        })
    }

    fn set_volume(&self, from: &str, to: &str, volume: u16) -> Result<()> {
        let takes = self.with(|w| {
            w.requests.push(Request::Volume { from: from.into(), to: to.into(), volume, at: std::time::Instant::now() });
            w.volume_takes
        });
        std::thread::sleep(takes);
        self.with(|w| {
            match w.refuse_volume {
                Some(0) => return Err(anyhow!("the network is unreachable")),
                Some(status) => return Err(Refused { status, path: super::link::volume_request(from, to, volume).0 }.into()),
                None => {}
            }
            let Some(d) = w.devices.iter_mut().find(|d| d.id == to) else {
                return Err(Refused { status: 404, path: super::link::volume_request(from, to, volume).0 }.into());
            };
            d.volume = volume.into();
            if !w.volumes_lag {
                w.push(to);
            }
            Ok(())
        })
    }

    fn unregister(&self, device_id: &str) -> Result<()> {
        self.with(|w| {
            w.requests.push(Request::Unregister { device_id: device_id.into() });
            w.devices.retain(|d| d.id != device_id);
            Ok(())
        })
    }
}

fn speaker_name() -> SpeakerName {
    SpeakerName::new(SPEAKER_NAME).expect("not blank")
}

/// A pretend Markify speaker: always ready as `device_id`, at `volume`
pub fn speaker(device_id: &str, volume: f32) -> super::player::MakeSpeaker {
    let state = super::player::SpeakerState { name: speaker_name(), device_id: Some(device_id.into()), volume, ..Default::default() };
    let sp = FakeSpeaker::new(state);
    Box::new(move |_changed| Box::new(sp) as Box<dyn super::player::Speaker>)
}

/// The pretend speaker; clones share their state. Tied to a
/// [`FakeSpotify`], it says it's active while the fake's active device is
/// its device (as Soloist's `is_active` does).
#[derive(Clone)]
pub struct FakeSpeaker {
    pub state: Arc<Mutex<super::player::SpeakerState>>,
    /// The fake account, and this speaker's id in its cluster
    tied: Option<(FakeSpotify, Arc<Mutex<String>>)>,
    /// Times the player asked for a restart
    pub restarts: Arc<std::sync::atomic::AtomicUsize>,
    /// A restart registers it in the fake's cluster again after this long
    /// (as Soloist does); None: it stays out, one for a name until
    /// [`FakeSpeaker::comes_up_as`]
    pub comes_back: Arc<Mutex<Option<std::time::Duration>>>,
    /// The names it was given, and whether to restart for them at once
    pub renames: Arc<Mutex<Vec<(SpeakerName, bool)>>>,
}

impl FakeSpeaker {
    pub fn new(state: super::player::SpeakerState) -> FakeSpeaker {
        FakeSpeaker { state: Arc::new(Mutex::new(state)), tied: None, restarts: Default::default(), comes_back: Default::default(), renames: Default::default() }
    }

    /// Soloist on `fake`, listed there as `cluster_id`, saying its own id
    /// is `reported_id` (as its ready line has it)
    pub fn on(fake: &FakeSpotify, cluster_id: &str, reported_id: &str) -> FakeSpeaker {
        let state = super::player::SpeakerState { name: speaker_name(), device_id: Some(reported_id.into()), signed_in: true, volume: 0.5, ..Default::default() };
        FakeSpeaker {
            state: Arc::new(Mutex::new(state)),
            tied: Some((fake.clone(), Arc::new(Mutex::new(cluster_id.to_string())))),
            restarts: Default::default(),
            comes_back: Default::default(),
            renames: Default::default(),
        }
    }

    pub fn restarts(&self) -> usize {
        self.restarts.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A restart puts it back in the cluster after `after`
    pub fn comes_back_after(&self, after: std::time::Duration) {
        *self.comes_back.lock().unwrap_or_else(|e| e.into_inner()) = Some(after);
    }

    /// The Soloist that's restarted for a name has ended, and what it
    /// played with it; the next one isn't up
    pub fn ends_for_rename(&self) {
        let (fake, own_id) = self.tied.as_ref().expect("a speaker on a fake account");
        let id = own_id.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if fake.active().as_deref() == Some(id.as_str()) {
            fake.stop_everything();
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        assert!(s.stopping, "it wasn't being restarted");
        s.stopping = false;
    }

    /// The Soloist that was restarted for a name is up, says it's `id` and
    /// holds nothing, and Spotify lists it
    pub fn comes_up_as(&self, id: &str) {
        let (fake, own_id) = self.tied.as_ref().expect("a speaker on a fake account");
        *own_id.lock().unwrap_or_else(|e| e.into_inner()) = id.to_string();
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.name = s.next_name.take().unwrap_or(s.name.clone());
        fake.remove_device(id);
        fake.add_device(id, s.name.as_str());
        (s.stopping, s.starting, s.signed_in, s.holds, s.device_id) = (false, false, true, Some(None), Some(id.to_string()));
    }

    pub fn make(&self) -> super::player::MakeSpeaker {
        let sp = self.clone();
        Box::new(move |_changed| Box::new(sp) as Box<dyn super::player::Speaker>)
    }
}

impl super::player::Speaker for FakeSpeaker {
    fn state(&self) -> super::player::SpeakerState {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((fake, id)) = &self.tied {
            s.active = Some(fake.active().as_deref() == Some(id.lock().unwrap_or_else(|e| e.into_inner()).as_str()));
        }
        s
    }
    fn set_volume(&mut self, volume: f32) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).volume = volume;
    }
    fn rename(&mut self, name: SpeakerName, restart_now: bool) {
        self.renames.lock().unwrap_or_else(|e| e.into_inner()).push((name.clone(), restart_now));
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.next_name = (name != s.name).then_some(name);
            if !restart_now || s.next_name.is_none() {
                return;
            }
            (s.stopping, s.starting, s.signed_in, s.holds, s.device_id) = (true, true, false, None, None);
        }
        let after = *self.comes_back.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(after), Some((_, id))) = (after, &self.tied) {
            let (speaker, id) = (self.clone(), id.lock().unwrap_or_else(|e| e.into_inner()).clone());
            std::thread::spawn(move || {
                std::thread::sleep(after);
                speaker.comes_up_as(&id);
            });
        }
    }
    fn restart(&mut self) -> bool {
        self.restarts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // As Soloist does, it signs in again as it starts (or it doesn't:
        // the test says whether it comes back)
        if self.comes_back.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.signed_out {
                (s.problem, s.signed_out) = (None, false);
            }
        }
        let after = *self.comes_back.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(after), Some((fake, id))) = (after, self.tied.clone()) {
            let id = id.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let name = super::player::Speaker::state(self).name;
            std::thread::spawn(move || {
                std::thread::sleep(after);
                fake.add_device(&id, name.as_str());
            });
        }
        true
    }
}

/// A recorded-shape cluster for the parser's tests: the phone plays the
/// fourth song of album `a`, shuffled, repeating the track, with one song
/// queued by hand, the album's last two, a delimiter and an autoplay song
pub fn sample_cluster() -> pb::Cluster {
    let track = |uri: &str, uid: &str, provider: &str| pbp::ProvidedTrack {
        uri: uri.into(),
        uid: uid.into(),
        provider: provider.into(),
        ..Default::default()
    };
    let mut queued = track("spotify:track:q1", "q0", "queue");
    queued.metadata.insert("is_queued".into(), "true".into());
    let mut delimiter = track("spotify:delimiter", "delimiter0", "context");
    delimiter.metadata.insert("hidden".into(), "true".into());
    delimiter.metadata.insert("iteration".into(), "0".into());
    let mut auto = track("spotify:track:x1", "auto0", "autoplay");
    auto.metadata.insert("autoplay.is_autoplay".into(), "true".into());
    let mut c = pb::Cluster {
        active_device_id: PHONE_ID.into(),
        server_timestamp_ms: 1_765_000_000_000,
        ..Default::default()
    };
    let device = |id: &str, name: &str, kind: DeviceType, volume: u32, hidden: bool| pb::DeviceInfo {
        can_play: !hidden,
        volume,
        name: name.into(),
        device_id: id.into(),
        device_type: EnumOrUnknown::new(kind),
        capabilities: MessageField::some(pb::Capabilities { can_be_player: !hidden, hidden, ..Default::default() }),
        ..Default::default()
    };
    c.device.insert(PHONE_ID.into(), device(PHONE_ID, "Pixel 9", DeviceType::SMARTPHONE, 32_768, false));
    c.device.insert(SOLOIST_ID.into(), device(SOLOIST_ID, "Markify", DeviceType::COMPUTER, 0, false));
    c.device.insert(KITCHEN_ID.into(), device(KITCHEN_ID, "Kitchen", DeviceType::SPEAKER, 65_535, false));
    c.device.insert("hobs_x".into(), device("hobs_x", "Markify controller", DeviceType::COMPUTER, 0, true));
    c.player_state = MessageField::some(pbp::PlayerState {
        timestamp: 1_765_000_000_000,
        context_uri: "spotify:album:a".into(),
        track: MessageField::some(track("spotify:track:a2", "ctx2", "context")),
        playback_speed: 1.,
        position_as_of_timestamp: 60_000,
        duration: 200_000,
        is_playing: true,
        options: MessageField::some(pbp::ContextPlayerOptions {
            shuffling_context: true,
            repeating_track: true,
            ..Default::default()
        }),
        restrictions: MessageField::some(pbp::Restrictions {
            disallow_skipping_prev_reasons: vec!["no_prev_track".into()],
            ..Default::default()
        }),
        next_tracks: vec![
            queued,
            track("spotify:track:a3", "ctx3", "context"),
            track("spotify:track:a4", "ctx4", "context"),
            delimiter,
            auto,
        ],
        prev_tracks: vec![track("spotify:track:a1", "ctx1", "context")],
        queue_revision: "rev-1".into(),
        session_id: "s".into(),
        ..Default::default()
    });
    c
}

/// `cluster` wrapped in a `ClusterUpdate`, as the dealer pushes it
pub fn update_bytes(cluster: &pb::Cluster) -> Vec<u8> {
    pb::ClusterUpdate {
        cluster: MessageField::some(cluster.clone()),
        update_reason: EnumOrUnknown::new(pb::ClusterUpdateReason::DEVICE_STATE_CHANGED),
        devices_that_changed: vec![cluster.active_device_id.clone()],
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap_or_default()
}
