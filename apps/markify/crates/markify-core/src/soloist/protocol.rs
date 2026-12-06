//! Soloist's local WebSocket protocol (JSON text frames), as documented at
//! <https://developer.spotify.com/documentation/soloist/reference/websocket-api>
//! and checked against soloist 2.0.0.5.

use serde::Deserialize;
use serde_json::{json, Value};

/// A Spotify entity as Soloist describes it (track, album, playlist, ...)
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Entity {
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub entity_type: String,
    #[serde(default)]
    pub decorations: Decorations,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Decorations {
    #[serde(default)]
    pub identity: Option<Identity>,
    #[serde(default)]
    pub playback: Option<PlaybackInfo>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Identity {
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PlaybackInfo {
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

impl Entity {
    pub fn duration_ms(&self) -> Option<u64> {
        self.decorations.playback.as_ref().and_then(|p| p.duration_ms)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Idle,
    Playing,
    Paused,
    Buffering,
    #[serde(other)]
    Unknown,
}

/// A position anchor: `position_ms` at Soloist's wall clock `timestamp_ms`,
/// moving at `speed` (0 when paused)
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
pub struct Position {
    #[serde(default)]
    pub position_ms: f64,
    #[serde(default)]
    pub timestamp_ms: f64,
    #[serde(default = "one")]
    pub speed: f64,
}

fn one() -> f64 {
    1.0
}

impl Position {
    /// The position at `now_ms` (Unix epoch ms, the same clock: Soloist
    /// runs on this machine)
    pub fn at(&self, now_ms: f64) -> u32 {
        let elapsed = (now_ms - self.timestamp_ms).max(0.);
        (self.position_ms + elapsed * self.speed).max(0.).round() as u32
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Options {
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct QueueEntry {
    #[serde(default)]
    pub uid: String,
    /// "context", "queue" (added by hand) or "autoplay"
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub item: Entity,
}

/// Everything Soloist sends
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    AuthState {
        #[serde(default)]
        logged_in: bool,
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        device_name: String,
        /// Soloist's Spotify Connect device id, if it says (not documented)
        #[serde(default)]
        device_id: Option<String>,
    },
    PlaybackState {
        #[serde(default)]
        status: Status,
        #[serde(default)]
        item: Option<Entity>,
        #[serde(default)]
        context: Option<Entity>,
        #[serde(default)]
        position: Option<Position>,
        #[serde(default)]
        volume: Option<f64>,
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        options: Option<Options>,
    },
    TrackChanged {
        #[serde(default)]
        item: Option<Entity>,
    },
    PlaybackChanged {
        #[serde(default)]
        status: Status,
    },
    VolumeChanged {
        #[serde(default)]
        volume: f64,
    },
    DeviceChanged {
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        device_name: String,
        #[serde(default)]
        device_id: Option<String>,
    },
    ContextChanged {
        #[serde(default)]
        context: Option<Entity>,
    },
    OptionsChanged {
        #[serde(default)]
        options: Options,
    },
    PositionSync {
        position: Position,
    },
    QueueChanged {
        #[serde(default)]
        previous: Vec<QueueEntry>,
        #[serde(default)]
        upcoming: Vec<QueueEntry>,
    },
    CommandResult {
        #[serde(default)]
        command: String,
    },
    Error {
        #[serde(default)]
        message: String,
    },
    /// Something newer than this code knows about
    #[serde(other)]
    Unknown,
}

impl Event {
    pub fn parse(text: &str) -> Result<Event, serde_json::Error> {
        serde_json::from_str(text)
    }
}

/// Everything Markify sends
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    GetAuthState,
    GetState,
    GetQueue {
        limit: u32,
    },
    /// Resume, or start playing a URI
    Play {
        uri: Option<String>,
    },
    Pause,
    SkipNext,
    SkipPrev,
    Seek {
        position_ms: u32,
    },
    /// 0-100
    SetVolume {
        volume: u8,
    },
    SetShuffle {
        enabled: bool,
    },
    SetRepeatContext {
        enabled: bool,
    },
    SetRepeatTrack {
        enabled: bool,
    },
    /// Track URIs only; always the end of Soloist's queue
    AddToQueue {
        uri: String,
    },
    Activate,
}

impl Cmd {
    pub fn name(&self) -> &'static str {
        match self {
            Cmd::GetAuthState => "get_auth_state",
            Cmd::GetState => "get_state",
            Cmd::GetQueue { .. } => "get_queue",
            Cmd::Play { .. } => "play",
            Cmd::Pause => "pause",
            Cmd::SkipNext => "skip_next",
            Cmd::SkipPrev => "skip_prev",
            Cmd::Seek { .. } => "seek",
            Cmd::SetVolume { .. } => "set_volume",
            Cmd::SetShuffle { .. } => "set_shuffle",
            Cmd::SetRepeatContext { .. } => "set_repeat_context",
            Cmd::SetRepeatTrack { .. } => "set_repeat_track",
            Cmd::AddToQueue { .. } => "add_to_queue",
            Cmd::Activate => "activate",
        }
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({ "type": "command", "command": self.name() });
        let m = v.as_object_mut().expect("an object");
        match self {
            Cmd::GetQueue { limit } => drop(m.insert("limit".into(), json!(limit))),
            Cmd::Play { uri: Some(uri) } | Cmd::AddToQueue { uri } => drop(m.insert("uri".into(), json!(uri))),
            Cmd::Seek { position_ms } => drop(m.insert("position_ms".into(), json!(position_ms))),
            Cmd::SetVolume { volume } => drop(m.insert("volume".into(), json!(volume))),
            Cmd::SetShuffle { enabled } | Cmd::SetRepeatContext { enabled } | Cmd::SetRepeatTrack { enabled } => {
                drop(m.insert("enabled".into(), json!(enabled)))
            }
            _ => {}
        }
        v
    }

    pub fn to_text(&self) -> String {
        self.to_json().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_events() {
        let e =
            Event::parse(r#"{"type":"auth_state","logged_in":true,"is_active":true,"device_name":"Kitchen speaker"}"#)
                .unwrap();
        assert_eq!(
            e,
            Event::AuthState {
                logged_in: true,
                is_active: true,
                device_name: "Kitchen speaker".into(),
                device_id: None
            }
        );
        // A device id, should Soloist send one
        let e = Event::parse(r#"{"type":"auth_state","logged_in":true,"device_id":"ab12"}"#).unwrap();
        assert!(matches!(e, Event::AuthState { device_id: Some(id), .. } if id == "ab12"));
        let e = Event::parse(
            r#"{"type":"playback_state","status":"playing",
                "item":{"uri":"spotify:track:2JRo0gjbX4GrCqBYdRohoo","entity_type":"track",
                        "decorations":{"identity":{"name":"My Song"},"playback":{"duration_ms":210000,"content_ratings":[]}}},
                "context":{"uri":"spotify:playlist:37i9dQZF1DXcBWIGoYBM5M","entity_type":"playlist","decorations":{"identity":{"name":"Today's Top Hits"}}},
                "position":{"position_ms":45000,"timestamp_ms":1747654321000,"speed":1.0},
                "volume":65,"is_active":true,
                "options":{"shuffle":false,"repeat":"off","playback_speed":1.0,"modes":{}},
                "available_actions":{"pause":{},"seek":{},"seek_forward":{"step_ms":15000}}}"#,
        )
        .unwrap();
        let Event::PlaybackState { status, item, position, volume, .. } = e else { panic!("{e:?}") };
        assert_eq!(status, Status::Playing);
        assert_eq!(item.as_ref().unwrap().duration_ms(), Some(210_000));
        assert_eq!(position.unwrap().at(1747654321000. + 1500.), 46_500);
        assert_eq!(volume, Some(65.));
        let e = Event::parse(r#"{"type":"queue_changed","previous":[],"upcoming":[{"uid":"u1","source":"queue","item":{"uri":"spotify:track:a","entity_type":"track","decorations":{}}}]}"#).unwrap();
        let Event::QueueChanged { upcoming, .. } = e else { panic!() };
        assert_eq!((upcoming[0].source.as_str(), upcoming[0].item.uri.as_str()), ("queue", "spotify:track:a"));
        assert_eq!(
            Event::parse(r#"{"type":"playback_changed","status":"buffering"}"#).unwrap(),
            Event::PlaybackChanged { status: Status::Buffering }
        );
        assert_eq!(
            Event::parse(r#"{"type":"error","message":"command requires authentication"}"#).unwrap(),
            Event::Error { message: "command requires authentication".into() }
        );
        // Newer events and statuses don't break anything
        assert_eq!(Event::parse(r#"{"type":"lyrics_changed","x":1}"#).unwrap(), Event::Unknown);
        assert_eq!(
            Event::parse(r#"{"type":"playback_changed","status":"warp"}"#).unwrap(),
            Event::PlaybackChanged { status: Status::Unknown }
        );
        // A paused anchor stands still
        let p = Position { position_ms: 1000., timestamp_ms: 0., speed: 0. };
        assert_eq!(p.at(5000.), 1000);
    }

    #[test]
    fn commands_match_the_documented_shapes() {
        let text: Value = serde_json::from_str(&Cmd::GetState.to_text()).unwrap();
        assert_eq!(text, json!({"type":"command","command":"get_state"}));
        assert_eq!(Cmd::Play { uri: None }.to_json(), json!({"type":"command","command":"play"}));
        assert_eq!(
            Cmd::Play { uri: Some("spotify:album:x".into()) }.to_json(),
            json!({"type":"command","command":"play","uri":"spotify:album:x"})
        );
        assert_eq!(
            Cmd::Seek { position_ms: 30000 }.to_json(),
            json!({"type":"command","command":"seek","position_ms":30000})
        );
        assert_eq!(Cmd::SetVolume { volume: 0 }.to_json(), json!({"type":"command","command":"set_volume","volume":0}));
        assert_eq!(
            Cmd::SetRepeatTrack { enabled: false }.to_json(),
            json!({"type":"command","command":"set_repeat_track","enabled":false})
        );
        assert_eq!(
            Cmd::AddToQueue { uri: "spotify:track:t".into() }.to_json(),
            json!({"type":"command","command":"add_to_queue","uri":"spotify:track:t"})
        );
        assert_eq!(Cmd::GetQueue { limit: 10 }.to_json(), json!({"type":"command","command":"get_queue","limit":10}));
    }
}
