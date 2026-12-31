//! `simulate`: the whole handoff with nobody at the keyboard. The probe's
//! real device, with its real file search and decoder, against a
//! [`SimulatedSpotify`], on made-up music, in real time. No account, network
//! or audio device.

use crate::announcement::{device_id, device_info, Variant};
use crate::evidence::now_ms;
use crate::findings::{report, FileStatus, Findings};
use crate::receiver::Receiver;
use crate::silent_device::{Happened, News, SilentDevice};
use crate::simulated_spotify::{Row, SimulatedSpotify, DESKTOP, PLAYLIST};
use anyhow::{Context, Result};
use librespot_core::dealer::protocol::Request;
use librespot_protocol::connect::{ClusterUpdate, PutStateReason};
use markify_local_files::music_folder::MusicFolder;
use markify_local_files::synthetic::{write_m4a, write_mp3, Ears, SongTags};
use protobuf::Message;
use std::path::Path;
use std::time::Duration;

/// How far the player and Spotify's progress bar may be apart
const IN_STEP_MS: i64 = 250;
/// How long a transfer is on its way
const TRANSFER_TAKES: Duration = Duration::from_millis(200);

/// Spotify's spellings, written out by hand and not taken from the files
const CATALOGUE_SONG: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
const MONO_MP3: &str = "spotify:local:The+Fixtures:Home+Tape:Caf%C3%A9+Song:6";
/// Other escapes, an accent on its own, and a second too long
const M4A_AT_48_KHZ: &str = "spotify:local:Zo%65%CC%88:Home%20Tape:Song%3a%20Two:6";
const NO_SUCH_FILE: &str = "spotify:local:Gone::Lost%20Song:100";
const TWO_FILES: &str = "spotify:local:The+Fixtures:Home+Tape:Twins:4";
const SONGS: [&str; 6] = [CATALOGUE_SONG, MONO_MP3, M4A_AT_48_KHZ, NO_SUCH_FILE, TWO_FILES, MONO_MP3];

#[derive(Clone, Debug)]
pub struct Check {
    pub what: String,
    pub passed: bool,
}

/// Takes about ten seconds
pub fn simulate() -> Result<Vec<Check>> {
    let folder = tempfile::tempdir().context("making a folder for the made-up music")?;
    write_music(folder.path());
    let music = MusicFolder::read(folder.path())?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build()?;
    let mut checks = Vec::new();
    control_run(&mut checks)?;
    runtime.block_on(local_files_run(&music, &mut checks))?;
    Ok(checks)
}

fn write_music(folder: &Path) {
    let tags = |artist, title| Some(SongTags { artist, album: "Home Tape", title });
    write_mp3(&folder.join("one.mp3"), tags("The Fixtures", "Café Song"), 6.2, 44_100, Ears::Mono);
    write_m4a(&folder.join("two.m4a"), tags("Zoë", "Song: Two"), 5.1, 48_000);
    for name in ["twin.mp3", "other twin.mp3"] {
        write_mp3(&folder.join(name), tags("The Fixtures", "Twins"), 4.2, 44_100, Ears::Stereo);
    }
}

/// The probe that doesn't list `audio/local`
fn control_run(checks: &mut Vec<Check>) -> Result<()> {
    let mut findings = Findings::new(Variant::StreamsOnly);
    let mut run = Run::start(Variant::StreamsOnly, None, &mut findings, checks)?;
    run.spotify.play_on_desktop(1, 0, now_ms());
    run.check("the control's row is greyed out while a local song plays", run.spotify.row(&run.id) == Some(Row::GreyedOut));
    let clicked = run.spotify.choose(&run.id, now_ms());
    run.check("a greyed-out row sends nothing", clicked.is_none());
    let forced = run.spotify.transfer(now_ms());
    let accepted = run.send(&forced)?;
    run.check("the control refuses the song if it's sent all the same", !accepted && run.spotify.active_device() == DESKTOP);
    run.spotify.play_on_desktop(0, 0, now_ms());
    run.check("its row is selectable while a catalogue song plays", run.spotify.row(&run.id) == Some(Row::Selectable));
    Ok(())
}

