//! A pretend Spotify, for testing the probe's half of a handoff offline: a
//! desktop app playing a playlist, its device list, and the servers between
//! it and the probe. It speaks the bytes of the real protocol, as librespot
//! defines them: commands as the dealer's JSON, states as protobuf.
//!
//! What it does with them is this file's guess at Spotify, not a record of
//! it. Above all, which rows it greys out ([`SimulatedSpotify::row`]) is
//! the very thing only a live run can show.

use crate::announcement::LOCAL_FILES;
use base64::prelude::{Engine, BASE64_STANDARD};
use librespot_protocol::connect::{Capabilities, Cluster, ClusterUpdate, DeviceInfo, PutStateRequest};
use librespot_protocol::context_track::ContextTrack;
use librespot_protocol::player::{PlayerState, ProvidedTrack};
use librespot_protocol::playlist4_external::{Item, ItemAttributes, SelectedListContent};
use librespot_protocol::transfer_state::TransferState;
use protobuf::{Message, MessageField};
use serde_json::{json, Value};

pub const DESKTOP: &str = "a-made-up-desktop";
pub const PLAYLIST: &str = "spotify:playlist:37i9dQZF1DX0000000made";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Selectable,
    GreyedOut,
}

pub struct SimulatedSpotify {
    /// The playlist as Spotify's servers store it
    stored_playlist: Vec<u8>,
    songs: Vec<ContextTrack>,
    cluster: Cluster,
    commands_sent: u32,
}

impl SimulatedSpotify {
    /// The desktop app is open, and nothing plays
    pub fn with_playlist(uris: &[&str]) -> SimulatedSpotify {
        let songs: Vec<ContextTrack> = uris.iter().enumerate().map(|(i, uri)| song(uri, &format!("{:016x}", i + 1))).collect();
        let mut playlist = SelectedListContent::new();
        let contents = playlist.contents.mut_or_insert_default();
        contents.set_pos(0);
        contents.set_truncated(false);
        contents.items = songs
            .iter()
            .enumerate()
            .map(|(i, song)| {
                let attributes = ItemAttributes { item_id: Some((i as u64 + 1).to_be_bytes().to_vec()), ..Default::default() };
                Item { uri: song.uri.clone(), attributes: MessageField::some(attributes), ..Default::default() }
            })
            .collect();
        let desktop = DeviceInfo {
            device_id: DESKTOP.into(),
            name: "Pretend desktop app".into(),
            can_play: true,
            capabilities: MessageField::some(Capabilities {
                can_be_player: true,
                supported_types: ["audio/track", "audio/episode", LOCAL_FILES].map(String::from).to_vec(),
                ..Default::default()
            }),
            ..Default::default()
        };
        SimulatedSpotify {
            stored_playlist: playlist.write_to_bytes().expect("every required field is set"),
            songs,
            cluster: Cluster { device: [(DESKTOP.to_string(), desktop)].into_iter().collect(), ..Default::default() },
            commands_sent: 0,
        }
    }

    pub fn stored_playlist(&self) -> &[u8] {
        &self.stored_playlist
    }

    /// The desktop app plays the playlist's song at `index`
    pub fn play_on_desktop(&mut self, index: usize, position_ms: i64, now_ms: i64) {
        let ContextTrack { uri, uid, .. } = self.songs[index].clone();
        self.cluster.active_device_id = DESKTOP.into();
        self.cluster.player_state = MessageField::some(PlayerState {
            context_uri: PLAYLIST.into(),
            track: MessageField::some(ProvidedTrack { uri: uri.unwrap_or_default(), uid: uid.unwrap_or_default(), provider: "context".into(), ..Default::default() }),
            position_as_of_timestamp: position_ms,
            timestamp: now_ms,
            is_playing: true,
            playback_speed: 1.,
            ..Default::default()
        });
    }

    /// The device's row in the desktop app's list, **by an assumed rule**: a
    /// local song needs a device that lists `audio/local`. `None`: no row.
    pub fn row(&self, device_id: &str) -> Option<Row> {
        let device = self.cluster.device.get(device_id)?;
        let takes_it = !self.state().track.uri.starts_with("spotify:local:") || device.capabilities.supported_types.iter().any(|t| t == LOCAL_FILES);
        Some(if takes_it { Row::Selectable } else { Row::GreyedOut })
    }

    /// Someone clicks the device's row. `None`: it can't be clicked.
    pub fn choose(&mut self, device_id: &str, now_ms: i64) -> Option<String> {
        (self.row(device_id)? == Row::Selectable).then(|| self.transfer(now_ms))
    }

