//! A registry of apps, each with the release to offer whoever has it
//! installed. The whole design is in `docs/updates.md`.
//!
//! A registry is an address (a folder, or anything that serves files over
//! HTTP) under which there is an `apps.json`, signed with the registry's key.
//!
//! - [`KILN_REGISTRY`]: where Kiln's own apps are.
//! - [`RegistryClient`]: is there a newer release for this app, on this kind
//!   of machine, that can read this data?
//! - [`publish`]: a new `apps.json`, and the packed apps it lists.
//! - [`packed_folder`]: an app's folder as one `.tar.zst` file, and back.
//! - `testing` (feature `testing`): a registry to test with.
//!
//! The `kiln-registry` program does the same from a shell.

mod client;
mod error;
pub mod packed_folder;
mod publish;
mod registry;
mod release;
mod signed;
mod ssh_signature;
#[cfg(feature = "testing")]
pub mod testing;

pub use client::{InstalledBuild, RegistryClient};
pub use error::RegistryError;
pub use publish::{publish, NewRelease, PackedBuild};
pub use registry::{Registry, KILN_REGISTRY};
pub use release::{this_target, App, PackedFile, Release, APPS_FILE, APPS_SIGNATURE_FILE};
pub use signed::PrivateKey;
