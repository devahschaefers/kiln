//! Markify's core, with no UI: the data model, the fixture library, and (in
//! later milestones) the librespot session, the player and the Web API.

pub mod fixture;
pub mod model;
pub mod player;
pub mod queue;
pub mod source;

pub use model::*;
pub use source::Source;
