//! Plays one local file without sound: librespot's player reads and decodes
//! it at normal speed into Markify's null sink. There is no code path from
//! here to an audio device.

use crate::music_folder::MusicFile;
use anyhow::{anyhow, Context, Result};
use librespot_core::{Session, SpotifyUri};
use librespot_playback::audio_backend::{Sink, SinkResult};
use librespot_playback::config::PlayerConfig;
use librespot_playback::convert::Converter;
use librespot_playback::decoder::AudioPacket;
use librespot_playback::mixer::NoOpVolume;
use librespot_playback::player::{Player, PlayerEventChannel};
use librespot_playback::{NUM_CHANNELS, SAMPLE_RATE};
use markify_core::live_player::NullSink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub struct SilentPlayer {
    player: Arc<Player>,
    decoded_frames: Arc<AtomicU64>,
    _only_this_file: OneFileFolder,
}

impl SilentPlayer {
    /// Starts `file`. `session` needn't be signed in: local files use
    /// nothing from it.
    pub fn start(session: Session, file: &MusicFile, position_ms: u32, paused: bool) -> Result<SilentPlayer> {
        if let Some(why) = &file.unplayable {
            return Err(anyhow!("{why}"));
        }
        let uri = SpotifyUri::from_uri(&file.librespot_uri).map_err(|e| anyhow!("librespot can't read its own URI for the file: {e}"))?;
        let only_this_file = OneFileFolder::holding(file)?;
        let config = PlayerConfig { local_file_directories: vec![only_this_file.path.clone()], ..Default::default() };
        let decoded_frames = Arc::new(AtomicU64::new(0));
        let sink = CountingNullSink { null: NullSink::new(), decoded_frames: decoded_frames.clone() };
        let player = Player::new(config, session, Box::new(NoOpVolume), move || Box::new(sink));
        player.load(uri, !paused, position_ms);
        Ok(SilentPlayer { player, decoded_frames, _only_this_file: only_this_file })
    }

    pub fn events(&self) -> PlayerEventChannel {
        self.player.get_player_event_channel()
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

    /// How much audio has come out of the file so far
    pub fn decoded_seconds(&self) -> f64 {
        self.decoded_frames.load(Ordering::Relaxed) as f64 / f64::from(SAMPLE_RATE)
    }
}

/// A folder of the probe's own with one entry, a link to the chosen file.
///
/// librespot's player indexes whole folders, following every link
/// (`local_file.rs`, `visit_dir`). Given the person's folder it could leave
/// it, go round in circles, stop at a broken file, or play another file with
/// the same tags. Given this one it can only play the file that was matched.
struct OneFileFolder {
    path: PathBuf,
}

impl OneFileFolder {
    fn holding(file: &MusicFile) -> Result<OneFileFolder> {
        use std::os::unix::fs::DirBuilderExt;
        static MADE: AtomicU64 = AtomicU64::new(0);
        let original = file.path.canonicalize().with_context(|| format!("finding {}", file.path.display()))?;
        let extension = original.extension().and_then(|e| e.to_str()).unwrap_or_default();
        let name = format!("local-files-probe-{}-{}-{}", std::process::id(), crate::evidence::now_ms(), MADE.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        // Fails if it's there already: it has to be ours
        std::fs::DirBuilder::new().mode(0o700).create(&path).context("making a folder for the player")?;
        let folder = OneFileFolder { path };
        std::os::unix::fs::symlink(&original, folder.path.join(format!("song.{extension}"))).context("linking the file for the player")?;
        Ok(folder)
    }
}

impl Drop for OneFileFolder {
    fn drop(&mut self) {
        // Removes the link, not the song: it doesn't follow links
        let _ = std::fs::remove_dir_all(&self.path);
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
