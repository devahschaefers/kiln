//! Player commands, as JSON bodies for
//! `POST /connect-state/v1/player/command/from/{from}/to/{to}`.
//!
//! The body is `{"command": {"endpoint": …, …}}`. Spotify relays the inner
//! object to the target device, which receives it on the dealer as a
//! request on `hm://connect-state/v1/player/command`. The shapes follow
//! what a receiving device parses: librespot-core 0.8's
//! `dealer/protocol/request.rs` (`Command`, `PlayCommand`, `PlayOptions`,
//! `SkipTo`, `SetQueueCommand`, `SetValueCommand`, `SeekToCommand`,
//! `LoggingParams`), and how librespot-connect's `spirc.rs`
//! (`handle_request`, lines 990-1090) acts on them. The tests parse every
//! body back with librespot's own deserializer.
//!
//! Transfers are separate: `POST /connect-state/v1/connect/transfer/from/
//! {from}/to/{to}` with librespot's `TransferRequest` (core `spclient.rs`
//! `transfer`, line 941).

use super::cluster::Entry;
use serde_json::{json, Map, Value};

/// What `play` starts
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayContext {
    /// A Spotify context: an album, a playlist, an artist,
    /// `spotify:collection:tracks` (Liked Songs)
    Uri(String),
    /// A list only Markify knows (search results, an artist's liked songs):
    /// sent as the context's one page of tracks, with no URI
    Tracks(Vec<String>),
}

/// Where in the context to start (`PlayOptions.skip_to`)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkipTo {
    pub index: Option<u32>,
    pub uri: Option<String>,
    pub uid: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Play { context: PlayContext, skip_to: SkipTo, seek_ms: u32 },
    Pause,
    Resume,
    /// Next, or (with an entry from `next_tracks`) straight to that entry
    SkipNext(Option<Entry>),
    SkipPrev,
    SeekTo(u32),
    Shuffle(bool),
    RepeatContext(bool),
    RepeatTrack(bool),
    /// Shuffle and repeat in one command, for devices that take it
    /// (`Capabilities.supports_set_options_command`)
    SetOptions { shuffle: Option<bool>, repeat_context: Option<bool>, repeat_track: Option<bool> },
    AddToQueue(String),
    /// The whole of "next" (and "previous"), as it should be from now on
    SetQueue { next: Vec<Entry>, prev: Vec<Entry>, revision: String },
}

