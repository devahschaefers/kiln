//! The live player backend: librespot's player behind [`crate::player::Backend`].
//!
//! The sink is picked at startup ([`Output::from_env`]):
//!
//! * [`Output::Null`] (the default): a null sink that throws the samples
//!   away but takes as long as playing them would, so positions advance,
//!   tracks end and the next one starts exactly as with real audio. Nothing
//!   reaches the speakers.
//! * [`Output::Device`] (only with `MARKIFY_AUDIO=1`): the system's default
//!   output through rodio. The macOS system volume and output device are
//!   never changed; Markify's own volume is librespot's software mixer.
//!
//! Every sink is wrapped in a [`GuardSink`] that counts what the device
//! took ([`SinkStats`]) and, with [`LiveConfig::force_silent`], zeroes every
//! sample before it reaches the device (the volume-0 test of the real
//! backend relies on it).
//!
//! Gapless: the queue preloads the next track when librespot says it's
//! time, and loading it at the end of the current one is seamless.
//! Normalisation: librespot's (track gain, or album gain when asked).

use crate::model::Track;
use crate::player::{Backend, BackendEvent, EventSink};
use crate::session::Session;
use librespot_core::SpotifyUri;
use librespot_playback::audio_backend::{self, Sink, SinkResult};
use librespot_playback::config::{AudioFormat, Bitrate, NormalisationType, PlayerConfig};
use librespot_playback::convert::Converter;
use librespot_playback::decoder::AudioPacket;
use librespot_playback::mixer::softmixer::SoftMixer;
use librespot_playback::mixer::{Mixer, MixerConfig};
use librespot_playback::player::{Player as LibrespotPlayer, PlayerEvent};
use librespot_playback::{NUM_CHANNELS, SAMPLE_RATE};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where the audio goes
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Nowhere, in real time (the default)
    Null,
    /// The default output device
    Device,
}

impl Output {
    /// `MARKIFY_AUDIO=1` plays sound and `MARKIFY_AUDIO=0` doesn't. Unset, only
    /// the installed app plays sound (see [`is_installed_app`]): `cargo run`,
    /// tests, `script/shot` and bundle-only builds all run from `target/` and
    /// stay silent.
    pub fn from_env() -> Output {
        let exe = std::env::current_exe().ok();
        Output::decide(std::env::var("MARKIFY_AUDIO").ok().as_deref(), exe.as_deref())
    }

    fn decide(var: Option<&str>, exe: Option<&std::path::Path>) -> Output {
        match var {
            Some("1") => Output::Device,
            Some(_) => Output::Null,
            None if exe.is_some_and(is_installed_app) => Output::Device,
            None => Output::Null,
        }
    }
}

/// Is `exe` the installed app: inside a `.app` bundle that isn't under a
/// `target/` build directory? (`open` and Finder don't pass environment
/// variables, so the installed app can't be told `MARKIFY_AUDIO=1`.)
pub fn is_installed_app(exe: &std::path::Path) -> bool {
    let in_bundle = exe.parent().is_some_and(|macos| {
        macos.ends_with("Contents/MacOS")
            && macos.parent().and_then(|c| c.parent()).is_some_and(|app| app.extension().is_some_and(|e| e == "app"))
    });
    in_bundle && !exe.components().any(|c| c.as_os_str() == "target")
}

/// Something that wants to see every event the backend reports (logs, tests)
pub type EventTap = Arc<dyn Fn(&BackendEvent) + Send + Sync>;

#[derive(Clone)]
pub struct LiveConfig {
    pub output: Output,
    /// 0.0..=1.0, set before the first sample
    pub volume: f32,
    /// Zero every sample before the device sees it, whatever the volume
    pub force_silent: bool,
    pub normalisation: bool,
    pub gapless: bool,
    pub bitrate: Bitrate,
    /// How often position reports come while playing
    pub position_every: Duration,
    pub tap: Option<EventTap>,
}

impl Default for LiveConfig {
    fn default() -> Self {
        LiveConfig {
            output: Output::from_env(),
            volume: 0.7,
            force_silent: false,
            normalisation: true,
            gapless: true,
            bitrate: Bitrate::Bitrate320,
            position_every: Duration::from_secs(1),
            tap: None,
        }
    }
}