async fn local_files_run(music: &MusicFolder, checks: &mut Vec<Check>) -> Result<()> {
    let mut findings = Findings::new(Variant::TakesLocalFiles);
    let mut run = Run::start(Variant::TakesLocalFiles, Some(music), &mut findings, checks)?;
    let id = run.id.clone();
    let playlist_before = run.spotify.stored_playlist().to_vec();

    // The mono MP3, a second in, to the probe
    run.spotify.play_on_desktop(1, 1_000, now_ms());
    run.check("the probe's row is selectable while a local song plays", run.spotify.row(&id) == Some(Row::Selectable));
    let transfer = run.spotify.choose(&id, now_ms()).context("the row can't be clicked")?;
    tokio::time::sleep(TRANSFER_TAKES).await;
    let accepted = run.send(&transfer)?;
    run.check("the mono MP3 is handed over", accepted && run.spotify.active_device() == id);
    run.check("its file is found, though Spotify's URI has no path", run.last_song_file() == Some(FileStatus::Exact));
    run.shows_song("Spotify shows the same song, playlist entry, title and length", 1, "Café Song", 6_200);
    run.check("it goes on from where it was, transfer time included", (1_200..1_500).contains(&run.spotify.position_ms(now_ms())));
    run.go_on_for(Duration::from_millis(1_300)).await?;
    run.in_step("the player and Spotify's progress bar agree while it plays");
    run.check("sound comes out of the MP3", run.device.findings.songs.last().is_some_and(|s| s.was_decoded()));

    let pause = run.spotify.press("pause");
    let accepted = run.send(&pause)?;
    run.go_on_for(Duration::from_millis(300)).await?;
    let held_at = run.device.player_position();
    run.go_on_for(Duration::from_millis(400)).await?;
    run.check("pause: Spotify shows it paused, and the player holds still", accepted && run.spotify.state().is_paused && run.device.player_position() == held_at);
    run.in_step("both stopped at the same place");

    let seek = run.spotify.seek(3_000);
    let accepted = run.send(&seek)?;
    run.go_on_for(Duration::from_millis(100)).await?;
    run.check(
        "seek while paused: both are at 3 s, still paused",
        accepted && run.spotify.position_ms(now_ms()) == 3_000 && run.device.player_position() == Some(Duration::from_secs(3)) && run.spotify.state().is_paused,
    );
    let resume = run.spotify.press("resume");
    let accepted = run.send(&resume)?;
    run.go_on_for(Duration::from_millis(500)).await?;
    run.check("resume: Spotify shows it playing on", accepted && !run.spotify.state().is_paused && run.spotify.position_ms(now_ms()) >= 3_500);
    run.in_step("both went on from there");

    let next = run.spotify.press("skip_next");
    let accepted = run.send(&next)?;
    run.check("a skip, which the probe can't do, is refused and changes nothing", !accepted && run.spotify.active_device() == id);

    // Back to the desktop app
    let left_at = run.spotify.position_ms(now_ms());
    run.spotify.take_back(now_ms());
    run.hear_from_spotify()?;
    let went_on_at = run.spotify.position_ms(now_ms());
    run.check("handed back: the desktop app goes on at the same place", run.spotify.active_device() == DESKTOP && (left_at..left_at + 100).contains(&went_on_at));
    run.check("and the probe has stopped", !run.device.is_active() && run.device.player_position().is_none());

    // The M4A by a play command, to its end
    let transfer = run.spotify.transfer(now_ms());
    run.send(&transfer)?;
    let play = run.spotify.play(2);
    let accepted = run.send(&play)?;
    run.check("a play command starts the 48 kHz M4A from the same playlist", accepted && matches!(run.last_song_file(), Some(FileStatus::ByTags(_))));
    run.shows_song("Spotify keeps its own spelling of that song's URI", 2, "Song: Two", 5_100);
    run.go_on_for(Duration::from_millis(600)).await?;
    run.in_step("the player keeps 48 kHz time");
    let seek = run.spotify.seek(4_000);
    run.send(&seek)?;
    run.go_on_for(Duration::from_millis(500)).await?;
    run.check("seek while playing: it isn't over early", run.device.is_active());
    run.in_step("both went there");
    run.go_on_for(Duration::from_millis(1_100)).await?;
    let ended = run.device.findings.songs.last().is_some_and(|s| s.played_to_end);
    run.check("at its end the probe says that nothing plays there", ended && !run.device.is_active() && run.spotify.active_device().is_empty());

    // What can't be played leaves everything as it was
    for (index, file, what) in [
        (0, FileStatus::NotLookedFor, "a catalogue song is refused"),
        (3, FileStatus::Missing, "a local song without a file here is refused"),
        (4, FileStatus::Ambiguous, "a local song that fits two files is refused, not guessed at"),
    ] {
        run.spotify.play_on_desktop(index, 0, now_ms());
        let transfer = run.spotify.choose(&id, now_ms()).context("the row can't be clicked")?;
        let accepted = run.send(&transfer)?;
        run.check(&format!("{what}, and goes on playing on the desktop"), !accepted && run.last_song_file() == Some(file) && run.spotify.active_device() == DESKTOP);
    }
    // The same song twice in one playlist
    run.spotify.play_on_desktop(5, 0, now_ms());
    let transfer = run.spotify.choose(&id, now_ms()).context("the row can't be clicked")?;
    run.send(&transfer)?;
    run.shows_song("a song that's in the playlist twice keeps its place", 5, "Café Song", 6_200);
    let refused = run.spotify.play(3);
    let accepted = run.send(&refused)?;
    run.go_on_for(Duration::from_millis(200)).await?;
    run.check("asked for one it can't play, the probe keeps playing the one it has", !accepted && run.device.is_active() && run.spotify.state().track.uri == MONO_MP3);

    let stored = librespot_protocol::playlist4_external::SelectedListContent::parse_from_bytes(run.spotify.stored_playlist())?;
    let uris: Vec<String> = markify_core::api::playlists::parse_playlist(PLAYLIST, &stored).items.into_iter().map(|i| i.uri).collect();
    let is_unchanged = run.spotify.stored_playlist() == playlist_before && uris == SONGS;
    run.check("the playlist still has every song, local or not, in its place", is_unchanged);
    run.device.stop();
    drop(run);

    let told = report(std::slice::from_ref(&findings), None).to_string();
    let is_nameless = ["Fixtures", "Caf", "Song", "Tape", "spotify:"].iter().all(|name| !told.contains(name));
    checks.push(Check { what: "the report of all this has no names in it".into(), passed: is_nameless });
    Ok(())
}

