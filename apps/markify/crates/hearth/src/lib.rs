//! Hearth: Flint's design language as a small GPUI kit.
//!
//! The tokens ([`theme`]) and the general widgets ([`widgets`]) are Flint's,
//! ported as they are so the two apps look like one family. The music pieces
//! ([`art`], [`music`]) are new: album art as the one ornament, the faint wash
//! a cover lends its page, and the track row. Nothing here knows about
//! Markify, so the crate can move to its own repository and Flint can depend
//! on it later.

pub mod art;
pub mod assets;
pub mod caret;
pub mod link;
pub mod music;
pub mod theme;
pub mod widgets;
pub mod zoom;

pub use zoom::px;
