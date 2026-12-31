//! Made-up music files and Connect commands. Nothing here is anyone's.
#![allow(dead_code)]

use base64::prelude::{Engine, BASE64_STANDARD};
use librespot_core::dealer::protocol::Request;
use librespot_protocol::context_track::ContextTrack;
use librespot_protocol::transfer_state::TransferState;
use protobuf::{Message, MessageField};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const PHONE: &str = "a-made-up-phone";
pub const PLAYLIST: &str = "spotify:playlist:37i9dQZF1DX0000000made";
pub const NOW_MS: i64 = 1_800_000_000_000;

pub struct Tags<'a> {
    pub artist: &'a str,
    pub album: &'a str,
    pub title: &'a str,
}

/// A silent, tagged MP3: ID3v2.4, then 128 kbit/s MPEG-1 Layer III frames
/// whose side info is all zeros
pub fn write_mp3(path: &Path, tags: Option<Tags>, seconds: f64) -> PathBuf {
    write_mp3_at(path, tags, seconds, 44_100)
}

pub fn write_mp3_at(path: &Path, tags: Option<Tags>, seconds: f64, rate: u32) -> PathBuf {
    let mut bytes = Vec::new();
    if let Some(t) = tags {
        let mut frames = Vec::new();
        for (id, text) in [("TPE1", t.artist), ("TALB", t.album), ("TIT2", t.title)] {
            if text.is_empty() {
                continue;
            }
            frames.extend(id.as_bytes());
            frames.extend(synchsafe(text.len() as u32 + 1));
            frames.extend([0, 0, 3]); // flags, then "UTF-8"
            frames.extend(text.as_bytes());
        }
        bytes.extend(b"ID3\x04\x00\x00");
        bytes.extend(synchsafe(frames.len() as u32));
        bytes.extend(frames);
    }
    let rate_bits = match rate {
        44_100 => 0,
        48_000 => 0b0100,
        _ => panic!("no fixture at {rate} Hz"),
    };
    let mut frame = vec![0u8; (144 * 128_000 / rate) as usize];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90 | rate_bits, 0x00]);
    for _ in 0..(seconds * f64::from(rate) / 1152.).ceil() as usize {
        bytes.extend(&frame);
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

fn synchsafe(n: u32) -> [u8; 4] {
    [(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]
}

pub fn song(uri: &str, uid: &str) -> ContextTrack {
    ContextTrack { uri: Some(uri.into()), uid: Some(uid.into()), ..Default::default() }
}

/// What a device playing `current` out of `context` hands over
pub fn transfer_state(context: &str, current: ContextTrack, position_ms: i32, paused: bool) -> TransferState {
    let mut state = TransferState::new();
    let playback = state.playback.mut_or_insert_default();
    playback.timestamp = Some(NOW_MS - 500);
    playback.position_as_of_timestamp = Some(position_ms);
    playback.is_paused = Some(paused);
    let session = state.current_session.mut_or_insert_default();
    session.current_uid = current.uid.clone();
    session.context.mut_or_insert_default().uri = Some(context.into());
    playback.current_track = MessageField::some(current);
    state
}

/// Through JSON, as the dealer's own last step reads a command
pub fn request(command: Value) -> Request {
    let text = json!({ "message_id": 7, "sent_by_device_id": PHONE, "command": command }).to_string();
    serde_json::from_str(&text).unwrap()
}

pub fn transfer_request(state: &TransferState) -> Request {
    request(json!({
        "endpoint": "transfer",
        "data": BASE64_STANDARD.encode(state.write_to_bytes().unwrap()),
        "options": { "restore_paused": "restore", "restore_position": "restore", "restore_track": "restore" },
        "from_device_identifier": PHONE,
        "logging_params": {},
    }))
}

pub fn play_request(context: Value, options: Value) -> Request {
    request(json!({ "endpoint": "play", "context": context, "play_origin": {}, "options": options, "logging_params": {} }))
}

pub fn simple_request(endpoint: &str) -> Request {
    request(json!({ "endpoint": endpoint, "logging_params": {} }))
}
