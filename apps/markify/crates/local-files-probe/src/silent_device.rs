//! The probe's device, all but its connection: takes Spotify's commands,
//! decodes the files without sound, and keeps the state to publish and the
//! findings. [`crate::live`] connects it to Spotify, and
//! [`crate::simulation`] to a pretend one.

use crate::cluster_facts;
use crate::findings::{Findings, ReceivedSong};
use crate::receiver::{PlayerAction, Receiver};
use librespot_core::dealer::protocol::Request;
use librespot_protocol::connect::{Cluster, PutStateReason, PutStateRequest};
use markify_local_files::player::{LocalPlayer, PlayerEvent};
use markify_local_files::silence::Silence;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

/// What Spotify has to be told after something happened
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum News {
    #[default]
    Nothing,
    StateChanged,
    /// Nothing plays here any more
    Stopped,
}

#[derive(Debug, Default)]
pub struct Happened {
    pub news: News,
    /// For the private log: they have names in them
    pub notes: Vec<String>,
}

/// The file decoding now, and which of the received songs it is
struct NowDecoding {
    song: usize,
    player: LocalPlayer,
}

pub struct SilentDevice<'a> {
    receiver: Receiver,
    pub findings: &'a mut Findings,
    decoding: Option<NowDecoding>,
    /// Spotify has shown this device as the active one since the last
    /// handoff. Until then, "another device is active" is only old news.
    shown_active: bool,
    last_facts: Vec<String>,
    /// Every player's events, with the song they are about
    events: UnboundedReceiver<(usize, PlayerEvent)>,
    tell: UnboundedSender<(usize, PlayerEvent)>,
}

impl<'a> SilentDevice<'a> {
    pub fn new(receiver: Receiver, findings: &'a mut Findings) -> SilentDevice<'a> {
        let (tell, events) = unbounded_channel();
        SilentDevice { receiver, findings, decoding: None, shown_active: false, last_facts: Vec::new(), events, tell }
    }

    pub fn is_active(&self) -> bool {
        self.receiver.is_active()
    }

    pub fn put_state(&self, reason: PutStateReason, now_ms: i64) -> PutStateRequest {
        self.receiver.put_state(reason, now_ms)
    }

    /// Where the player is, whatever the published state says
    pub fn player_position(&self) -> Option<Duration> {
        self.decoding.as_ref().map(|d| d.player.position())
    }

    /// The first value is the answer Spotify gets
    pub fn take_command(&mut self, request: Request, now_ms: i64) -> (bool, Happened) {
        let mut happened = Happened::default();
        let was_active = self.receiver.is_active();
        let mut outcome = self.receiver.receive(request, now_ms);
        if let Some(h) = &outcome.handoff {
            let state = if h.paused { "paused" } else { "playing" };
            happened.notes.push(format!("RECEIVED {} from {} (named by {:?}, at {} ms, {state})", h.song_uri, h.played_from.kind(), h.named_by, h.position_ms));
            self.findings.songs.push(ReceivedSong::new(h.clone(), outcome.file.clone()));
        }
        match outcome.action.take() {
            Some(PlayerAction::Load { file, position_ms, paused }) => {
                self.shown_active = false;
                // The old one stops before the new one starts
                self.settle();
                let song = self.findings.songs.len() - 1;
                let tell = self.tell.clone();
                let position = Duration::from_millis(position_ms.into());
                match LocalPlayer::start(&file.path, position, paused, Silence::default(), move |event| drop(tell.send((song, event)))) {
                    Ok(player) => self.decoding = Some(NowDecoding { song, player }),
                    Err(e) => {
                        self.receiver.stop();
                        outcome.accepted = false;
                        outcome.account += &format!("; it can't be played: {e:#}");
                        self.findings.songs[song].player_failed = true;
                        if was_active {
                            happened.news = News::Stopped;
                        }
                    }
                }
            }
            Some(action) => {
                if let Some(NowDecoding { player, .. }) = &self.decoding {
                    match action {
                        PlayerAction::Pause => player.pause(),
                        PlayerAction::Resume => player.resume(),
                        PlayerAction::Seek(to_ms) => player.seek(Duration::from_millis(to_ms.into())),
                        PlayerAction::Load { .. } => unreachable!("handled above"),
                    }
                }
            }
            None => {}
        }
        happened.notes.push(format!("{} -> {}", outcome.account, if outcome.accepted { "accepted" } else { "refused" }));
        if outcome.accepted {
            happened.news = News::StateChanged;
        }
        (outcome.accepted, happened)
    }

    /// Waits for the player to say something. Dropping the wait loses nothing.
    pub async fn next_player_event(&mut self) -> Happened {
        loop {
            let (song, event) = self.events.recv().await.expect("this holds a sender too");
            // One already stopped may have had something left to say
            if self.decoding.as_ref().is_some_and(|d| d.song == song) {
                return self.take_player_event(song, event);
            }
        }
    }

    fn take_player_event(&mut self, song: usize, event: PlayerEvent) -> Happened {
        let (note, news) = match event {
            PlayerEvent::Playing { position } => (format!("the player plays from {} ms", position.as_millis()), News::Nothing),
            PlayerEvent::Paused { position } => (format!("the player is paused at {} ms", position.as_millis()), News::Nothing),
            PlayerEvent::Ended => {
                self.findings.songs[song].played_to_end = true;
                ("the file played to its end".into(), News::Stopped)
            }
            PlayerEvent::Failed(why) => {
                self.findings.songs[song].player_failed = true;
                (format!("the file can't be played: {why}"), News::Stopped)
            }
        };
        Happened { news, notes: vec![note] }
    }

    /// To be called about once a second
    pub fn note_progress(&mut self) -> Option<&'static str> {
        let decoding = self.decoding.as_ref()?;
        let song = &mut self.findings.songs[decoding.song];
        let before = song.was_decoded();
        song.decoded_seconds = decoding.player.decoded().as_secs_f64();
        (song.was_decoded() && !before).then_some("DECODED: sound is coming out of the file (and is dropped)")
    }

    /// Spotify's word on every device, and on which one plays
    pub fn see(&mut self, cluster: &Cluster) -> Happened {
        let mut happened = Happened::default();
        self.findings.see(cluster);
        let facts = cluster_facts::describe(cluster, &self.findings.own_id);
        if facts != self.last_facts {
            happened.notes.extend(facts.iter().cloned());
            if self.findings.other_devices().next().is_none() {
                happened.notes.push("Spotify lists no other device. If your Spotify app is open, the browser signed in to another account: stop, run `local-files-probe forget`, and start again".into());
            }
            self.last_facts = facts;
        }
        if cluster.active_device_id == self.findings.own_id {
            self.shown_active = true;
        } else if self.shown_active && self.receiver.is_active() {
            happened.notes.push("playback has left the probe".into());
            happened.news = News::Stopped;
        }
        happened
    }

    /// Nothing plays here any more
    pub fn stop(&mut self) {
        self.receiver.stop();
        self.settle();
    }

    /// Ends the decoding, and keeps how much there was
    pub fn settle(&mut self) {
        if let Some(d) = self.decoding.take() {
            self.findings.songs[d.song].decoded_seconds = d.player.decoded().as_secs_f64();
        }
    }
}