/// What the sink saw: whether the device opened, and how much audio it took
#[derive(Default)]
pub struct SinkStats {
    /// Which sink: "null" or "device"
    pub kind: Mutex<&'static str>,
    /// The device was created (for the null sink: always)
    pub opened: AtomicBool,
    /// Why the device couldn't be opened
    pub open_error: Mutex<Option<String>>,
    /// Times librespot started the sink (playback began or resumed)
    pub starts: AtomicU64,
    /// Stereo frames handed to the device
    pub frames: AtomicU64,
    /// Wall time while the sink was running, in ms (closed spans only)
    running_ms: AtomicU64,
    running_since: Mutex<Option<Instant>>,
    /// The loudest sample librespot produced (after its volume), as f64 bits
    peak_bits: AtomicU64,
}

impl SinkStats {
    /// Seconds of audio the device took
    pub fn audio_seconds(&self) -> f64 {
        self.frames.load(Ordering::Relaxed) as f64 / SAMPLE_RATE as f64
    }

    /// Wall-clock seconds the sink has been running
    pub fn running_seconds(&self) -> f64 {
        let closed = self.running_ms.load(Ordering::Relaxed) as f64 / 1000.;
        let open = self.running_since.lock().unwrap_or_else(|e| e.into_inner()).map(|s| s.elapsed().as_secs_f64());
        closed + open.unwrap_or(0.)
    }

    /// The loudest sample before the silence guard (0.0 means librespot's
    /// own volume already made it silent)
    pub fn peak(&self) -> f64 {
        f64::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }

    fn note_peak(&self, samples: &[f64]) {
        let peak = samples.iter().fold(0f64, |m, s| m.max(s.abs()));
        let mut cur = self.peak_bits.load(Ordering::Relaxed);
        while peak > f64::from_bits(cur) {
            match self.peak_bits.compare_exchange_weak(cur, peak.to_bits(), Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(now) => cur = now,
            }
        }
    }
}

/// Throws samples away, at the speed a device would play them
pub struct NullSink {
    /// When the current run started, and how much audio it has taken since
    started: Option<Instant>,
    taken: Duration,
}

/// How far ahead of real time the null sink lets the decoder run (a real
/// device buffers about this much)
const NULL_LEAD: Duration = Duration::from_millis(200);

impl NullSink {
    pub fn new() -> Self {
        NullSink { started: None, taken: Duration::ZERO }
    }
}

impl Default for NullSink {
    fn default() -> Self {
        Self::new()
    }
}

impl Sink for NullSink {
    fn start(&mut self) -> SinkResult<()> {
        self.started = None;
        self.taken = Duration::ZERO;
        Ok(())
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.started = None;
        self.taken = Duration::ZERO;
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, _converter: &mut Converter) -> SinkResult<()> {
        let frames = match &packet {
            AudioPacket::Samples(s) => s.len() / NUM_CHANNELS as usize,
            AudioPacket::Raw(_) => 0,
        };
        let start = *self.started.get_or_insert_with(Instant::now);
        self.taken += Duration::from_secs_f64(frames as f64 / SAMPLE_RATE as f64);
        let due = start + self.taken.saturating_sub(NULL_LEAD);
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
        Ok(())
    }
}

/// Wraps the real sink: counts frames, tracks running time, and zeroes the
/// samples when silence is forced
pub struct GuardSink {
    inner: Box<dyn Sink>,
    stats: Arc<SinkStats>,
    silent: bool,
}

impl Sink for GuardSink {
    fn start(&mut self) -> SinkResult<()> {
        self.inner.start()?;
        self.stats.starts.fetch_add(1, Ordering::Relaxed);
        *self.stats.running_since.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        Ok(())
    }

    fn stop(&mut self) -> SinkResult<()> {
        // librespot exits the process if a sink's stop fails: never fail
        if let Err(e) = self.inner.stop() {
            log::warn!("[live] sink stop: {e}");
        }
        if let Some(since) = self.stats.running_since.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.stats.running_ms.fetch_add(since.elapsed().as_millis() as u64, Ordering::Relaxed);
        }
        Ok(())
    }

    fn write(&mut self, mut packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        if let AudioPacket::Samples(samples) = &mut packet {
            self.stats.note_peak(samples);
            if self.silent {
                samples.iter_mut().for_each(|s| *s = 0.0);
            }
            self.stats.frames.fetch_add((samples.len() / NUM_CHANNELS as usize) as u64, Ordering::Relaxed);
        }
        self.inner.write(packet, converter)
    }
}

