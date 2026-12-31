//! What a run showed, and what may be told of it. [`report`] is for anyone
//! helping with the experiment: it has no song, playlist, device, file or
//! account name or id. The private log ([`crate::evidence`]) has the names.

use crate::announcement::{Variant, LOCAL_FILES};
use crate::cluster_facts;
use crate::handoff::{Handoff, PlayedFrom};
use librespot_protocol::connect as pb;
use markify_core::connect::cluster::{Cluster, DeviceKind};
use serde_json::{json, Value};

/// Less decoded audio than this doesn't count as playing the file
const DECODED_ENOUGH_S: f64 = 1.;

/// How a device's row looked in Spotify's list; only a person can say
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowSeen {
    Selectable,
    GreyedOut,
    NotListed,
    #[default]
    NotSaid,
}

impl RowSeen {
    fn word(self) -> &'static str {
        match self {
            RowSeen::Selectable => "selectable",
            RowSeen::GreyedOut => "greyed_out",
            RowSeen::NotListed => "not_listed",
            RowSeen::NotSaid => "not_said",
        }
    }
}

/// Whether a handed-over song's file is on this Mac
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStatus {
    NotLookedFor,
    Missing,
    Ambiguous,
    Unplayable,
    Exact,
    /// Which parts of the URI differ
    ByTags(Vec<&'static str>),
}

impl FileStatus {
    fn word(&self) -> &'static str {
        match self {
            FileStatus::NotLookedFor => "not_looked_for",
            FileStatus::Missing => "missing",
            FileStatus::Ambiguous => "ambiguous",
            FileStatus::Unplayable => "found_but_unplayable",
            FileStatus::Exact => "found_exact",
            FileStatus::ByTags(_) => "found_by_tags",
        }
    }

    pub fn is_found(&self) -> bool {
        matches!(self, FileStatus::Exact | FileStatus::ByTags(_) | FileStatus::Unplayable)
    }
}

/// A song Spotify handed over, and how far the probe got with it. Receiving
/// it is Spotify's half; the rest is this Mac's.
#[derive(Clone, Debug, PartialEq)]
pub struct ReceivedSong {
    pub handoff: Handoff,
    pub file: FileStatus,
    /// Spotify then showed the probe as the account's active device
    pub shown_active: bool,
    pub decoded_seconds: f64,
    pub played_to_end: bool,
    /// The player gave up on the file
    pub player_failed: bool,
}

impl ReceivedSong {
    pub fn new(handoff: Handoff, file: FileStatus) -> ReceivedSong {
        ReceivedSong { handoff, file, shown_active: false, decoded_seconds: 0., played_to_end: false, player_failed: false }
    }

