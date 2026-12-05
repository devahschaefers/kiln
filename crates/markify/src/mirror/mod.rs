//! The local mirror of the owner's library (markify-library's SQLite
//! store), wired to core: `live_source` is the typed source sync reads
//! Spotify through, `app_side` the UI's `Source` over the mirror and the
//! background sync. Both came from docs/library-integration/ (library
//! 9bb58af, verified), with the verifier's three fixes applied here.

pub mod app_side;
pub mod live_source;

pub use app_side::{library_path, start_sync, MirrorSource, SyncEvent, SyncHandle};
