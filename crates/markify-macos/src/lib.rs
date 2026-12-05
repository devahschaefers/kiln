//! macOS Now Playing and the media keys, for Markify: what plays shows in
//! Control Center, on the lock screen and on AirPods, and the media keys
//! (F7–F9, headphone buttons, Control Center's buttons and scrubber) drive
//! the player. Independent of GPUI: the app feeds it from player events and
//! gets [`RemoteCommand`]s back.
//!
//! On other platforms everything here is a no-op with the same API.
//!
//! # Threads
//!
//! | Call | Thread |
//! |---|---|
//! | [`NowPlaying::new`], [`NowPlaying::with_channel`] | main (on macOS they return `None` on any other thread; elsewhere they always succeed and do nothing) |
//! | [`NowPlaying::update`], [`NowPlaying::clear`], dropping it | main (enforced: `NowPlaying` is neither `Send` nor `Sync`) |
//! | the `on_command` callback | runs on the main thread, called by macOS |
//! | the [`with_channel`](NowPlaying::with_channel) `Receiver` | any thread |
//! | [`TrackInfo`], [`Artwork::from_rgba`], [`Artwork::from_encoded`], [`entries`] | any thread |
//!
//! MediaPlayer's command center calls its handlers on the main thread, and
//! Markify keeps every MediaPlayer call there too, so there's never a
//! question of which thread last touched the info center. Encoding a cover
//! ([`Artwork::from_rgba`], a few ms) is the one costly step; do it off the
//! main thread when the cover arrives and hand the result to `update`.
//!
//! # Agents
//!
//! Registering takes the owner's media keys and shows in their Control
//! Center, so only the owner's live runs create a [`NowPlaying`]; agent runs
//! (fixtures, screenshots, tests) don't. The tests here build the info
//! dictionary but never hand it to the system.

use std::sync::Arc;

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub use mac::{info_dictionary, NowPlaying};

#[cfg(not(target_os = "macos"))]
mod other;
#[cfg(not(target_os = "macos"))]
pub use other::NowPlaying;

/// What the system asks the player to do
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    /// Seek to this position, in ms
    Seek(u32),
}

/// A cover, encoded (JPEG or PNG). Cheap to clone; two `Artwork`s are the
/// same when they share their bytes, so keep one per cover.
#[derive(Clone, Debug)]
pub struct Artwork(Arc<[u8]>);

impl Artwork {
    /// Bytes as fetched (Spotify's covers are JPEG)
    pub fn from_encoded(bytes: impl Into<Arc<[u8]>>) -> Artwork {
        Artwork(bytes.into())
    }