impl Command {
    pub fn endpoint(&self) -> &'static str {
        match self {
            Command::Play { .. } => "play",
            Command::Pause => "pause",
            Command::Resume => "resume",
            Command::SkipNext(_) => "skip_next",
            Command::SkipPrev => "skip_prev",
            Command::SeekTo(_) => "seek_to",
            Command::Shuffle(_) => "set_shuffling_context",
            Command::RepeatContext(_) => "set_repeating_context",
            Command::RepeatTrack(_) => "set_repeating_track",
            Command::SetOptions { .. } => "set_options",
            Command::AddToQueue(_) => "add_to_queue",
            Command::SetQueue { .. } => "set_queue",
        }
    }

    /// What a play asks for, for the log: the context (a URI, or how many
    /// songs a list without one has), where to start and the seek. Empty
    /// for other commands.
    pub fn summary(&self) -> String {
        let Command::Play { context, skip_to, seek_ms } = self else { return String::new() };
        let context = match context {
            PlayContext::Uri(uri) => super::cluster::loggable(uri),
            PlayContext::Tracks(uris) => {
                let distinct = uris.iter().collect::<std::collections::HashSet<_>>().len();
                format!("a list of {} songs ({distinct} different), no URI", uris.len())
            }
        };
        let at = [
            skip_to.index.map(|i| format!("index {i}")),
            skip_to.uri.as_ref().map(|u| format!("uri {u}")),
            skip_to.uid.as_ref().map(|u| format!("uid {u}")),
        ];
        let at: Vec<String> = at.into_iter().flatten().collect();
        format!(": {context}, from {}, seek {seek_ms} ms", if at.is_empty() { "the start".into() } else { at.join(" ") })
    }

    /// Starts or resumes playback on the target device (the guard in
    /// [`super::player`] holds these back unless the owner asked)
    pub fn starts_playback(&self) -> bool {
        matches!(self, Command::Play { .. } | Command::Resume)
    }

    /// The POST body; `command_id` goes in the logging params, as
    /// Spotify's own clients send one per command
    pub fn body(&self, command_id: &str) -> Value {
        let mut c = Map::new();
        c.insert("endpoint".into(), json!(self.endpoint()));
        match self {
            Command::Play { context, skip_to, seek_ms } => {
                c.insert("context".into(), context_json(context));
                c.insert(
                    "play_origin".into(),
                    json!({ "feature_identifier": "markify", "feature_version": env!("CARGO_PKG_VERSION") }),
                );
                let mut options = Map::new();
                let mut skip = Map::new();
                if let Some(uid) = &skip_to.uid {
                    skip.insert("track_uid".into(), json!(uid));
                }
                if let Some(uri) = &skip_to.uri {
                    skip.insert("track_uri".into(), json!(uri));
                }
                if let Some(i) = skip_to.index {
                    skip.insert("track_index".into(), json!(i));
                }
                if !skip.is_empty() {
                    options.insert("skip_to".into(), Value::Object(skip));
                }
                if *seek_ms > 0 {
                    options.insert("seek_to".into(), json!(seek_ms));
                }
                c.insert("options".into(), Value::Object(options));
            }
            Command::Pause | Command::Resume | Command::SkipPrev => {}
            Command::SkipNext(to) => {
                if let Some(e) = to {
                    c.insert("track".into(), entry_json(e));
                }
            }
            // librespot reads `value` (and ignores `position`); Spotify's
            // clients send both, the same
            Command::SeekTo(ms) => {
                c.insert("value".into(), json!(ms));
                c.insert("position".into(), json!(ms));
            }
            Command::Shuffle(on) | Command::RepeatContext(on) | Command::RepeatTrack(on) => {
                c.insert("value".into(), json!(on));
            }
            Command::SetOptions { shuffle, repeat_context, repeat_track } => {
                if let Some(v) = shuffle {
                    c.insert("shuffling_context".into(), json!(v));
                }
                if let Some(v) = repeat_context {
                    c.insert("repeating_context".into(), json!(v));
                }
                if let Some(v) = repeat_track {
                    c.insert("repeating_track".into(), json!(v));
                }
            }
            Command::AddToQueue(uri) => {
                c.insert("track".into(), json!({ "uri": uri, "metadata": { "is_queued": "true" }, "provider": "queue" }));
            }
            Command::SetQueue { next, prev, revision } => {
                c.insert("next_tracks".into(), Value::Array(next.iter().map(entry_json).collect()));
                c.insert("prev_tracks".into(), Value::Array(prev.iter().map(entry_json).collect()));
                c.insert("queue_revision".into(), json!(revision));
            }
        }
        c.insert("logging_params".into(), json!({ "command_id": command_id }));
        json!({ "command": Value::Object(c) })
    }
}

fn context_json(context: &PlayContext) -> Value {
    match context {
        PlayContext::Uri(uri) => json!({ "uri": uri, "url": format!("context://{uri}"), "metadata": {} }),
        PlayContext::Tracks(uris) => json!({
            "metadata": {},
            "pages": [{ "tracks": uris.iter().map(|u| json!({ "uri": u })).collect::<Vec<_>>() }],
        }),
    }
}

/// A `ProvidedTrack` as JSON, field names as in `player.proto`
pub fn entry_json(e: &Entry) -> Value {
    let mut m = Map::new();
    m.insert("uri".into(), json!(e.uri));
    m.insert("uid".into(), json!(e.uid));
    m.insert("metadata".into(), json!(e.metadata));
    m.insert("provider".into(), json!(e.provider.as_str()));
    Value::Object(m)
}

/// `{"transfer_options":{"restore_paused":"restore"}}`: playback moves and
/// keeps playing (or stays paused) as it was
pub fn transfer_body() -> Value {
    let request = librespot_core::spclient::TransferRequest {
        transfer_options: librespot_core::dealer::protocol::TransferOptions {
            restore_paused: Some("restore".into()),
            ..Default::default()
        },
    };
    serde_json::to_value(&request).unwrap_or_else(|_| json!({}))
}

