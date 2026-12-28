//! Kiln's shared plumbing for Flint and Markify, with no GPUI dependency.
//!
//! - [`build_info`]: what a program says of its own build when asked.
//! - [`color`]: colour maths on packed `0xRRGGBB` values.
//! - [`selection`]: row selection in a list.
//! - [`env`]: environment switches and settings.
//! - [`dirs`]: an app's data, cache and log folders, keyed by its id.
//! - [`fs`]: writing a file whole (temporary file, then rename).
//! - [`time`]: Unix milliseconds and seconds, and clocks tests can move.
//! - `log` (feature `log`): `env_logger` setup and a bundled app's log file.
//! - [`single`]: one copy of an app at a time.
//! - [`secrets`]: a named-secret store (the macOS Keychain with feature
//!   `keychain`, or memory) and a sealing key kept in one.
//!
//! Nothing here holds an app's look or knows about an app: names, paths and
//! messages come from the app.

pub mod build_info;
pub mod color;
pub mod dirs;
pub mod env;
pub mod fs;
#[cfg(feature = "log")]
pub mod log;
pub mod secrets;
pub mod selection;
pub mod single;
pub mod time;
