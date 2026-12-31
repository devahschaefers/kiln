//! Music files on this Mac, for playing the local songs in Spotify
//! playlists. It knows nothing of Spotify's network or of audio devices.
//!
//! * [`song_uri`]: reads and writes `spotify:local:` URIs.
//! * [`music_folder`]: the files under a folder, and the one a URI means.
//! * [`audio_file`]: decodes one file, at its own sample rate.
//! * [`player`]: plays one file into a [`player::StereoOutput`].
//! * [`silence`]: an output that keeps time and makes no sound.
//! * [`verification`]: proves a file can be named, found, decoded and sought.

pub mod audio_file;
pub mod music_folder;
pub mod player;
pub mod silence;
pub mod song_uri;
#[cfg(any(test, feature = "synthetic"))]
pub mod synthetic;
pub mod verification;