/// A fresh id for one command (32 hex digits)
pub fn command_id() -> String {
    use sha1::{Digest, Sha1};
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let seed = format!("{nanos}-{}-{}", N.fetch_add(1, Ordering::Relaxed), std::process::id());
    Sha1::digest(seed.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::cluster::Provider;
    use librespot_core::dealer::protocol::{Command as Lc, Request};

    /// What a device receives: the command wrapped in a request, parsed
    /// with librespot's own types
    fn received(c: &Command) -> Lc {
        let command = c.body("cid").get("command").cloned().unwrap();
        // Every command carries its logging params
        assert_eq!(command["logging_params"]["command_id"], "cid");
        let request = json!({ "message_id": 1, "sent_by_device_id": "hobs_x", "command": command });
        serde_json::from_value::<Request>(request).expect("librespot parses it").command
    }

    fn entry(uri: &str, uid: &str, provider: Provider) -> Entry {
        Entry { uri: uri.into(), uid: uid.into(), provider, metadata: Default::default() }
    }

    #[test]
    fn play_an_album_from_its_fourth_song_two_minutes_in() {
        let c = Command::Play {
            context: PlayContext::Uri("spotify:album:a".into()),
            skip_to: SkipTo { index: Some(3), uri: Some("spotify:track:a4".into()), uid: None },
            seek_ms: 120_000,
        };
        assert_eq!(
            c.body("cid"),
            json!({ "command": {
                "endpoint": "play",
                "context": { "uri": "spotify:album:a", "url": "context://spotify:album:a", "metadata": {} },
                "play_origin": { "feature_identifier": "markify", "feature_version": env!("CARGO_PKG_VERSION") },
                "options": { "skip_to": { "track_uri": "spotify:track:a4", "track_index": 3 }, "seek_to": 120000 },
                "logging_params": { "command_id": "cid" },
            }})
        );
        let Lc::Play(play) = received(&c) else { panic!("not a play") };
        assert_eq!(play.context.uri.as_deref(), Some("spotify:album:a"));
        let skip = play.options.skip_to.unwrap();
        assert_eq!((skip.track_index, skip.track_uri.as_deref()), (Some(3), Some("spotify:track:a4")));
        assert_eq!(play.options.seek_to, Some(120_000));
        assert_eq!(play.play_origin.feature_identifier.as_str(), "markify");
    }

    #[test]
    fn a_markify_only_list_plays_as_one_page_without_a_uri() {
        let c = Command::Play {
            context: PlayContext::Tracks(vec!["spotify:track:1".into(), "spotify:track:2".into()]),
            skip_to: SkipTo { index: Some(1), uri: Some("spotify:track:2".into()), uid: None },
            seek_ms: 0,
        };
        assert!(c.body("cid")["command"]["options"].get("seek_to").is_none(), "no seek from the start");
        let Lc::Play(play) = received(&c) else { panic!("not a play") };
        assert_eq!(play.context.uri, None, "librespot takes it as a track list");
        let uris: Vec<_> = play.context.pages[0].tracks.iter().map(|t| t.uri().to_string()).collect();
        assert_eq!(uris, ["spotify:track:1", "spotify:track:2"]);
    }

    /// The log says what a play asked for: the owner's failed Resume sent
    /// a list of recent plays without a URI, the same song twice in it
    #[test]
    fn a_play_says_what_it_asked_for() {
        let list = Command::Play {
            context: PlayContext::Tracks(vec!["spotify:track:a".into(), "spotify:track:a".into(), "spotify:track:b".into()]),
            skip_to: SkipTo { index: Some(0), uri: Some("spotify:track:a".into()), uid: None },
            seek_ms: 0,
        };
        assert_eq!(list.summary(), ": a list of 3 songs (2 different), no URI, from index 0 uri spotify:track:a, seek 0 ms");
        let resume = Command::Play {
            context: PlayContext::Uri("spotify:album:x".into()),
            skip_to: SkipTo { index: None, uri: Some("spotify:track:x3".into()), uid: None },
            seek_ms: 42_000,
        };
        assert_eq!(resume.summary(), ": spotify:album:x, from uri spotify:track:x3, seek 42000 ms");
        assert_eq!(Command::Pause.summary(), "");
        // Liked Songs names the account: not in the log
        let liked = Command::Play {
            context: PlayContext::Uri("spotify:user:someone:collection".into()),
            skip_to: SkipTo { index: Some(4), uri: Some("spotify:track:l5".into()), uid: None },
            seek_ms: 0,
        };
        assert_eq!(liked.summary(), ": spotify:user:…:collection, from index 4 uri spotify:track:l5, seek 0 ms");
        assert!(!liked.summary().contains("someone"));
    }

    #[test]
    fn the_small_commands() {
        assert!(matches!(received(&Command::Pause), Lc::Pause(_)));
        assert!(matches!(received(&Command::Resume), Lc::Resume(_)));
        assert!(matches!(received(&Command::SkipPrev), Lc::SkipPrev(_)));
        assert!(matches!(received(&Command::SkipNext(None)), Lc::SkipNext(s) if s.track.is_none()));
        let Lc::SkipNext(s) = received(&Command::SkipNext(Some(entry("spotify:track:q1", "q0", Provider::Queue)))) else {
            panic!()
        };
        assert_eq!(s.track.unwrap().uid, "q0");
        assert!(matches!(received(&Command::SeekTo(42_000)), Lc::SeekTo(s) if s.value == 42_000));
        assert_eq!(Command::SeekTo(42_000).body("c")["command"]["value"], 42_000);
        assert_eq!(Command::SeekTo(42_000).body("c")["command"]["position"], 42_000, "position too, as Spotify's clients send it");
        assert!(matches!(received(&Command::Shuffle(true)), Lc::SetShufflingContext(v) if v.value));
        assert!(matches!(received(&Command::RepeatContext(false)), Lc::SetRepeatingContext(v) if !v.value));
        assert!(matches!(received(&Command::RepeatTrack(true)), Lc::SetRepeatingTrack(v) if v.value));
        let o = Command::SetOptions { shuffle: None, repeat_context: Some(true), repeat_track: Some(false) };
        let Lc::SetOptions(o) = received(&o) else { panic!() };
        assert_eq!((o.shuffling_context, o.repeating_context, o.repeating_track), (None, Some(true), Some(false)));
        assert_eq!(Command::Pause.body("cid"), json!({ "command": { "endpoint": "pause", "logging_params": { "command_id": "cid" } } }));
    }

    #[test]
    fn add_to_queue_and_set_queue() {
        let Lc::AddToQueue(a) = received(&Command::AddToQueue("spotify:track:z".into())) else { panic!() };
        assert_eq!((a.track.uri.as_str(), a.track.provider.as_str()), ("spotify:track:z", "queue"));
        assert_eq!(a.track.metadata.get("is_queued").map(String::as_str), Some("true"));
        let mut q = entry("spotify:track:q1", "q0", Provider::Queue);
        q.metadata.insert("is_queued".into(), "true".into());
        let next = vec![q, entry("spotify:track:a3", "a3uid", Provider::Context), entry("spotify:delimiter", "delimiter0", Provider::Context)];
        let set = Command::SetQueue { next: next.clone(), prev: vec![entry("spotify:track:a1", "a1uid", Provider::Context)], revision: "rev-1".into() };
        assert_eq!(
            set.body("cid")["command"]["next_tracks"][0],
            json!({ "uri": "spotify:track:q1", "uid": "q0", "metadata": { "is_queued": "true" }, "provider": "queue" })
        );
        let Lc::SetQueue(s) = received(&set) else { panic!() };
        assert_eq!(s.queue_revision, "rev-1");
        let got: Vec<_> = s.next_tracks.iter().map(|t| (t.uri.as_str(), t.uid.as_str(), t.provider.as_str())).collect();
        assert_eq!(got, [("spotify:track:q1", "q0", "queue"), ("spotify:track:a3", "a3uid", "context"), ("spotify:delimiter", "delimiter0", "context")]);
        assert_eq!(s.prev_tracks.len(), 1);
    }

    #[test]
    fn transfer_restores_the_play_state() {
        assert_eq!(transfer_body(), json!({ "transfer_options": { "restore_paused": "restore" } }));
    }

    #[test]
    fn command_ids_differ() {
        let (a, b) = (command_id(), command_id());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}
