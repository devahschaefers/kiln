//! What the probe tells Spotify Connect it is.
//!
//! The capabilities are librespot-connect 0.8.0's (`state.rs`,
//! `ConnectState::new`), the open-source receiver Spotify is known to list.
//! The two [`Variant`]s differ in one thing, `audio/local`, so a difference
//! in Spotify's device picker can only come from that.

use librespot_core::version;
use librespot_protocol::connect::{Capabilities, DeviceInfo};
use librespot_protocol::devices::DeviceType;
use librespot_protocol::media::AudioQuality;
use protobuf::{EnumOrUnknown, MessageField};

/// The item type a device lists when it takes local files
pub const LOCAL_FILES: &str = "audio/local";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Says it takes local files
    TakesLocalFiles,
    /// The control: the same device without `audio/local`
    StreamsOnly,
}

impl Variant {
    /// The name in Spotify's device picker
    pub fn device_name(self) -> &'static str {
        match self {
            Variant::TakesLocalFiles => "Probe: local files",
            Variant::StreamsOnly => "Probe: control",
        }
    }

    fn supported_types(self) -> Vec<String> {
        let mut types = vec!["audio/episode".to_string(), "audio/track".to_string()];
        if self == Variant::TakesLocalFiles {
            types.push(LOCAL_FILES.to_string());
        }
        types
    }
}

/// Each variant has an id of its own, so nothing Spotify remembers about
/// one is applied to the other. `install_seed` is random per install.
pub fn device_id(install_seed: &str, variant: Variant) -> String {
    use sha1::{Digest, Sha1};
    Sha1::digest(format!("local-files-probe {install_seed} {}", variant.device_name())).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn device_info(variant: Variant, device_id: &str, client_id: &str) -> DeviceInfo {
    DeviceInfo {
        can_play: true,
        volume: u32::from(u16::MAX / 2),
        name: variant.device_name().into(),
        device_id: device_id.into(),
        device_type: EnumOrUnknown::new(DeviceType::SPEAKER),
        device_software_version: version::SEMVER.into(),
        spirc_version: version::SPOTIFY_SPIRC_VERSION.into(),
        client_id: client_id.into(),
        capabilities: MessageField::some(Capabilities {
            volume_steps: 64,
            gaia_eq_connect_id: true,
            can_be_player: true,
            needs_full_player_state: true,
            is_observable: true,
            is_controllable: true,
            supports_gzip_pushes: true,
            supported_types: variant.supported_types(),
            supports_playlist_v2: true,
            supports_transfer_command: true,
            supports_command_request: true,
            supports_set_options_command: true,
            supported_audio_quality: EnumOrUnknown::new(AudioQuality::VERY_HIGH),
            command_acks: true,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variants_differ_only_in_name_id_and_local_files() {
        let mut local = device_info(Variant::TakesLocalFiles, "a", "client");
        let control = device_info(Variant::StreamsOnly, "b", "client");
        let types = &mut local.capabilities.as_mut().unwrap().supported_types;
        assert_eq!(types.pop().as_deref(), Some(LOCAL_FILES));
        local.name = control.name.clone();
        local.device_id = control.device_id.clone();
        assert_eq!(local, control);
    }

    #[test]
    fn ids_are_stable_and_distinct() {
        let id = device_id("seed", Variant::TakesLocalFiles);
        assert_eq!(id.len(), 40);
        assert_eq!(id, device_id("seed", Variant::TakesLocalFiles));
        assert_ne!(id, device_id("seed", Variant::StreamsOnly));
        assert_ne!(id, device_id("another install", Variant::TakesLocalFiles));
    }
}
