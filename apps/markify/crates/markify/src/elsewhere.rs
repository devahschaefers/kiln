//! "Playing on Kitchen": the account's playback on another device.
//!
//! With Spotify Connect the player's state is the account's: when the
//! owner plays on their phone or a speaker, the bar, Now Playing, lyrics
//! and the queue show that device's song and queue, and the transport
//! controls it, as Spotify's desktop app does. This names the device.

use crate::app::MarkifyApp;
use markify_core::connect::cluster::DeviceKind;
use markify_core::connect::Connect;
use markify_core::local_files::is_local;
use markify_core::player::DeviceChoice;

impl MarkifyApp {
    /// The device playing, when it isn't Markify's own
    pub fn playing_elsewhere(&self) -> Option<&DeviceChoice> {
        self.now.device.as_ref().filter(|d| !d.ours)
    }

    /// Whether a media key (AirPods, Control Center) may act: only on
    /// Markify's own playback. Another device's song, or nothing playing
    /// anywhere, stays as it is (a pair of AirPods connecting mustn't take
    /// the account's playback over). A local song plays without any device,
    /// and the simulated player (fixture runs) has none: the keys act on them.
    pub fn media_keys_reach(&self) -> bool {
        match &self.now.device {
            // Markify's own device, and it has played in this session: a
            // Markify paused since before (AirPods connecting send Play)
            // stays as it is
            Some(d) => d.ours && self.now.here,
            None => !self.spotify_connect || (self.now.here && self.now.track.as_ref().is_some_and(|t| is_local(&t.uri))),
        }
    }
}

/// The glyph for a kind of device
pub fn device_icon(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Computer => "icons/laptop.svg",
        DeviceKind::Phone => "icons/smartphone.svg",
        DeviceKind::Speaker => "icons/speaker.svg",
        DeviceKind::Tv => "icons/tv.svg",
        DeviceKind::Car => "icons/car.svg",
        DeviceKind::Console => "icons/gamepad-2.svg",
    }
}