    /// A decoded cover (what Markify's artwork cache hands out), as PNG.
    /// A few ms for a 640 px cover: call it off the main thread.
    pub fn from_rgba(image: &image::RgbaImage) -> Option<Artwork> {
        let mut png = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(Artwork(png.into()))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn same(&self, other: &Artwork) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The song for Control Center. Build it from the player's current track;
/// leave `artwork` empty until the cover is in, then update again with it.
#[derive(Clone, Debug, Default)]
pub struct TrackInfo {
    /// Anything that tells songs apart (Markify passes the Spotify URI)
    pub id: String,
    pub title: String,
    /// Artist names joined the way the app shows them ("A, B")
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub artwork: Option<Artwork>,
}

/// One key of the now-playing dictionary (MediaPlayer's constant of the
/// same name)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// `MPMediaItemPropertyTitle`
    Title,
    /// `MPMediaItemPropertyArtist`
    Artist,
    /// `MPMediaItemPropertyAlbumTitle`
    AlbumTitle,
    /// `MPMediaItemPropertyPlaybackDuration`, seconds
    PlaybackDuration,
    /// `MPNowPlayingInfoPropertyElapsedPlaybackTime`, seconds
    ElapsedPlaybackTime,
    /// `MPNowPlayingInfoPropertyPlaybackRate`: 1 playing, 0 paused
    PlaybackRate,
    /// `MPNowPlayingInfoPropertyDefaultPlaybackRate`: always 1
    DefaultPlaybackRate,
    /// `MPNowPlayingInfoPropertyMediaType`: audio
    MediaType,
    /// `MPMediaItemPropertyArtwork`
    Artwork,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value<'a> {
    Text(&'a str),
    Number(f64),
    /// `MPNowPlayingInfoMediaType` (1 is audio)
    MediaType(usize),
    Artwork(&'a [u8]),
}

/// `MPNowPlayingInfoMediaTypeAudio`
pub const MEDIA_TYPE_AUDIO: usize = 1;

/// What macOS gets for a song at a position: the keys and values of the
/// now-playing dictionary, in a fixed order. Empty artist or album are left
/// out (Control Center shows the title alone better than a blank line), and
/// the elapsed time never passes the duration. Pure; any thread.
pub fn entries(info: &TrackInfo, position_ms: u32, playing: bool) -> Vec<(Key, Value<'_>)> {
    let mut out = vec![(Key::Title, Value::Text(&info.title))];
    if !info.artist.is_empty() {
        out.push((Key::Artist, Value::Text(&info.artist)));
    }
    if !info.album.is_empty() {
        out.push((Key::AlbumTitle, Value::Text(&info.album)));
    }
    let mut elapsed = position_ms as u64;
    if info.duration_ms > 0 {
        out.push((Key::PlaybackDuration, Value::Number(info.duration_ms as f64 / 1000.)));
        elapsed = elapsed.min(info.duration_ms);
    }
    out.push((Key::ElapsedPlaybackTime, Value::Number(elapsed as f64 / 1000.)));
    out.push((Key::PlaybackRate, Value::Number(if playing { 1. } else { 0. })));
    out.push((Key::DefaultPlaybackRate, Value::Number(1.)));
    out.push((Key::MediaType, Value::MediaType(MEDIA_TYPE_AUDIO)));
    if let Some(art) = &info.artwork {
        out.push((Key::Artwork, Value::Artwork(art.bytes())));
    }
    out
}

/// Whether a new snapshot is worth pushing. macOS runs the clock itself
/// from the elapsed time and rate, so a snapshot is due only when the song,
/// its details (title, artist, album, duration), its cover or play/pause
/// changed, or the position jumped (a seek) more than
/// [`Throttle::SLACK_MS`] from where that clock would be.
#[derive(Debug, Default)]
pub struct Throttle {
    last: Option<Snapshot>,
}

#[derive(Debug)]
struct Snapshot {
    id: String,
    /// Title, artist, album and duration, hashed
    details: u64,
    artwork: Option<Artwork>,
    playing: bool,
    position_ms: u32,
    at: std::time::Instant,
}

/// What Control Center shows of the song, besides the cover and the clock
fn details(info: &TrackInfo) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&info.title, &info.artist, &info.album, info.duration_ms).hash(&mut h);
    h.finish()
}

impl Throttle {
    pub const SLACK_MS: i128 = 1500;

    pub fn due(&mut self, info: &TrackInfo, position_ms: u32, playing: bool) -> bool {
        self.due_at(info, position_ms, playing, std::time::Instant::now())
    }

    fn due_at(&mut self, info: &TrackInfo, position_ms: u32, playing: bool, now: std::time::Instant) -> bool {
        let due = match &self.last {
            None => true,
            Some(s) => {
                let expected = if s.playing {
                    s.position_ms as i128 + now.duration_since(s.at).as_millis() as i128
                } else {
                    s.position_ms as i128
                };
                let same_art = match (&s.artwork, &info.artwork) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.same(b),
                    _ => false,
                };
                s.id != info.id
                    || s.details != details(info)
                    || !same_art
                    || s.playing != playing
                    || (expected - position_ms as i128).abs() > Self::SLACK_MS
            }
        };
        if due {
            self.last = Some(Snapshot {
                id: info.id.clone(),
                details: details(info),
                artwork: info.artwork.clone(),
                playing,
                position_ms,
                at: now,
            });
        }
        due
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn song() -> TrackInfo {
        TrackInfo {
            id: "spotify:track:x".into(),
            title: "A Song".into(),
            artist: "Someone, Another".into(),
            album: "An Album".into(),
            duration_ms: 200_000,
            artwork: None,
        }
    }

