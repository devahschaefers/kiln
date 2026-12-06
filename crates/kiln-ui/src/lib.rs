//! Kiln's UI primitives for GPUI (through `gpui-kit`), shared by Flint and Markify.
//!
//! The crate holds behaviour, not looks: no app's colours, fonts or sizes live here.
//! Each app keeps its own theme and passes it in.
//!
//! [`zoom`] is the process-wide interface zoom and the `px` every view sizes with.

pub mod zoom;