/// The probe's device and the pretend Spotify, joined by bytes
struct Run<'a> {
    spotify: SimulatedSpotify,
    device: SilentDevice<'a>,
    id: String,
    checks: &'a mut Vec<Check>,
}

impl<'a> Run<'a> {
    fn start(variant: Variant, music: Option<&MusicFolder>, findings: &'a mut Findings, checks: &'a mut Vec<Check>) -> Result<Run<'a>> {
        let id = device_id("simulation", variant);
        findings.own_id = id.clone();
        findings.registered = true;
        let receiver = Receiver::new(device_info(variant, &id, "made-up-client"), "made-up-session".into(), music.cloned());
        let mut run = Run { spotify: SimulatedSpotify::with_playlist(&SONGS), device: SilentDevice::new(receiver, findings), id, checks };
        run.publish(PutStateReason::NEW_DEVICE)?;
        Ok(run)
    }

    fn check(&mut self, what: &str, passed: bool) {
        self.checks.push(Check { what: what.into(), passed });
    }

    /// The answer Spotify gets to a command
    fn send(&mut self, command: &str) -> Result<bool> {
        let request: Request = serde_json::from_str(command).context("librespot can't read the command")?;
        let (accepted, happened) = self.device.take_command(request, now_ms());
        self.tell_spotify(happened)?;
        Ok(accepted)
    }

    fn tell_spotify(&mut self, happened: Happened) -> Result<()> {
        match happened.news {
            News::Nothing => Ok(()),
            News::StateChanged => self.publish(PutStateReason::PLAYER_STATE_CHANGED),
            News::Stopped => {
                self.device.stop();
                self.spotify.receive_inactive(&self.id);
                self.hear_from_spotify()
            }
        }
    }

    fn publish(&mut self, reason: PutStateReason) -> Result<()> {
        self.spotify.receive_state(&self.device.put_state(reason, now_ms()).write_to_bytes()?)?;
        self.hear_from_spotify()
    }

    fn hear_from_spotify(&mut self) -> Result<()> {
        let update = ClusterUpdate::parse_from_bytes(&self.spotify.cluster_update())?;
        let happened = self.device.see(&update.cluster.unwrap_or_default());
        if happened.news == News::Stopped {
            self.device.stop();
            self.spotify.receive_inactive(&self.id);
        }
        Ok(())
    }

    async fn go_on_for(&mut self, time: Duration) -> Result<()> {
        let until = tokio::time::Instant::now() + time;
        while let Ok(happened) = tokio::time::timeout_at(until, self.device.next_player_event()).await {
            self.tell_spotify(happened)?;
        }
        self.device.note_progress();
        Ok(())
    }

    fn last_song_file(&self) -> Option<FileStatus> {
        self.device.findings.songs.last().map(|s| s.file.clone())
    }

    /// Whether what the probe published is the playlist's entry at `index`
    fn shows_song(&mut self, what: &str, index: usize, title: &str, length_ms: i64) {
        let state = self.spotify.state();
        let track = state.track.clone().unwrap_or_default();
        let is_same = track.uri == SONGS[index]
            && track.uid == format!("{:016x}", index + 1)
            && track.metadata.get("title").map(String::as_str) == Some(title)
            && state.context_uri == PLAYLIST
            && (state.duration - length_ms).abs() < 60;
        self.check(what, is_same);
    }

    fn in_step(&mut self, what: &str) {
        let shown = self.spotify.position_ms(now_ms());
        let apart = self.device.player_position().map(|p| (p.as_millis() as i64 - shown).abs());
        self.check(what, apart.is_some_and(|ms| ms <= IN_STEP_MS));
    }
}
