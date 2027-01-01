//! The owner's own music files, in Markify: the folder they're in and the
//! songs they are ([`songs`]), the library with them in it ([`library`]),
//! how they sound ([`output`]), and a player that takes them in turn with
//! Spotify's songs ([`mixed_player`]).
//!
//! Nothing here tells Spotify, or anyone, about a file: not its path, and
//! not the names in its tags. A `spotify:local:` URI goes to Spotify only
//! where Spotify sent it from.

pub mod library;
pub mod mixed_player;
pub mod output;
pub mod songs;

pub use library::WithLocalFiles;
pub use songs::{Absence, FolderProblem, LocalSongs};

/// Markify's own name for the list of every song in the folder (Spotify has
/// none), where a playlist's URI goes
pub const LOCAL_FILES: &str = "markify:local-files";

/// A song Spotify knows only by its tags, or a file it has never heard of
pub fn is_local(uri: &str) -> bool {
    uri.starts_with("spotify:local:")
}
