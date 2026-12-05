//! The local mirror of the owner's library (markify-library's SQLite
//! store), wired to core: `live_source` is the typed source sync reads
//! Spotify through, `app_side` the UI's `Source` over the mirror and the
//! background sync. Both came from docs/library-integration/ (library
//! 9bb58af, verified), with the verifier's three fixes applied here.

pub mod app_side;
pub mod live_source;

pub use app_side::{library_path, start_sync, MirrorSource, Played, SyncEvent, SyncHandle};
use markify_library::{SyncPhase, SyncProgress};
use std::sync::Arc;

/// The UI's handle on the mirror: its source, and how to start a sync
#[derive(Clone)]
pub struct Mirror {
    pub source: Arc<MirrorSource>,
    pub start: Arc<dyn Fn() -> SyncHandle + Send + Sync>,
}

/// The quiet line while a sync runs: "Syncing Liked Songs · 3,000 of 17,000"
pub fn status_line(p: &SyncProgress) -> String {
    let what = match p.phase {
        SyncPhase::Profile => return "Syncing your library".into(),
        SyncPhase::Playlists => "playlists",
        SyncPhase::LikedSongs => "Liked Songs",
        SyncPhase::SavedAlbums => "saved albums",
        SyncPhase::FollowedArtists => "artists",
        SyncPhase::RecentlyPlayed => "recent plays",
        SyncPhase::MadeForYou => "Made for you",
        SyncPhase::PlaylistItems => p.detail.as_deref().unwrap_or("playlists"),
        SyncPhase::Cleanup | SyncPhase::Done => return "Syncing your library".into(),
    };
    let n = crate::views::pages::thousands;
    match p.total {
        Some(t) if t > 0 => format!("Syncing {what} · {} of {}", n(p.done), n(t)),
        _ => format!("Syncing {what}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_line_reads_as_words() {
        let p = |phase, done, total: Option<u64>, detail: Option<&str>| SyncProgress {
            phase,
            done,
            total,
            detail: detail.map(str::to_string),
        };
        assert_eq!(
            status_line(&p(SyncPhase::LikedSongs, 3000, Some(17000), None)),
            "Syncing Liked Songs · 3,000 of 17,000"
        );
        assert_eq!(
            status_line(&p(
                SyncPhase::PlaylistItems,
                2,
                Some(40),
                Some("Deep Focus")
            )),
            "Syncing Deep Focus · 2 of 40"
        );
        assert_eq!(
            status_line(&p(SyncPhase::Playlists, 0, None, None)),
            "Syncing playlists"
        );
    }
}
