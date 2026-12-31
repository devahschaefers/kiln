//! Plays a local file without sound: librespot's player reads and decodes
//! it at normal speed into Markify's null sink. There is no code path from
//! here to an audio device.

use crate::music_folder::MusicFile;
use anyhow::{anyhow, Result};
use librespot_core::{Session, SpotifyUri};
use librespot_playback::audio_backend::{Sink, SinkResult};
use librespot_playback::config::PlayerConfig;
use librespot_playback::convert::Converter;
use librespot_playback::decoder::AudioPacket;
use librespot_playback::mixer::NoOpVolume;
use librespot_playback::player::{Player, PlayerEventChannel};
use librespot_playback::{NUM_CHANNELS, SAMPLE_RATE};
use markify_core::live_player::NullSink;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub struct SilentPlayer {
    player: Arc<Player>,
    decoded_frames: Arc<AtomicU64>,
}

impl SilentPlayer {
    /// `session` needn't be signed in: local files use nothing from it
    pub fn new(session: Session, music_root: &Path) -> SilentPlayer {
        let config = PlayerConfig { local_file_directories: vec![music_root.to_path_buf()], ..Default::default() };
        let decoded_frames = Arc::new(AtomicU64::new(0));
        let sink = CountingNullSink { null: NullSink::new(), decoded_frames: decoded_frames.clone() };
        let player = Player::new(config, session, Box::new(NoOpVolume), move || Box::new(sink));
        SilentPlayer { player, decoded_frames }
    }

    pub fn events(&self) -> PlayerEventChannel {
        self.player.get_player_event_channel()
    }

    pub fn load(&self, file: &MusicFile, position_ms: u32, paused: bool) -> Result<()> {
        if let Some(why) = &file.unplayable {
            return Err(anyhow!("{why}"));
        }
        let uri = SpotifyUri::from_uri(&file.librespot_uri).map_err(|e| anyhow!("librespot can't read its own URI for the file: {e}"))?;
        self.player.load(uri, !paused, position_ms);
        Ok(())
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) {
        self.player.play();
    }

    pub fn seek(&self, position_ms: u32) {
        self.player.seek(position_ms);
    }

    pub fn stop(&self) {
        self.player.stop();
    }

    /// How much audio has come out of files so far
    pub fn decoded_seconds(&self) -> f64 {
        self.decoded_frames.load(Ordering::Relaxed) as f64 / f64::from(SAMPLE_RATE)
    }
}

/// Markify's null sink, counting what it drops
struct CountingNullSink {
    null: NullSink,
    decoded_frames: Arc<AtomicU64>,
}

impl Sink for CountingNullSink {
    fn start(&mut self) -> SinkResult<()> {
        self.null.start()
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.null.stop()
    }

    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        if let AudioPacket::Samples(samples) = &packet {
            self.decoded_frames.fetch_add((samples.len() / usize::from(NUM_CHANNELS)) as u64, Ordering::Relaxed);
        }
        self.null.write(packet, converter)
    }
}
