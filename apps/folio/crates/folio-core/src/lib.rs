//! Folio's model of a document, with no GPUI: the page column ([`layout`]), what to render and
//! when ([`scheduler`]), the bounded bitmap caches ([`cache`]), scrolling physics ([`scroll`])
//! and frame statistics ([`perf`]).

pub mod cache;
pub mod layout;
pub mod perf;
pub mod scheduler;
pub mod scroll;