    pub fn was_decoded(&self) -> bool {
        self.decoded_seconds >= DECODED_ENOUGH_S
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ended {
    #[default]
    ByThePerson,
    TimeUp,
    Interrupted,
    /// While doing this
    Failed(&'static str),
}

/// A device Spotify lists. Known by its id, so a new name doesn't make it
/// another device.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedDevice {
    pub id: String,
    /// Every name it had, latest last
    pub names: Vec<String>,
    kind: DeviceKind,
    takes: Vec<String>,
    transfer_refusals: Vec<String>,
    playback_refusals: Vec<String>,
    was_active: bool,
}

impl ListedDevice {
    pub fn name(&self) -> &str {
        self.names.last().map(String::as_str).unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
pub struct Findings {
    pub variant: Variant,
    pub own_id: String,
    pub registered: bool,
    pub ended: Ended,
    pub devices: Vec<ListedDevice>,
    pub local_song_seen_elsewhere: bool,
    pub songs: Vec<ReceivedSong>,
    /// Commands librespot couldn't parse and dropped
    pub unreadable_commands: usize,
    pub row: RowSeen,
    /// The row of the device the person says is Markify
    pub markify_row: RowSeen,
}

impl Findings {
    pub fn new(variant: Variant) -> Findings {
        Findings {
            variant,
            own_id: String::new(),
            registered: false,
            ended: Ended::default(),
            devices: Vec::new(),
            local_song_seen_elsewhere: false,
            songs: Vec::new(),
            unreadable_commands: 0,
            row: RowSeen::NotSaid,
            markify_row: RowSeen::NotSaid,
        }
    }

    pub fn see(&mut self, cluster: &pb::Cluster) {
        self.local_song_seen_elsewhere |= cluster_facts::local_song_elsewhere(cluster, &self.own_id).is_some();
        if cluster.active_device_id == self.own_id && !self.own_id.is_empty() {
            if let Some(song) = self.songs.last_mut() {
                song.shown_active = true;
            }
        }
        // Sorted by name, so the numbers people choose from hold still
        for device in Cluster::from_pb(cluster).devices.into_iter().filter(|d| !d.hidden) {
            let Some(info) = cluster.device.get(&device.id) else { continue };
            let seen = match self.devices.iter().position(|d| d.id == device.id) {
                Some(i) => &mut self.devices[i],
                None => {
                    self.devices.push(ListedDevice {
                        id: device.id.clone(),
                        names: Vec::new(),
                        kind: device.kind,
                        takes: Vec::new(),
                        transfer_refusals: Vec::new(),
                        playback_refusals: Vec::new(),
                        was_active: false,
                    });
                    self.devices.last_mut().expect("just added")
                }
            };
            if seen.names.last() != Some(&device.name) {
                seen.names.push(device.name);
            }
            seen.takes = info.capabilities.as_ref().map(|c| c.supported_types.clone()).unwrap_or_default();
            seen.was_active |= cluster.active_device_id == device.id;
            for (kept, now) in [(&mut seen.transfer_refusals, &info.disallow_transfer_reasons), (&mut seen.playback_refusals, &info.disallow_playback_reasons)] {
                for reason in now {
                    if !kept.contains(reason) {
                        kept.push(reason.clone());
                    }
                }
            }
        }
    }

    pub fn other_devices(&self) -> impl Iterator<Item = &ListedDevice> {
        self.devices.iter().filter(|d| d.id != self.own_id)
    }

    fn was_listed(&self) -> bool {
        self.devices.iter().any(|d| d.id == self.own_id)
    }

    /// Local songs that came from `road`
    fn local_songs(&self, road: Road) -> impl Iterator<Item = &ReceivedSong> {
        self.songs.iter().filter(move |s| s.handoff.is_local_file() && Road::of(&s.handoff.played_from) == road)
    }
}

/// Where a song was played from, without the name
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Road {
    Playlist,
    LocalFilesCollection,
    Elsewhere,
}

impl Road {
    fn of(from: &PlayedFrom) -> Road {
        match from {
            PlayedFrom::Playlist(_) => Road::Playlist,
            PlayedFrom::LocalFilesCollection(_) => Road::LocalFilesCollection,
            PlayedFrom::Other(_) | PlayedFrom::Unnamed => Road::Elsewhere,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Road::Playlist => "playlist",
            Road::LocalFilesCollection => "local_files_collection",
            Road::Elsewhere => "elsewhere",
        }
    }
}

/// What the runs together settle, in words with no names in them
pub fn conclusions(runs: &[Findings]) -> Vec<String> {
    let mut lines = Vec::new();
    let row = |variant| runs.iter().rev().find(|r| r.variant == variant && r.row != RowSeen::NotSaid).map(|r| r.row);
    use RowSeen::{GreyedOut, NotListed, Selectable};
    lines.push(match (row(Variant::StreamsOnly), row(Variant::TakesLocalFiles)) {
        (Some(GreyedOut), Some(Selectable)) => "ROW: listing audio/local is what makes a device selectable for a local song",
        (Some(Selectable), Some(Selectable)) => "ROW: both were selectable, so audio/local doesn't decide it; something else about Markify's speaker does",
        (Some(GreyedOut), Some(GreyedOut)) => "ROW: both were greyed out, so listing audio/local isn't enough",
        (Some(Selectable), Some(GreyedOut)) => "ROW: only the control was selectable, which nothing explains; do both runs again",
        (Some(NotListed), _) | (_, Some(NotListed)) => "ROW: a probe wasn't in Spotify's list, so the two can't be compared",
        _ => "ROW: open. Both probes' rows have to be looked at",
    }
    .to_string());
    if !runs.iter().any(|r| r.local_song_seen_elsewhere) {
        lines.push(
            "CAUTION: Spotify never reported a local song on another device. Either none was playing, and the rows prove nothing, or Spotify hides it"
                .into(),
        );
    }
    for (road, name) in [(Road::Playlist, "an ordinary playlist"), (Road::LocalFilesCollection, "the Local Files list")] {
        let songs: Vec<&ReceivedSong> = runs.iter().flat_map(|r| r.local_songs(road)).collect();
        lines.push(if songs.is_empty() {
            format!("RECEIVED: no local song from {name}")
        } else if let Some(best) = songs.iter().filter(|s| s.was_decoded()).max_by(|a, b| a.decoded_seconds.total_cmp(&b.decoded_seconds)) {
            format!("RECEIVED AND DECODED: a local song from {name}, {:.0} s of it", best.decoded_seconds)
        } else if songs.iter().any(|s| s.file.is_found()) {
            format!("RECEIVED, NOT DECODED: a local song from {name}; its file is here")
        } else {
            format!("RECEIVED, NOT DECODED: a local song from {name}; no file was matched to it")
        });
    }
    if runs.iter().any(|r| r.unreadable_commands > 0) {
        lines.push("UNREADABLE: Spotify sent commands librespot couldn't read; one may have been a handoff".into());
    }
    lines
}

/// The runs without a name or id in them. A device or song keeps its label
/// from run to run.
pub fn report(runs: &[Findings], markify_id: Option<&str>) -> Value {
    let mut others: Vec<&str> = Vec::new();
    let mut songs: Vec<&str> = Vec::new();
    for run in runs {
        for device in run.other_devices().filter(|d| Some(d.id.as_str()) != markify_id) {
            if !others.contains(&device.id.as_str()) {
                others.push(&device.id);
            }
        }
        for song in &run.songs {
            if !songs.contains(&song.handoff.song_uri.as_str()) {
                songs.push(&song.handoff.song_uri);
            }
        }
    }
    let place = |list: &[&str], item: &str| list.iter().position(|i| *i == item).map_or(0, |i| i + 1);
    let was_renamed = |id: &str| {
        let mut names = runs.iter().flat_map(|r| &r.devices).filter(|d| d.id == id).flat_map(|d| &d.names);
        let first = names.next();
        names.any(|n| Some(n) != first)
    };
    let runs_told: Vec<Value> = runs
        .iter()
        .map(|run| {
            let devices: Vec<Value> = run
                .devices
                .iter()
                .map(|d| {
                    let label = if d.id == run.own_id {
                        "probe".to_string()
                    } else if Some(d.id.as_str()) == markify_id {
                        "markify".into()
                    } else {
                        format!("device-{}", place(&others, &d.id))
                    };
                    json!({
                        "device": label,
                        "kind": format!("{:?}", d.kind).to_lowercase(),
                        "takes": codes(&d.takes),
                        "takes_local_files": d.takes.iter().any(|t| t == LOCAL_FILES),
                        "transfer_refusals": codes(&d.transfer_refusals),
                        "playback_refusals": codes(&d.playback_refusals),
                        "was_active": d.was_active,
                        "was_renamed": was_renamed(&d.id),
                    })
                })
                .collect();
            let received: Vec<Value> = run
                .songs
                .iter()
                .map(|s| {
                    json!({
                        "song": format!("song-{}", place(&songs, &s.handoff.song_uri)),
                        "is_local_file": s.handoff.is_local_file(),
                        "from": Road::of(&s.handoff.played_from).word(),
                        "named_by": format!("{:?}", s.handoff.named_by),
                        "came_paused": s.handoff.paused,
                        "file": if s.handoff.is_local_file() { s.file.word() } else { "not_a_local_file" },
                        "uri_differs_in": if let FileStatus::ByTags(parts) = &s.file { parts.clone() } else { vec![] },
                        "shown_active": s.shown_active,
                        "decoded": s.was_decoded(),
                        "decoded_seconds": (s.decoded_seconds * 10.).round() / 10.,
                        "played_to_end": s.played_to_end,
                        "player_failed": s.player_failed,
                    })
                })
                .collect();
            json!({
                "probe": match run.variant { Variant::TakesLocalFiles => "takes_local_files", Variant::StreamsOnly => "control" },
                "registered": run.registered,
                "listed_by_spotify": run.was_listed(),
                "ended": match run.ended {
                    Ended::ByThePerson => "by_the_person".to_string(),
                    Ended::TimeUp => "time_up".into(),
                    Ended::Interrupted => "interrupted".into(),
                    Ended::Failed(doing) => format!("failed while {doing}"),
                },
                "local_song_seen_elsewhere": run.local_song_seen_elsewhere,
                "probe_row": run.row.word(),
                "markify_row": run.markify_row.word(),
                "devices": devices,
                "received": received,
                "unreadable_commands": run.unreadable_commands,
            })
        })
        .collect();
    json!({ "format": 1, "conclusions": conclusions(runs), "runs": runs_told })
}

/// Spotify's own code words (`audio/track`); anything that could be a name
/// or an id is left out
fn codes(words: &[String]) -> Vec<&str> {
    let is_code = |w: &&String| w.len() <= 60 && w.chars().all(|c| c.is_ascii_lowercase() || matches!(c, '_' | '/' | '-' | '.'));
    words.iter().map(|w| if is_code(&w) { w.as_str() } else { "(not shown)" }).collect()
}
