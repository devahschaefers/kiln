//! Made-up music files and Connect commands. Nothing here is anyone's.
#![allow(dead_code)]

use librespot_core::dealer::protocol::Request;
use librespot_protocol::context_track::ContextTrack;
use librespot_protocol::transfer_state::TransferState;
use local_files_probe::simulated_spotify::{self, play_command, transfer_command};
use markify_local_files::synthetic::{self, Ears};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub use local_files_probe::simulated_spotify::{song, PLAYLIST};
pub use markify_local_files::synthetic::SongTags as Tags;

pub const PHONE: &str = "a-made-up-phone";
pub const NOW_MS: i64 = 1_800_000_000_000;

pub fn write_mp3(path: &Path, tags: Option<Tags>, seconds: f64) -> PathBuf {
    synthetic::write_mp3(path, tags, seconds, 44_100, Ears::Stereo)
}

/// Written half a second ago
pub fn transfer_state(context: &str, current: ContextTrack, position_ms: i32, paused: bool) -> TransferState {
    simulated_spotify::transfer_state(context, current, position_ms, paused, NOW_MS - 500)
}

/// Through JSON, as the dealer's own last step reads a command
pub fn request(command: Value) -> Request {
    let text = json!({ "message_id": 7, "sent_by_device_id": PHONE, "command": command }).to_string();
    serde_json::from_str(&text).unwrap()
}

pub fn transfer_request(state: &TransferState) -> Request {
    request(transfer_command(state))
}

pub fn play_request(context: Value, options: Value) -> Request {
    request(play_command(context, options))
}

pub fn simple_request(endpoint: &str) -> Request {
    request(json!({ "endpoint": endpoint, "logging_params": {} }))
}
