//! An experiment, not part of Markify: can Spotify's own app hand a local
//! file to a Spotify Connect device, and can that device play the same file?
//! README.md says what it settles and how the owner runs it.
//!
//! * [`announcement`]: how the probe describes itself to Spotify Connect.
//! * [`handoff`]: which song a `transfer` or `play` command names.
//! * [`receiver`]: commands in, answers and player state out. No network.
//! * [`silent_device`]: the receiver with a player, all but its connection.
//! * [`cluster_facts`]: what Spotify says about every device and the song.
//! * [`findings`]: what a run showed, and the report without names in it.
//! * [`simulated_spotify`], [`simulation`]: a pretend Spotify, and the whole
//!   handoff against it, offline.
//! * [`verification`]: every file in a folder, read, handed over and decoded.
//! * [`guide`]: the whole experiment as one sitting.
//! * [`live`]: the only module that talks to Spotify; only a person at a
//!   terminal can start it.
//!
//! Finding and decoding the files is `markify-local-files`, which Markify
//! could use as it is.

pub mod announcement;
pub mod cluster_facts;
pub mod evidence;
pub mod findings;
pub mod guide;
pub mod handoff;
pub mod live;
pub mod person;
pub mod receiver;
pub mod silent_device;
pub mod simulated_spotify;
pub mod simulation;
pub mod verification;
