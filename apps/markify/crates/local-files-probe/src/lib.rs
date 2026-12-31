//! An experiment, not part of Markify: can Spotify's own app hand a local
//! file to a Spotify Connect device, and can that device play the same file?
//! README.md says what it settles and how the owner runs it.
//!
//! * [`announcement`]: how the probe describes itself to Spotify Connect.
//! * [`handoff`]: which song a `transfer` or `play` command names.
//! * [`music_folder`]: the file on this Mac that a `spotify:local:` URI means.
//! * [`receiver`]: commands in, answers and player state out. No network.
//! * [`silent_player`]: decodes the file and drops the sound.
//! * [`cluster_facts`]: what Spotify says about every device and the song.
//! * [`live`]: the only module that talks to Spotify; only a person at a
//!   terminal can start it.

pub mod announcement;
pub mod cluster_facts;
pub mod evidence;
pub mod handoff;
pub mod live;
pub mod music_folder;
pub mod receiver;
pub mod silent_player;
