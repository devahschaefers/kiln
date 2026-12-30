//! Kiln's UI primitives for GPUI (through `gpui-kit`), shared by Flint and Markify.
//!
//! The crate holds behaviour, not looks: no app's colours, fonts or sizes live here.
//! Each app builds its own [`Theme`] and [`install`]s it once at startup; components
//! read it through `cx` ([`ThemeExt`]) when they render.
//!
//! - [`zoom`]: the process-wide interface zoom and the `px` every view sizes with.
//! - [`theme`]: tokens, per-component looks, install and read.
//! - [`button`]: the button family.
//! - [`popover`]: the popover panel, its label, entries and divider, and the
//!   context menu built on them.
//! - [`toggle`]: the on/off switch and the key hint.
//! - [`tooltip`]: the small text tooltip.
//! - [`toast`]: the floating pill toasts and banners sit in.
//! - [`states`]: loading ghosts, the centred message, the empty notice.
//! - [`modal`]: the scrim and the modal panel.
//! - [`motion`]: appear (rise and fade in) and breathe.
//! - [`shell`]: the main window's options, the drag band, the root view's frame, the
//!   standard app menu and its actions, and the zoom keys.
//! - [`quit`]: holding back a quit from outside while it would lose something.
//! - [`windowing`]: long lists of equal rows that build only the rows near the view.
//! - [`assets`]: an app's bundled files in front of GPUI Kit's icons.

pub mod button;
pub mod modal;
pub mod motion;
pub mod popover;
pub mod quit;
pub mod shell;
pub mod states;
mod style;
pub mod theme;
pub mod toast;
pub mod toggle;
pub mod tooltip;
pub mod windowing;
pub mod zoom;

pub use button::{Button, ButtonLook, ButtonLooks, ButtonVariant};
pub use modal::{ModalLook, ModalPanel, Scrim};
pub use motion::{Appear, AppearLook, Breathe, BreatheLook, Easing};
pub use popover::{ContextMenu, ContextMenuLook, PopoverDivider, PopoverItem, PopoverLabel, PopoverLook, PopoverPanel};
pub use states::{Ghost, Message, Notice, StatesLook};
pub use toast::{Toast, ToastLook};
pub use toggle::{KeyHint, KeyHintLook, Toggle, ToggleLook};
pub use tooltip::{tooltip, Tooltip, TooltipLook};
pub use theme::{install, install_with, update_theme, Theme, ThemeExt};
pub use zoom::px;

#[cfg(test)]
mod tests;

pub mod assets;