    /// The command that hands over what's playing, whatever the row says
    pub fn transfer(&mut self, now_ms: i64) -> String {
        let state = self.state();
        let mut transfer = transfer_state(&state.context_uri, song(&state.track.uri, &state.track.uid), self.position_ms(now_ms) as i32, state.is_paused, now_ms);
        // The rest of the playlist goes along
        let page = librespot_protocol::context_page::ContextPage { tracks: self.songs.clone(), ..Default::default() };
        transfer.current_session.mut_or_insert_default().context.mut_or_insert_default().pages.push(page);
        self.command(transfer_command(&transfer))
    }

    /// Someone double-clicks the playlist's song at `index` while another
    /// device is active
    pub fn play(&mut self, index: usize) -> String {
        let tracks: Vec<Value> = self.songs.iter().map(|s| json!({ "uri": s.uri(), "uid": s.uid() })).collect();
        let context = json!({ "uri": PLAYLIST, "pages": [{ "tracks": tracks }] });
        self.command(play_command(context, json!({ "skip_to": { "track_uid": self.songs[index].uid() } })))
    }

    /// A button without anything to say: pause, resume, skip_next
    pub fn press(&mut self, endpoint: &str) -> String {
        self.command(json!({ "endpoint": endpoint, "logging_params": {} }))
    }

    pub fn seek(&mut self, to_ms: u32) -> String {
        self.command(seek_command(to_ms))
    }

    /// Someone chooses "This computer": the song goes on there
    pub fn take_back(&mut self, now_ms: i64) {
        let position_ms = self.position_ms(now_ms);
        self.cluster.active_device_id = DESKTOP.into();
        let state = self.cluster.player_state.mut_or_insert_default();
        (state.position_as_of_timestamp, state.timestamp) = (position_ms, now_ms);
    }

    /// `PUT /connect-state/v1/devices/<id>`, as bytes
    pub fn receive_state(&mut self, request: &[u8]) -> Result<(), protobuf::Error> {
        let request = PutStateRequest::parse_from_bytes(request)?;
        let device = request.device.unwrap_or_default();
        let info = device.device_info.unwrap_or_default();
        if request.is_active {
            self.cluster.active_device_id = info.device_id.clone();
            self.cluster.player_state = device.player_state;
        }
        self.cluster.device.insert(info.device_id.clone(), info);
        Ok(())
    }

    /// `PUT …/inactive`
    pub fn receive_inactive(&mut self, device_id: &str) {
        if self.cluster.active_device_id == device_id {
            self.cluster.active_device_id.clear();
        }
    }

    /// What every device is told after a change, as bytes
    pub fn cluster_update(&self) -> Vec<u8> {
        ClusterUpdate { cluster: MessageField::some(self.cluster.clone()), ..Default::default() }.write_to_bytes().expect("no required fields")
    }

    pub fn active_device(&self) -> &str {
        &self.cluster.active_device_id
    }

    /// What the desktop app shows as playing
    pub fn state(&self) -> &PlayerState {
        &self.cluster.player_state
    }

    /// Where the desktop app's progress bar is
    pub fn position_ms(&self, now_ms: i64) -> i64 {
        let state = self.state();
        state.position_as_of_timestamp + if state.is_paused { 0 } else { now_ms - state.timestamp }
    }

    fn command(&mut self, command: Value) -> String {
        self.commands_sent += 1;
        json!({ "message_id": self.commands_sent, "sent_by_device_id": DESKTOP, "command": command }).to_string()
    }
}

pub fn song(uri: &str, uid: &str) -> ContextTrack {
    ContextTrack { uri: Some(uri.into()), uid: Some(uid.into()), ..Default::default() }
}

/// What a device playing `current` out of `context` hands over; it arrives
/// a moment after it was written
pub fn transfer_state(context: &str, current: ContextTrack, position_ms: i32, paused: bool, now_ms: i64) -> TransferState {
    let mut state = TransferState::new();
    let playback = state.playback.mut_or_insert_default();
    playback.timestamp = Some(now_ms);
    playback.position_as_of_timestamp = Some(position_ms);
    playback.is_paused = Some(paused);
    let session = state.current_session.mut_or_insert_default();
    session.current_uid = current.uid.clone();
    session.context.mut_or_insert_default().uri = Some(context.into());
    playback.current_track = MessageField::some(current);
    state
}

pub fn transfer_command(state: &TransferState) -> Value {
    json!({
        "endpoint": "transfer",
        "data": BASE64_STANDARD.encode(state.write_to_bytes().expect("no required fields")),
        "options": { "restore_paused": "restore", "restore_position": "restore", "restore_track": "restore" },
        "from_device_identifier": DESKTOP,
        "logging_params": {},
    })
}

pub fn play_command(context: Value, options: Value) -> Value {
    json!({ "endpoint": "play", "context": context, "play_origin": {}, "options": options, "logging_params": {} })
}

pub fn seek_command(to_ms: u32) -> Value {
    json!({ "endpoint": "seek_to", "value": to_ms, "position": to_ms, "logging_params": {} })
}