    #[test]
    fn entries_for_a_playing_song() {
        let info = song();
        let e = entries(&info, 61_500, true);
        assert_eq!(
            e,
            vec![
                (Key::Title, Value::Text("A Song")),
                (Key::Artist, Value::Text("Someone, Another")),
                (Key::AlbumTitle, Value::Text("An Album")),
                (Key::PlaybackDuration, Value::Number(200.)),
                (Key::ElapsedPlaybackTime, Value::Number(61.5)),
                (Key::PlaybackRate, Value::Number(1.)),
                (Key::DefaultPlaybackRate, Value::Number(1.)),
                (Key::MediaType, Value::MediaType(MEDIA_TYPE_AUDIO)),
            ]
        );
    }

    #[test]
    fn paused_blank_fields_and_overruns() {
        let mut info = song();
        info.artist.clear();
        info.album.clear();
        let e = entries(&info, 250_000, false);
        let keys: Vec<Key> = e.iter().map(|(k, _)| *k).collect();
        assert!(!keys.contains(&Key::Artist) && !keys.contains(&Key::AlbumTitle));
        assert!(e.contains(&(Key::PlaybackRate, Value::Number(0.))));
        assert!(e.contains(&(Key::ElapsedPlaybackTime, Value::Number(200.))), "clamped to the duration");
        // Unknown duration: no duration key, elapsed as is
        info.duration_ms = 0;
        let e = entries(&info, 5_000, true);
        assert!(!e.iter().any(|(k, _)| *k == Key::PlaybackDuration));
        assert!(e.contains(&(Key::ElapsedPlaybackTime, Value::Number(5.))));
    }

    #[test]
    fn artwork_goes_last_and_rgba_becomes_png() {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 90, 255]));
        let art = Artwork::from_rgba(&img).unwrap();
        assert_eq!(&art.bytes()[1..4], b"PNG");
        let mut info = song();
        info.artwork = Some(art.clone());
        let e = entries(&info, 0, true);
        assert_eq!(e.last(), Some(&(Key::Artwork, Value::Artwork(art.bytes()))));
        assert!(art.same(&art.clone()));
        assert!(!art.same(&Artwork::from_encoded(art.bytes().to_vec())));
    }

    #[test]
    fn throttle_pushes_only_changes() {
        let mut t = Throttle::default();
        let t0 = Instant::now();
        let mut info = song();
        assert!(t.due_at(&info, 0, true, t0));
        // Playing on as the system's clock expects
        assert!(!t.due_at(&info, 1_000, true, t0 + Duration::from_millis(1_000)));
        assert!(!t.due_at(&info, 2_100, true, t0 + Duration::from_millis(1_000)), "within the slack");
        // A seek
        assert!(t.due_at(&info, 60_000, true, t0 + Duration::from_millis(1_000)));
        // Paused, then nothing new while paused
        assert!(t.due_at(&info, 60_000, false, t0 + Duration::from_millis(1_100)));
        assert!(!t.due_at(&info, 60_000, false, t0 + Duration::from_secs(30)));
        // The cover came in
        info.artwork = Some(Artwork::from_encoded(vec![1, 2, 3]));
        assert!(t.due_at(&info, 60_000, false, t0 + Duration::from_secs(31)));
        assert!(!t.due_at(&info, 60_000, false, t0 + Duration::from_secs(31)));
        // Details that arrive later for the same song (metadata filled in)
        info.duration_ms = 0;
        assert!(t.due_at(&info, 60_000, false, t0 + Duration::from_secs(31)));
        info.duration_ms = 200_000;
        assert!(t.due_at(&info, 60_000, false, t0 + Duration::from_secs(31)), "the duration came in");
        info.album = "The Album, remastered".into();
        assert!(t.due_at(&info, 60_000, false, t0 + Duration::from_secs(31)), "the album changed");
        assert!(!t.due_at(&info, 60_000, false, t0 + Duration::from_secs(31)));
        // Another song
        info.id = "spotify:track:y".into();
        assert!(t.due_at(&info, 0, false, t0 + Duration::from_secs(32)));
        t.reset();
        assert!(t.due_at(&info, 0, false, t0 + Duration::from_secs(32)));
    }
}