/// `MARKIFY_REMOTE_FIXTURE=playing|paused|none|here|offline|episode|fixed`
/// (fixture runs only):
/// the player over a pretend Spotify (`connect::fake`) and a pretend
/// speaker. A phone called "Pixel 9" plays `album`'s third song, 37% in
/// (paused, for `paused`); or Markify itself plays it (`here`), with
/// `others[0]` queued and `others[1..]` as autoplay after the album; or
/// nothing plays anywhere (`none`). `offline`: the phone plays, then the
/// network goes away. `episode`: the phone plays a podcast episode, which
/// only the cluster describes. `fixed`: as `playing`, on a phone whose
/// volume can't be changed. Nothing leaves the process.
pub fn fixture_player(
    mode: &str,
    album: &markify_core::model::Album,
    others: &[markify_core::model::Track],
    resolve: markify_core::connect::Resolve,
) -> Option<(Connect, markify_core::connect::player::MakeSpeaker)> {
    use markify_core::connect::fake::{FakeSpeaker, FakeSpotify, PHONE_ID, SOLOIST_ID};
    use markify_core::connect::{link, Options};
    let (device, playing) = match mode {
        "playing" | "offline" | "episode" | "fixed" => (PHONE_ID, true),
        "paused" => (PHONE_ID, false),
        "here" => (SOLOIST_ID, true),
        "none" => ("", false),
        _ => return None,
    };
    let fake = FakeSpotify::new();
    for t in album.tracks.iter().chain(others) {
        fake.set_duration(&t.uri, t.duration_ms as i64);
    }
    fake.add_context(&album.uri, album.tracks.iter().map(|t| t.uri.clone()).collect());
    const SHOW: &str = "spotify:show:fixture";
    let episodes: Vec<String> = (1..=4).map(|i| format!("spotify:episode:fixture{i}")).collect();
    fake.add_context(SHOW, episodes.clone());
    for (i, e) in episodes.iter().enumerate() {
        fake.set_duration(e, 2_400_000);
        fake.describe(e, &[("title", &format!("Tidewater, part {}", i + 1)), ("album_title", "The Long Shore")]);
    }
    if mode == "fixed" {
        fake.fix_volume(PHONE_ID);
    }
    if mode == "here" {
        fake.set_autoplay(others.iter().skip(1).map(|t| t.uri.clone()).collect());
    }
    // The pretend server's clock stands still, so the shown position does too
    fake.freeze_clock(1_765_000_000_000);
    if !device.is_empty() {
        let t = album.tracks.get(2)?;
        if mode == "episode" {
            fake.play_on(device, SHOW, 2, 888_000, playing);
        } else {
            fake.play_on(device, &album.uri, 2, (t.duration_ms * 37 / 100) as i64, playing);
        }
        if let Some(q) = others.first().filter(|_| mode == "here") {
            fake.queue_from_outside(&q.uri);
        }
    }
    let c = Connect::start(std::sync::Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolve) });
    // Registered and the songs looked up before the first frame, so
    // screenshots don't race the controller
    let looked_up = mode != "episode";
    c.wait_for(std::time::Duration::from_secs(5), |s| {
        s.online
            && (device.is_empty() || s.cluster.as_ref().and_then(|c| c.active_playback()).is_some_and(|p| !looked_up || s.tracks.contains_key(&p.track.uri)))
    });
    if mode == "offline" {
        fake.set_unreachable(true);
        c.wait_for(std::time::Duration::from_secs(5), |s| !s.online);
    }
    // Renamed, the speaker is gone for a moment, as Soloist is
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    speaker.state.lock().unwrap_or_else(|e| e.into_inner()).volume = 0.7;
    speaker.comes_back_after(std::time::Duration::from_millis(1500));
    Some((c, speaker.make()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use markify_core::connect::cluster::DeviceKind;
    use markify_core::connect::Resolve;
    use markify_core::fixture::Fixture;
    use markify_core::model::{Album, Track};
    use markify_core::player::{Player, PlayerState};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn resolver(tracks: Vec<Track>) -> Resolve {
        Arc::new(move |uris: &[String]| tracks.iter().filter(|t| uris.contains(&t.uri)).cloned().collect())
    }

    fn songs() -> (Album, Vec<Track>) {
        let f = Fixture::generate(1);
        let a = f.albums.iter().find(|a| a.tracks.len() >= 4).expect("an album").clone();
        let others: Vec<Track> = f.albums.iter().filter(|b| b.uri != a.uri).flat_map(|b| b.tracks.clone()).take(4).collect();
        (a, others)
    }

    fn player(mode: &str) -> (Player, Album, Vec<Track>) {
        let (a, others) = songs();
        let all: Vec<Track> = a.tracks.iter().chain(&others).cloned().collect();
        let (connect, speaker) = fixture_player(mode, &a, &others, resolver(all)).unwrap();
        (markify_core::connect::player::start(connect, Some(speaker), || {}), a, others)
    }

    fn wait(p: &Player, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let s = p.state();
            if what(&s) {
                return s;
            }
            assert!(Instant::now() < until, "timed out: {s:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_phone_plays_the_third_song() {
        let (p, a, _) = player("paused");
        let s = wait(&p, |s| s.device.is_some());
        let d = s.device.as_ref().unwrap();
        assert_eq!((d.name.as_str(), d.kind, d.ours), ("Pixel 9", DeviceKind::Phone, false));
        assert_eq!(s.track.as_ref().unwrap(), &a.tracks[2]);
        assert_eq!((s.playing, s.position_ms()), (false, (a.tracks[2].duration_ms * 37 / 100) as u32));
        assert_eq!(s.upcoming.len(), a.tracks.len() - 3, "the phone's queue shows");
        p.shutdown(Duration::from_secs(2));
    }

    #[test]
    fn here_markify_plays_with_a_queued_song_and_autoplay() {
        let (p, a, others) = player("here");
        let s = wait(&p, |s| s.device.as_ref().is_some_and(|d| d.ours) && s.upcoming.first().is_some_and(|t| !t.name.is_empty()));
        assert!(s.playing);
        assert_eq!(s.upcoming[0], others[0]);
        assert_eq!((s.manual, s.autoplay), (1, 3));
        assert_eq!(s.editable, 1 + a.tracks.len() - 3);
        assert_eq!(s.volume, 0.7, "the speaker's volume");
        p.shutdown(Duration::from_secs(2));
    }

    #[test]
    fn none_and_unknown_modes() {
        let (p, _, _) = player("none");
        let s = wait(&p, |s| !s.devices.is_empty());
        assert!(s.track.is_none() && s.device.is_none());
        p.shutdown(Duration::from_secs(2));
        let (a, others) = songs();
        assert!(fixture_player("bogus", &a, &others, resolver(vec![])).is_none());
    }
}
