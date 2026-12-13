//! Folio's model of a document, with no GPUI: the page column ([`layout`]), what to render and
//! when ([`scheduler`]), the bounded bitmap caches ([`cache`]), scrolling physics ([`scroll`])
//! frame statistics ([`perf`]), back and forward ([`history`]) and what is remembered between
//! runs ([`store`], written on its own thread by [`store_thread`]).

pub mod ai;
pub mod cache;
pub mod history;
pub mod index;
pub mod layout;
pub mod links;
pub mod markup;
pub mod marks;
pub mod perf;
pub mod save;
pub mod scheduler;
pub mod scroll;
pub mod search;
pub mod select;
pub mod store;
pub mod store_thread;
