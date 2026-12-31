//! Which device in the cluster is Markify's own speaker (its Soloist).
//!
//! Soloist logs its id in its ready line, and registers in the cluster
//! under that same id: on the owner's Mac (2026-12-06) the line said
//! `device_id=<a UUID>` (Kiln's copy: made up, `0f1e2d3c-…`) and plays sent
//! to that UUID played there. So Markify's own device is the cluster device
//! with exactly that id (case aside), and nothing else: not a device with
//! its name (the owner's other Mac may be called the same), not a hash of
//! the id, not an id learned from what played where.

use super::cluster::{Cluster, Device};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Own {
    /// The cluster's id for it (as the cluster spells it)
    Found(String),
    /// Not in the cluster (not registered yet, or no id from Soloist)
    Unseen,
}

impl Own {
    /// The id to treat as Markify's own device in this cluster
    pub fn id(&self) -> Option<&str> {
        match self {
            Own::Found(id) => Some(id),
            Own::Unseen => None,
        }
    }
}

/// Visible devices that can play: the ones a speaker can be
fn players(c: &Cluster) -> impl Iterator<Item = &Device> {
    c.devices.iter().filter(|d| !d.hidden)
}

/// Markify's own device in `cluster`: the one whose id is `speaker_id`
pub fn resolve(speaker_id: Option<&str>, cluster: Option<&Cluster>) -> Own {
    let (Some(sid), Some(c)) = (speaker_id, cluster) else { return Own::Unseen };
    match players(c).find(|d| d.id.eq_ignore_ascii_case(sid)) {
        Some(d) => Own::Found(d.id.clone()),
        None => Own::Unseen,
    }
}

/// Visible devices called `name` that aren't Markify's own (for the log)
pub fn namesakes<'a>(c: &'a Cluster, name: &str) -> Vec<&'a str> {
    players(c).filter(|d| d.name == name).map(|d| d.id.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::cluster::DeviceKind;

    const UUID: &str = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";

    fn device(id: &str, name: &str) -> Device {
        Device { id: id.into(), name: name.into(), kind: DeviceKind::Computer, volume: 0., hidden: false, can_play: true, set_options: false, fixed_volume: false }
    }

    fn cluster(devices: Vec<Device>) -> Cluster {
        Cluster { active_device_id: None, devices, playback: None, server_ms: 0, changed: vec![] }
    }

    #[test]
    fn its_own_id_and_only_that() {
        let c = cluster(vec![device("othermac0000000000000000000000000markify", "Markify"), device(UUID, "Markify")]);
        assert_eq!(resolve(Some(UUID), Some(&c)), Own::Found(UUID.into()));
        assert_eq!(resolve(None, Some(&c)), Own::Unseen);
        assert_eq!(resolve(Some(UUID), None), Own::Unseen);
    }

    /// The cluster may spell the UUID in capitals (or Soloist may)
    #[test]
    fn case_doesnt_matter() {
        let upper = UUID.to_ascii_uppercase();
        let c = cluster(vec![device(&upper, "Markify")]);
        assert_eq!(resolve(Some(UUID), Some(&c)), Own::Found(upper.clone()), "the cluster's spelling, for commands");
        let c = cluster(vec![device(UUID, "Markify")]);
        assert_eq!(resolve(Some(&upper), Some(&c)), Own::Found(UUID.into()));
    }

    /// Only the name, or a hash of the id: the owner's other Mac is called
    /// Markify too, and nothing says it's this one
    #[test]
    fn the_name_or_a_hash_is_never_ours() {
        let c = cluster(vec![device("aa", "Markify"), device("pp", "Pixel")]);
        assert_eq!(resolve(Some(UUID), Some(&c)), Own::Unseen);
        assert_eq!(namesakes(&c, "Markify"), ["aa"]);
        let sha1_of_uuid = "8b0a3b9c4fd7d5d3e2b0b0f1f1c2a0b9e1c0d0a1";
        let c = cluster(vec![device(sha1_of_uuid, "Markify")]);
        assert_eq!(resolve(Some(UUID), Some(&c)), Own::Unseen);
    }

    /// Named after a device the account has already: the two are told apart
    /// by id all the same
    #[test]
    fn a_name_another_device_has_too() {
        let c = cluster(vec![device("kk", "Kitchen"), device(UUID, "Kitchen")]);
        assert_eq!(resolve(Some(UUID), Some(&c)), Own::Found(UUID.into()));
        assert_eq!(resolve(Some("other"), Some(&c)), Own::Unseen);
    }

    #[test]
    fn a_hidden_device_is_not_a_speaker() {
        let mut d = device(UUID, "Markify");
        d.hidden = true;
        assert_eq!(resolve(Some(UUID), Some(&cluster(vec![d]))), Own::Unseen);
    }
}
