//! Bundled assets: the strip's glyphs, the mail actions' and the list's
//! paperclip, with GPUI Kit's icon set behind them for anything the
//! components ask for. (The Kit has arrows and pins too, in a heavier stroke.)

use kiln_ui::assets::{Layered, Own};

/// The app's asset source: its own files (`OWN`) in front of GPUI Kit's icons
pub const ASSETS: Layered = Layered::new(OWN);

const OWN: Own = &[
    ("icons/filter.svg", include_bytes!("../assets/icons/filter.svg")),
    ("icons/search.svg", include_bytes!("../assets/icons/search.svg")),
    ("icons/compose.svg", include_bytes!("../assets/icons/compose.svg")),
    ("icons/paperclip.svg", include_bytes!("../assets/icons/paperclip.svg")),
    ("icons/reply.svg", include_bytes!("../assets/icons/reply.svg")),
    ("icons/reply-all.svg", include_bytes!("../assets/icons/reply-all.svg")),
    ("icons/forward.svg", include_bytes!("../assets/icons/forward.svg")),
    ("icons/done.svg", include_bytes!("../assets/icons/done.svg")),
    ("icons/pin.svg", include_bytes!("../assets/icons/pin.svg")),
    ("icons/pin-filled.svg", include_bytes!("../assets/icons/pin-filled.svg")),
    ("icons/move-to-inbox.svg", include_bytes!("../assets/icons/move-to-inbox.svg")),
    ("icons/trash.svg", include_bytes!("../assets/icons/trash.svg")),
];