/// Build the sink librespot will play into (runs on librespot's player thread)
fn make_sink(output: Output, silent: bool, stats: Arc<SinkStats>) -> Box<dyn Sink> {
    let inner: Box<dyn Sink> = match output {
        Output::Null => {
            *stats.kind.lock().unwrap_or_else(|e| e.into_inner()) = "null";
            stats.opened.store(true, Ordering::Relaxed);
            Box::new(NullSink::new())
        }
        Output::Device => {
            *stats.kind.lock().unwrap_or_else(|e| e.into_inner()) = "device";
            // librespot's rodio sink panics when no device can be opened:
            // fall back to the null sink and say why
            let built = audio_backend::find(Some("rodio".into()))
                .map(|builder| std::panic::catch_unwind(move || builder(None, AudioFormat::F32)));
            match built {
                Some(Ok(sink)) => {
                    stats.opened.store(true, Ordering::Relaxed);
                    sink
                }
                Some(Err(_)) | None => {
                    let why = if built.is_none() {
                        "no rodio backend compiled in"
                    } else {
                        "the output device couldn't be opened"
                    };
                    log::error!("[live] {why}; playing into the null sink");
                    *stats.open_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(why.into());
                    Box::new(NullSink::new())
                }
            }
        }
    };
    Box::new(GuardSink { inner, stats, silent })
}

/// The real output device behind the silence guard: it can only ever
/// receive zeros. For checking the device path without Spotify audio.
pub fn open_silent_device(stats: Arc<SinkStats>) -> Box<dyn Sink> {
    make_sink(Output::Device, true, stats)
}

/// What [`write_silence`] saw
#[derive(Debug)]
pub struct SilenceRun {
    pub packets: usize,
    /// Wall time the sink took to accept it all
    pub wall: Duration,
}

/// Write `audio` worth of digital silence into `sink`, in 20 ms packets,
/// as librespot would (start, writes, stop)
pub fn write_silence(sink: &mut dyn Sink, audio: Duration) -> SilenceRun {
    let mut converter = Converter::new(None);
    let per_packet = SAMPLE_RATE as usize / 50;
    let packets = (audio.as_secs_f64() * 50.).round() as usize;
    let at = Instant::now();
    if let Err(e) = sink.start() {
        log::warn!("[live] sink start: {e}");
    }
    for _ in 0..packets {
        let silence = AudioPacket::Samples(vec![0.0; per_packet * NUM_CHANNELS as usize]);
        if let Err(e) = sink.write(silence, &mut converter) {
            log::warn!("[live] sink write: {e}");
            break;
        }
    }
    let wall = at.elapsed();
    let _ = sink.stop();
    SilenceRun { packets, wall }
}

/// What the backend knows about the request in flight
#[derive(Default)]
struct Requests {
    /// URIs loaded, waiting for librespot's play-request id
    pending: VecDeque<String>,
    /// play-request id → the URI asked for (librespot may report a relinked id)
    by_id: HashMap<u64, String>,
    current: Option<u64>,
    /// The last thing librespot said about the current request
    last: Option<BackendEvent>,
    last_at: Option<Instant>,
}

/// librespot's player as a [`Backend`]
pub struct LiveBackend {
    session: Session,
    generation: u64,
    player: Arc<LibrespotPlayer>,
    mixer: Arc<SoftMixer>,
    requests: Arc<Mutex<Requests>>,
    stats: Arc<SinkStats>,
    sink: Arc<EventSink>,
    /// The current track, whether it should be playing, and the last position
    current: Option<(Track, bool, u32)>,
    keys: KeyCheck,
    /// librespot has a track loaded (play, pause and seek mean something)
    loaded: bool,
}

/// Whether Spotify hands this account the keys to decrypt its audio.
///
/// Since late 2025 Spotify refuses the access point's audio-key request
/// ("error audio key 0 1") for some accounts, for good (librespot#1649).
/// librespot then downloads the whole encrypted file, fails to decode it and
/// reports the track unavailable, so the queue would skip through an entire
/// album downloading every file. The backend asks for one key itself before
/// the first load instead, and reports a clear error when it's refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyCheck {
    /// Not asked yet
    Unknown,
    /// A key was granted: librespot gets its own from here on
    Granted,
    /// Refused; don't ask again before then
    Refused(Instant),
}

