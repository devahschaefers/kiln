//! A registry of apps and their releases: which exist, and which release to
//! offer an installed app. Its layout and rules are in `docs/updates.md`.
//!
//! A registry is a folder of JSON files and packed apps, read from disk or
//! from anything that serves files over HTTP.
//!
//! - [`RegistryClient`]: is there a newer release for this app, on this kind
//!   of machine, that can read this data?
//! - [`RegistryFolder`]: publishing and withdrawing releases.
//! - [`packed_folder`]: an app's folder as one `.tar.zst` file, and back.
//! - `testing::FolderServer` (feature `testing`): a folder over HTTP.
//!
//! The `kiln-registry` program does the same from a shell.

mod client;
mod error;
pub mod packed_folder;
mod publish;
mod release;
#[cfg(feature = "testing")]
pub mod testing;

pub use client::{InstalledBuild, RegistryClient, RegistrySource};
pub use error::RegistryError;
pub use publish::{NewRelease, RegistryFolder};
pub use release::{this_target, App, PackedFile, Release};
