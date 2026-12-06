//! Lyrics for Markify, with no UI.
//!
//! - [`source`]: where lyrics come from (Spotify's own through the owner's
//!   session, LRCLIB, the fixture songs), a chain over them and a disk cache.
//!   Network access sits behind small traits so everything is testable.
//! - [`spotify`], [`lrc`], [`lyricsfile`]: the parsers. [`assemble`] turns what they read
//!   into the one [`Lyrics`] model: lines with ends, words where the source
//!   timed them (none are made up), background vocals, sides for duets,
//!   and instrumental gaps. [`derive`] holds the text helpers.
//! - [`timing`]: a clock that runs smoothly between player reports, and the
//!   springs and curves the page animates with.
//!
//! Fetched lyrics are copyrighted. They are cached in the user's cache
//! directory and never written into the repository; the fixture songs in
//! [`fixture`] were written for this project.

pub mod assemble;
pub mod derive;
pub mod fixture;
pub mod lrc;
pub mod lyricsfile;
pub mod model;
pub mod source;
pub mod spotify;
pub mod timing;

pub use model::*;
pub use source::{LyricsSource, TrackQuery};
