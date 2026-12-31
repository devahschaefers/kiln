//! What Spotify's cluster says that could explain a greyed-out device: what
//! each device says it plays, and why it or the song can't be moved.
//! Markify's own [`Cluster`] leaves these fields out.

use crate::handoff::{Handoff, PlayedFrom};
use librespot_protocol::connect as pb;
use librespot_protocol::transfer_state::TransferState;
use markify_core::connect::cluster::Cluster;
use protobuf::Message;

/// The local file another device on the account has loaded, by URI
pub fn local_song_elsewhere(cluster: &pb::Cluster, own_id: &str) -> Option<String> {
    let seen = Cluster::from_pb(cluster);
    if seen.active_device_id.as_deref() == Some(own_id) {
        return None;
    }
    let song = seen.active_playback()?.track.uri.clone();
    song.starts_with("spotify:local:").then_some(song)
}

/// What Spotify's servers repeat about this device's supported types.
/// `None`: the device isn't in the cluster.
pub fn supported_types<'a>(cluster: &'a pb::Cluster, device_id: &str) -> Option<&'a [String]> {
    let device = cluster.device.get(device_id)?;
    Some(device.capabilities.as_ref().map(|c| c.supported_types.as_slice()).unwrap_or_default())
}

/// One line per fact. Names devices, never their ids.
pub fn describe(cluster: &pb::Cluster, own_id: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut devices: Vec<_> = cluster.device.iter().collect();
    devices.sort_by(|a, b| (&a.1.name, a.0).cmp(&(&b.1.name, b.0)));
    for (id, device) in devices {
        let caps = device.capabilities.as_ref();
        if caps.is_some_and(|c| c.hidden) {
            continue;
        }
        let mut line = format!("device {:?}", device.name);
        if id == own_id {
            line += " (this probe)";
        }
        if *id == cluster.active_device_id {
            line += " (active)";
        }
        line += &match caps.map(|c| c.supported_types.join(", ")).filter(|t| !t.is_empty()) {
            Some(types) => format!(": plays {types}"),
            None => ": doesn't say what it plays".into(),
        };
        if caps.is_some_and(|c| c.restrict_to_local) {
            line += "; restrict_to_local";
        }
        line += &reasons("can't be transferred to", &device.disallow_transfer_reasons);
        line += &reasons("can't play", &device.disallow_playback_reasons);
        lines.push(line);
    }
    // Spotify keeps the last state when nothing is active; that isn't playing
    if let (Some(state), false) = (cluster.player_state.as_ref(), cluster.active_device_id.is_empty()) {
        if let Some(track) = state.track.as_ref().filter(|t| !t.uri.is_empty()) {
            let restrictions = state.restrictions.as_ref();
            lines.push(format!(
                "song {} from {}{}{}{}",
                track.uri,
                PlayedFrom::from_uri(Some(&state.context_uri)).kind(),
                reasons("can't be transferred", restrictions.map(|r| r.disallow_transferring_playback_reasons.as_slice()).unwrap_or_default()),
                reasons("can't be controlled remotely", restrictions.map(|r| r.disallow_remote_control_reasons.as_slice()).unwrap_or_default()),
                reasons("song disallowed", &track.disallow_reasons),
            ));
        }
        // What Spotify's servers would hand to the next device
        if !cluster.transfer_data.is_empty() {
            lines.push(match TransferState::parse_from_bytes(&cluster.transfer_data).ok().and_then(|t| Handoff::from_transfer(&t, 0)) {
                Some(h) => format!("stored transfer names {} from {}", h.song_uri, h.played_from.kind()),
                None => "stored transfer names no song".into(),
            });
        }
    }
    lines
}

fn reasons(what: &str, reasons: &[String]) -> String {
    if reasons.is_empty() {
        String::new()
    } else {
        format!("; {what} ({})", reasons.join(", "))
    }
}
