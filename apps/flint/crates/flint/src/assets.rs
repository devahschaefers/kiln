//! Bundled assets: the three strip glyphs from the design and the list's
//! paperclip, with GPUI Kit's icon set behind them for anything the
//! components ask for.

use kiln_ui::assets::{Layered, Own};

/// The app's asset source: its own files (`OWN`) in front of GPUI Kit's icons
pub const ASSETS: Layered = Layered::new(OWN);

const OWN: Own = &[
    ("icons/filter.svg", include_bytes!("../assets/icons/filter.svg")),
    ("icons/search.svg", include_bytes!("../assets/icons/search.svg")),
    ("icons/compose.svg", include_bytes!("../assets/icons/compose.svg")),
    ("icons/paperclip.svg", include_bytes!("../assets/icons/paperclip.svg")),
];
