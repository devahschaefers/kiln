//! Kiln's shared plumbing for Flint and Markify, with no GPUI dependency.
//!
//! [`color`] is colour maths on packed `0xRRGGBB` values; [`selection`] is row
//! selection in a list. Nothing here holds an app's look or knows about an app.

pub mod color;
pub mod dirs;
pub mod env;
pub mod fs;
#[cfg(feature = "log")]
pub mod log;
pub mod selection;
pub mod time;
