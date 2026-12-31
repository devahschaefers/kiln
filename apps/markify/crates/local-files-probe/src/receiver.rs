//! The receiving end of Spotify Connect, without the network: a command
//! comes in, and out come the answer, what the player should do, and the
//! player state to publish. [`crate::live`] carries these to and from
//! Spotify; the offline tests feed it commands of their own.
//!
//! It plays one local file at a time. Everything else (catalogue songs,
//! skipping, queues, shuffle) is refused, and said so.

use crate::findings::FileStatus;
use crate::handoff::{Handoff, NamedBy};
use crate::music_folder::{FileMatch, MusicFile, MusicFolder};
use librespot_core::dealer::protocol::{Command, Request};
use librespot_protocol::connect::{Device, DeviceInfo, MemberType, PutStateReason, PutStateRequest};
use librespot_protocol::player::{ContextPlayerOptions, PlayOrigin, PlayerState, ProvidedTrack, Suppressions};
use protobuf::{EnumOrUnknown, MessageField};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerAction {
    Load { file: MusicFile, position_ms: u32, paused: bool },
    Pause,
    Resume,
    Seek(u32),
}

/// What came of one command
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The answer Spotify gets
    pub accepted: bool,
    pub action: Option<PlayerAction>,
    /// The song the command handed over, playable here or not
    pub handoff: Option<Handoff>,
    /// Whether that song's file is here
    pub file: FileStatus,
    /// What happened, in words, for the evidence
    pub account: String,
}

impl Outcome {
    fn refused(account: impl Into<String>) -> Outcome {
        Outcome { accepted: false, action: None, handoff: None, file: FileStatus::NotLookedFor, account: account.into() }
    }

    fn done(action: PlayerAction, account: impl Into<String>) -> Outcome {
        Outcome { accepted: true, action: Some(action), ..Outcome::refused(account) }
    }
}

pub struct Receiver {
    device: DeviceInfo,
    session_id: String,
    music: Option<MusicFolder>,
    /// Present while this is the account's active device
    playing: Option<PlayerState>,
    started_playing_at: i64,
    last_command: Option<(u32, String)>,
}

impl Receiver {
    pub fn new(device: DeviceInfo, session_id: String, music: Option<MusicFolder>) -> Receiver {
        Receiver { device, session_id, music, playing: None, started_playing_at: 0, last_command: None }
    }

    pub fn is_active(&self) -> bool {
        self.playing.is_some()
    }

    pub fn receive(&mut self, request: Request, now_ms: i64) -> Outcome {
        let endpoint = request.command.to_string();
        let outcome = match &request.command {
            Command::Transfer(transfer) => match &transfer.data {
                Some(state) => self.take_over(Handoff::from_transfer(state, now_ms), "transfer", now_ms),
                None => Outcome::refused("a transfer came without any data"),
            },
            Command::Play(play) => self.take_over(Handoff::from_play(play), "play", now_ms),
            Command::Pause(_) => self.set_paused(true, now_ms),
            Command::Resume(_) => self.set_paused(false, now_ms),
            Command::SeekTo(seek) => self.seek(seek.value, now_ms),
            _ => Outcome::refused(format!("{endpoint}: the probe doesn't do this")),
        };
        if outcome.accepted {
            self.last_command = Some((request.message_id, request.sent_by_device_id));
        }
        outcome
    }

    fn take_over(&mut self, handoff: Option<Handoff>, command: &str, now_ms: i64) -> Outcome {
        let Some(handoff) = handoff else { return Outcome::refused(format!("a {command} came that names no song")) };
        let refused_with = |file: FileStatus, why: String| Outcome { handoff: Some(handoff.clone()), file, ..Outcome::refused(format!("a {command} came: {why}")) };
        let refused = |why: String| refused_with(FileStatus::NotLookedFor, why);
        if !handoff.is_local_file() {
            return refused("its song isn't a local file, and the probe plays nothing else".into());
        }
        let Some(music) = &self.music else { return refused("a local file. No --music folder was given, so it wasn't looked for".into()) };
        let found = music.find(&handoff.song_uri);
        let (file, status, how) = match found {
            FileMatch::Exact(file) => (file.clone(), FileStatus::Exact, "its URI is the file's to the letter".to_string()),
            FileMatch::ByTags { file, differences } => {
                let details = differences.iter().map(|d| d.detail.as_str()).collect::<Vec<_>>().join("; ");
                (file.clone(), FileStatus::ByTags(differences.iter().map(|d| d.part).collect()), format!("matched by tags ({details})"))
            }
            FileMatch::Ambiguous(files) => return refused_with(FileStatus::Ambiguous, format!("a local file, and {} files here fit it", files.len())),
            FileMatch::Missing => {
                let near = music.same_title(&handoff.song_uri).iter().map(|n| format!(". {n}")).collect::<String>();
                return refused_with(FileStatus::Missing, format!("a local file, and no file here fits it{near}"));
            }
            FileMatch::NotALocalUri => return refused_with(FileStatus::Missing, "a local file whose URI can't be read".into()),
        };
        if let Some(why) = &file.unplayable {
            return refused_with(FileStatus::Unplayable, format!("the file is here ({how}), but {why}"));
        }
        // A song that ran out on the way starts at its last moment
        let position_ms = handoff.position_ms.min((file.seconds * 1000).saturating_sub(1) as u32);
        self.playing = Some(self.state_for(&handoff, &file, position_ms, now_ms));
        self.started_playing_at = now_ms;
        let account = format!("a {command} came: {} is here; {how}", file.path.display());
        let action = PlayerAction::Load { file, position_ms, paused: handoff.paused };
        Outcome { handoff: Some(handoff), file: status, ..Outcome::done(action, account) }
    }

