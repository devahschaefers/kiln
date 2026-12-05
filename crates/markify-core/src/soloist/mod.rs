//! Spotify Soloist as Markify's playback engine.
//!
//! [Soloist](https://developer.spotify.com/documentation/soloist) is
//! Spotify's official headless Spotify Connect client. Markify keeps its own
//! UI, library and queue; Soloist does the audio. It runs as a child process
//! with a private data directory, takes commands over its local WebSocket
//! API, and is paired once by choosing it in a Spotify app's device picker.
//!
//! * [`protocol`]: the WebSocket messages.
//! * [`tracker`]: Soloist's events ↔ Markify's player (pure, tested offline).
//! * [`process`]: finding, starting and supervising the binary.
//! * [`client`]: the WebSocket connection.
//! * [`backend`]: [`crate::player::Backend`] over all of it.
//!
//! The API key lives in the macOS Keychain ([`keychain`]) and is handed to
//! Soloist over stdin (`soloist setup-api-key`), never on a command line.
//! Builds expire after 90 days (exit code 10): Markify says so and points
//! at the download page; it never redistributes the binary.

pub mod backend;
pub mod client;
pub mod keychain;
#[cfg(test)]
pub mod mock;
pub mod process;
pub mod protocol;
pub mod tracker;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

/// Where to get Soloist (never shipped with Markify)
pub const DOWNLOAD_PAGE: &str = "https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates";
/// The official macOS build
pub const DOWNLOAD_URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz";
/// Where the owner generates the API key
pub const KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";
/// The Spotify Connect name Markify's Soloist shows up as
pub const DEVICE_NAME: &str = "Markify";

/// Markify's Soloist folder: `bin/soloist`, `data/` (private: device
/// identity, the stored session and key, `ws.port`)
pub fn home() -> PathBuf {
    crate::session::support_dir().join("soloist")
}

/// The binary: `MARKIFY_SOLOIST_BIN`, else Markify's copy, else Homebrew's
pub fn find_binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MARKIFY_SOLOIST_BIN") {
        return Some(PathBuf::from(p));
    }
    let candidates = [
        home().join("bin/soloist"),
        PathBuf::from("/opt/homebrew/bin/soloist"),
        PathBuf::from("/usr/local/bin/soloist"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

pub fn data_dir() -> PathBuf {
    home().join("data")
}

pub fn cache_dir() -> PathBuf {
    crate::session::cache_dir().join("soloist")
}