/// After a refusal, loads fail at once for this long before asking again
const KEY_RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

/// The message the UI shows when the key is refused
pub const KEY_REFUSED: &str = "Spotify refused the key to decrypt audio for this account (librespot issue 1649). \
Library, search and artwork still work; playback can't until Spotify grants keys again.";

/// Ask Spotify for one of `uri`'s audio keys (never kept or logged).
/// `Ok(false)`: refused twice, a second apart.
pub fn audio_key_granted(session: &Session, uri: &str) -> anyhow::Result<bool> {
    use librespot_metadata::audio::AudioFileFormat as F;
    use librespot_metadata::Metadata;
    let id = SpotifyUri::from_uri(uri).map_err(|e| anyhow::anyhow!("{uri}: {e}"))?;
    let track_id = librespot_core::SpotifyId::try_from(&id).map_err(|e| anyhow::anyhow!("{uri}: {e}"))?;
    let s = session.librespot();
    let track = session
        .block_on(librespot_metadata::Track::get(&s, &id))
        .map_err(|e| anyhow::anyhow!("track metadata: {e}"))?;
    let file = [F::OGG_VORBIS_320, F::OGG_VORBIS_160, F::OGG_VORBIS_96]
        .iter()
        .find_map(|f| track.files.get(f))
        .or_else(|| track.files.values().next())
        .copied()
        .ok_or_else(|| anyhow::anyhow!("{uri} has no audio files"))?;
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        if session.block_on(s.audio_key().request(track_id, file)).is_ok() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// u16 for librespot's mixer
fn mixer_volume(v: f32) -> u16 {
    (v.clamp(0., 1.) * u16::MAX as f32).round() as u16
}

impl LiveBackend {
    pub fn new(session: Session, config: LiveConfig, stats: Arc<SinkStats>, sink: EventSink) -> LiveBackend {
        let mixer = Arc::new(SoftMixer::open(MixerConfig::default()).expect("the software mixer always opens"));
        // Before the player exists, so the first sample already has it
        mixer.set_volume(mixer_volume(config.volume));
        let player_config = PlayerConfig {
            bitrate: config.bitrate,
            gapless: config.gapless,
            normalisation: config.normalisation,
            normalisation_type: NormalisationType::Auto,
            // No dither: silence stays digital silence
            ditherer: None,
            position_update_interval: Some(config.position_every),
            ..Default::default()
        };
        let (output, silent, sink_stats) = (config.output, config.force_silent, stats.clone());
        let player = LibrespotPlayer::new(player_config, session.librespot(), mixer.get_soft_volume(), move || {
            make_sink(output, silent, sink_stats)
        });
        let requests = Arc::new(Mutex::new(Requests::default()));
        let sink = Arc::new(sink);
        spawn_event_pump(player.get_player_event_channel(), requests.clone(), sink.clone(), config.tap.clone());
        LiveBackend {
            generation: session.generation(),
            session,
            player,
            mixer,
            requests,
            stats,
            sink,
            current: None,
            keys: KeyCheck::Unknown,
            loaded: false,
        }
    }

    pub fn stats(&self) -> Arc<SinkStats> {
        self.stats.clone()
    }

    /// Normalise by album gain (playing an album in order) or track gain
    pub fn normalise_as_album(&self, album: bool) {
        self.player.set_auto_normalise_as_album(album);
    }

    fn load_uri(&mut self, uri: &str, play: bool, position_ms: u32) {
        match SpotifyUri::from_uri(uri) {
            Ok(id) => {
                {
                    let mut r = self.requests.lock().unwrap_or_else(|e| e.into_inner());
                    r.pending.push_back(uri.to_string());
                    r.last = None;
                    r.last_at = Some(Instant::now());
                }
                self.player.load(id, play, position_ms);
                self.loaded = true;
            }
            Err(e) => (self.sink)(BackendEvent::Unavailable { uri: format!("{uri} ({e})") }),
        }
    }

    /// Whether to go ahead with a load (see [`KeyCheck`])
    fn keys_ok(&mut self, uri: &str) -> bool {
        match self.keys {
            KeyCheck::Granted => return true,
            KeyCheck::Refused(at) if at.elapsed() < KEY_RETRY_AFTER => return false,
            _ => {}
        }
        match audio_key_granted(&self.session, uri) {
            Ok(true) => {
                self.keys = KeyCheck::Granted;
                true
            }
            Ok(false) => {
                log::error!("[live] {KEY_REFUSED}");
                self.keys = KeyCheck::Refused(Instant::now());
                false
            }
            // Couldn't ask (metadata trouble): let librespot try
            Err(e) => {
                log::warn!("[live] couldn't check the audio key: {e:#}");
                true
            }
        }
    }

    /// The session reconnected: hand the player the new one, and reload
    /// the current track if it was stuck loading when the old one dropped
    fn follow_session(&mut self) {
        let generation = self.session.generation();
        if generation == self.generation {
            return;
        }
        self.generation = generation;
        log::info!("[live] session reconnected; switching the player over");
        self.player.set_session(self.session.librespot());
        let (stuck, position) = {
            let r = self.requests.lock().unwrap_or_else(|e| e.into_inner());
            let stuck = matches!(
                &r.last,
                None | Some(BackendEvent::Loading { .. } | BackendEvent::Error(_) | BackendEvent::Unavailable { .. })
            );
            let position = match &r.last {
                Some(BackendEvent::Playing { position_ms, .. })
                | Some(BackendEvent::Paused { position_ms, .. })
                | Some(BackendEvent::Position { position_ms, .. }) => Some(*position_ms),
                _ => None,
            };
            (stuck, position)
        };
        if let Some((track, playing, at)) = self.current.clone() {
            // Not if the key check stopped it: the next load asks again
            if stuck && self.loaded {
                let uri = track.uri.clone();
                self.load_uri(&uri, playing, position.unwrap_or(at));
            }
        }
    }
}

impl Backend for LiveBackend {
    fn load(&mut self, track: &Track, play: bool, position_ms: u32) {
        if !track.playable || track.uri.starts_with("spotify:local:") {
            (self.sink)(BackendEvent::Unavailable { uri: track.uri.clone() });
            return;
        }
        if let Err(e) = self.session.ensure_connected() {
            (self.sink)(BackendEvent::Error(format!("not connected to Spotify: {e:#}")));
        }
        self.follow_session();
        self.current = Some((track.clone(), play, position_ms));
        if !self.keys_ok(&track.uri) {
            if self.loaded {
                self.player.stop();
                self.loaded = false;
            }
            (self.sink)(BackendEvent::Error(KEY_REFUSED.into()));
            (self.sink)(BackendEvent::Paused { uri: track.uri.clone(), position_ms });
            return;
        }
        self.load_uri(&track.uri, play, position_ms);
    }

    fn preload(&mut self, track: &Track) {
        if track.playable {
            if let Ok(id) = SpotifyUri::from_uri(&track.uri) {
                self.player.preload(id);
            }
        }
    }

    fn play(&mut self) {
        if let Some(c) = self.current.as_mut() {
            c.1 = true;
        }
        if self.loaded {
            self.player.play();
        }
    }

    fn pause(&mut self) {
        if let Some(c) = self.current.as_mut() {
            c.1 = false;
        }
        if self.loaded {
            self.player.pause();
        }
    }

    fn seek(&mut self, position_ms: u32) {
        if let Some(c) = self.current.as_mut() {
            c.2 = position_ms;
        }
        if self.loaded {
            self.player.seek(position_ms);
        }
    }

    fn stop(&mut self) {
        self.current = None;
        self.loaded = false;
        self.player.stop();
    }

    fn set_volume(&mut self, volume: f32) {
        self.mixer.set_volume(mixer_volume(volume));
    }

    fn tick(&mut self) {
        self.follow_session();
    }
}

/// Map one librespot event to what the queue understands (None: not for us)
fn map_event(event: PlayerEvent, r: &mut Requests) -> Option<BackendEvent> {
    use PlayerEvent as E;
    if let E::PlayRequestIdChanged { play_request_id } = event {
        if let Some(uri) = r.pending.pop_front() {
            r.by_id.insert(play_request_id, uri);
        }
        r.current = Some(play_request_id);
        // Old requests can't be reported on any more
        r.by_id.retain(|&id, _| id + 4 >= play_request_id);
        return None;
    }
    let id = match &event {
        // librespot's own accessor leaves this one out
        E::PositionChanged { play_request_id, .. } => *play_request_id,
        other => other.get_play_request_id()?,
    };
    if r.current != Some(id) {
        return None;
    }
    let uri = r.by_id.get(&id)?.clone();
    let mapped = match event {
        E::Loading { .. } => BackendEvent::Loading { uri },
        E::Playing { position_ms, .. } => BackendEvent::Playing { uri, position_ms },
        E::Paused { position_ms, .. } => BackendEvent::Paused { uri, position_ms },
        E::Seeked { position_ms, .. }
        | E::PositionCorrection { position_ms, .. }
        | E::PositionChanged { position_ms, .. } => BackendEvent::Position { uri, position_ms },
        E::TimeToPreloadNextTrack { .. } => BackendEvent::EndingSoon { uri },
        E::EndOfTrack { .. } => BackendEvent::EndOfTrack { uri },
        E::Unavailable { .. } => BackendEvent::Unavailable { uri },
        _ => return None,
    };
    r.last = Some(mapped.clone());
    r.last_at = Some(Instant::now());
    Some(mapped)
}

/// Forward librespot's events to the queue (and the tap) until the player
/// goes away
fn spawn_event_pump(
    mut events: librespot_playback::player::PlayerEventChannel,
    requests: Arc<Mutex<Requests>>,
    sink: Arc<EventSink>,
    tap: Option<EventTap>,
) {
    std::thread::Builder::new()
        .name("markify-live-events".into())
        .spawn(move || {
            while let Some(event) = events.blocking_recv() {
                let mapped = map_event(event, &mut requests.lock().unwrap_or_else(|e| e.into_inner()));
                if let Some(e) = mapped {
                    if let Some(tap) = &tap {
                        tap(&e);
                    }
                    sink(e);
                }
            }
        })
        .expect("spawn the live event pump");
}

/// The live player: the queue and worker from [`crate::player`] over
/// librespot. Returns the player and what its sink sees.
pub fn start(
    session: &Session,
    config: LiveConfig,
    on_change: impl Fn() + Send + 'static,
) -> (crate::player::Player, Arc<SinkStats>) {
    let stats = Arc::new(SinkStats::default());
    let (session, backend_stats) = (session.clone(), stats.clone());
    let tap = config.tap.clone();
    let player = crate::player::Player::start(
        move |sink| {
            let sink: EventSink = match tap {
                // Errors and unavailable tracks reported by the backend
                // itself go to the tap too
                Some(tap) => Box::new(move |e: BackendEvent| {
                    if matches!(e, BackendEvent::Error(_)) {
                        tap(&e);
                    }
                    sink(e)
                }),
                None => sink,
            };
            Box::new(LiveBackend::new(session, config, backend_stats, sink))
        },
        on_change,
    );
    (player, stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(frames: usize) -> AudioPacket {
        AudioPacket::Samples(vec![0.25; frames * NUM_CHANNELS as usize])
    }

    #[test]
    fn null_sink_keeps_real_time() {
        let mut sink = NullSink::new();
        let mut conv = Converter::new(None);
        sink.start().unwrap();
        let at = Instant::now();
        // 0.6 s of audio in 20 ms packets
        for _ in 0..30 {
            sink.write(samples(SAMPLE_RATE as usize / 50), &mut conv).unwrap();
        }
        let took = at.elapsed().as_secs_f64();
        // It may run NULL_LEAD ahead, and not much slower than real time
        assert!(took >= 0.6 - NULL_LEAD.as_secs_f64() - 0.02, "took {took}");
        assert!(took < 0.6 + 0.15, "took {took}");
        // After a stop, the clock starts over (paused time isn't owed)
        sink.stop().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        sink.start().unwrap();
        let at = Instant::now();
        sink.write(samples(SAMPLE_RATE as usize / 10), &mut conv).unwrap();
        assert!(at.elapsed() < Duration::from_millis(60));
    }

    #[test]
    fn guard_counts_and_silences() {
        struct Capture(Arc<Mutex<Vec<f64>>>);
        impl Sink for Capture {
            fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
                if let AudioPacket::Samples(s) = packet {
                    self.0.lock().unwrap().extend(s);
                }
                Ok(())
            }
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stats = Arc::new(SinkStats::default());
        let mut guard = GuardSink { inner: Box::new(Capture(seen.clone())), stats: stats.clone(), silent: true };
        let mut conv = Converter::new(None);
        guard.start().unwrap();
        guard.write(samples(441), &mut conv).unwrap();
        guard.stop().unwrap();
        assert_eq!(stats.frames.load(Ordering::Relaxed), 441);
        assert_eq!(stats.starts.load(Ordering::Relaxed), 1);
        assert_eq!(stats.peak(), 0.25, "the peak is measured before the guard");
        assert!(seen.lock().unwrap().iter().all(|&s| s == 0.0), "the device only got silence");
        assert!((stats.audio_seconds() - 0.01).abs() < 1e-9);
    }

    #[test]
    fn events_follow_the_current_request() {
        use librespot_core::SpotifyId;
        let mut r = Requests::default();
        let id = |s: &str| SpotifyUri::Track { id: SpotifyId::from_base62(s).unwrap() };
        let a = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
        let b = "spotify:track:7GhIk7Il098yCjg4BQjzvb";
        r.pending.push_back(a.into());
        assert!(map_event(PlayerEvent::PlayRequestIdChanged { play_request_id: 1 }, &mut r).is_none());
        let e = map_event(
            PlayerEvent::Playing { play_request_id: 1, track_id: id("4uLU6hMCjMI75M1A2tKUQC"), position_ms: 5 },
            &mut r,
        );
        assert_eq!(e, Some(BackendEvent::Playing { uri: a.into(), position_ms: 5 }));
        // A relinked track reports another id: the event still names what was asked for
        let e = map_event(
            PlayerEvent::PositionChanged {
                play_request_id: 1,
                track_id: id("7GhIk7Il098yCjg4BQjzvb"),
                position_ms: 900,
            },
            &mut r,
        );
        assert_eq!(e, Some(BackendEvent::Position { uri: a.into(), position_ms: 900 }));
        r.pending.push_back(b.into());
        map_event(PlayerEvent::PlayRequestIdChanged { play_request_id: 2 }, &mut r);
        // Late news about the old request is dropped
        assert!(map_event(
            PlayerEvent::EndOfTrack { play_request_id: 1, track_id: id("4uLU6hMCjMI75M1A2tKUQC") },
            &mut r
        )
        .is_none());
        let e = map_event(
            PlayerEvent::TimeToPreloadNextTrack { play_request_id: 2, track_id: id("7GhIk7Il098yCjg4BQjzvb") },
            &mut r,
        );
        assert_eq!(e, Some(BackendEvent::EndingSoon { uri: b.into() }));
        assert!(matches!(r.last, Some(BackendEvent::EndingSoon { .. })));
    }

    #[test]
    fn volume_maps_to_the_mixer() {
        assert_eq!(mixer_volume(0.0), 0);
        assert_eq!(mixer_volume(1.0), u16::MAX);
        assert_eq!(mixer_volume(2.0), u16::MAX);
        assert_eq!(mixer_volume(-1.0), 0);
    }
}

#[cfg(test)]
mod output_tests {
    use super::{is_installed_app, Output};
    use std::path::Path;

    #[test]
    fn only_the_installed_app_plays_without_markify_audio() {
        let installed = Path::new("/Applications/Markify.app/Contents/MacOS/markify");
        let home = Path::new("/Users/me/Applications/Markify.app/Contents/MacOS/markify");
        let bundle_only = Path::new("/Users/me/src/Markify/target/release/Markify.app/Contents/MacOS/markify");
        let cargo_run = Path::new("/Users/me/src/Markify/target/debug/markify");
        assert!(is_installed_app(installed));
        assert!(is_installed_app(home));
        assert!(!is_installed_app(bundle_only));
        assert!(!is_installed_app(cargo_run));
        assert_eq!(Output::decide(None, Some(installed)), Output::Device);
        assert_eq!(Output::decide(None, Some(bundle_only)), Output::Null);
        assert_eq!(Output::decide(None, Some(cargo_run)), Output::Null);
        assert_eq!(Output::decide(None, None), Output::Null);
        assert_eq!(Output::decide(Some("0"), Some(installed)), Output::Null);
        assert_eq!(Output::decide(Some("1"), Some(cargo_run)), Output::Device);
    }
}