    fn state_for(&self, handoff: &Handoff, file: &MusicFile, position_ms: u32, now_ms: i64) -> PlayerState {
        let provider = if handoff.named_by == NamedBy::Queue { "queue" } else { "context" };
        let mut track = ProvidedTrack {
            // Spotify's own spelling, so its apps and playlists know the song
            uri: handoff.song_uri.clone(),
            uid: handoff.song_uid.clone(),
            provider: provider.into(),
            ..Default::default()
        };
        track.metadata.insert("title".into(), file.title.clone());
        let context_uri = handoff.played_from.uri().unwrap_or("spotify:unknown").to_string();
        let mut state = PlayerState {
            context_url: format!("context://{context_uri}"),
            context_uri,
            track: MessageField::some(track),
            session_id: self.session_id.clone(),
            position_as_of_timestamp: i64::from(position_ms),
            timestamp: now_ms,
            duration: (file.seconds * 1000) as i64,
            is_system_initiated: true,
            play_origin: MessageField::some(PlayOrigin::new()),
            suppressions: MessageField::some(Suppressions::new()),
            options: MessageField::some(ContextPlayerOptions::new()),
            ..Default::default()
        };
        mark_paused(&mut state, handoff.paused);
        state
    }

    fn set_paused(&mut self, paused: bool, now_ms: i64) -> Outcome {
        let command = if paused { "pause" } else { "resume" };
        let Some(state) = &mut self.playing else { return Outcome::refused(format!("{command}: nothing is playing here")) };
        run_forward(state, now_ms);
        mark_paused(state, paused);
        Outcome::done(if paused { PlayerAction::Pause } else { PlayerAction::Resume }, command)
    }

    fn seek(&mut self, position_ms: u32, now_ms: i64) -> Outcome {
        let Some(state) = &mut self.playing else { return Outcome::refused("seek: nothing is playing here") };
        state.position_as_of_timestamp = i64::from(position_ms).min(state.duration);
        state.timestamp = now_ms;
        Outcome::done(PlayerAction::Seek(position_ms), format!("seek to {position_ms} ms"))
    }

    /// Another device took over, or the file ended or wouldn't play
    pub fn stop(&mut self) {
        self.playing = None;
    }

    /// The whole state, as every `PUT /connect-state/v1/devices/<id>` sends it
    pub fn put_state(&self, reason: PutStateReason, now_ms: i64) -> PutStateRequest {
        let state = self.playing.clone().unwrap_or_else(|| PlayerState {
            session_id: self.session_id.clone(),
            is_system_initiated: true,
            playback_speed: 1.,
            ..Default::default()
        });
        let (last_command_message_id, last_command_sent_by_device_id) = self.last_command.clone().unwrap_or_default();
        PutStateRequest {
            member_type: EnumOrUnknown::new(MemberType::CONNECT_STATE),
            put_state_reason: EnumOrUnknown::new(reason),
            is_active: self.is_active(),
            started_playing_at: if self.is_active() { self.started_playing_at as u64 } else { 0 },
            client_side_timestamp: now_ms as u64,
            last_command_message_id,
            last_command_sent_by_device_id,
            device: MessageField::some(Device {
                device_info: MessageField::some(self.device.clone()),
                player_state: MessageField::some(state),
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

/// The flags librespot-connect sends (`set_status`): Spotify's apps want
/// playing and buffering set as well while a song is paused
fn mark_paused(state: &mut PlayerState, paused: bool) {
    state.is_playing = true;
    state.is_paused = paused;
    state.is_buffering = paused;
    state.playback_speed = if paused { 0. } else { 1. };
}

fn run_forward(state: &mut PlayerState, now_ms: i64) {
    if !state.is_paused {
        state.position_as_of_timestamp = (state.position_as_of_timestamp + (now_ms - state.timestamp).max(0)).min(state.duration);
    }
    state.timestamp = now_ms;
}
