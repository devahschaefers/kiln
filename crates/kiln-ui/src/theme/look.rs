//! Looks: per-component defaults, kept in the installed [`Theme`] by type and
//! resolved against its tokens when the component renders.

use super::Theme;
use gpui_kit::Hsla;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

/// One field of a look.
///
/// - `Token`: derive the value from the theme's tokens (the component's own
///   rule for that field).
/// - `Inherit`: set nothing, so the element keeps what it inherits from its
///   parent (text size and colour) or GPUI's default (everything else).
/// - `Set`: this value, pinned.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Slot<T> {
    #[default]
    Token,
    Inherit,
    Set(T),
}

impl<T: Copy> Slot<T> {
    /// `Token` takes `token`'s slot; the others stay as they are
    pub fn or_token(self, token: Slot<T>) -> Slot<T> {
        match self {
            Slot::Token => token,
            other => other,
        }
    }

    /// The value to apply, if any, with `Token` resolved against `token`.
    /// A `Token` that resolves to another `Token` sets nothing.
    pub fn resolve(self, token: Slot<T>) -> Option<T> {
        match self.or_token(token) {
            Slot::Set(v) => Some(v),
            Slot::Token | Slot::Inherit => None,
        }
    }

    /// The value if pinned
    pub fn value(self) -> Option<T> {
        match self {
            Slot::Set(v) => Some(v),
            _ => None,
        }
    }
}

impl<T> From<T> for Slot<T> {
    fn from(value: T) -> Self {
        Slot::Set(value)
    }
}

/// The colours of one state of a component
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Paint {
    pub bg: Slot<Hsla>,
    pub fg: Slot<Hsla>,
    pub border: Slot<Hsla>,
    /// An SVG glyph inside the component (SVGs take no colour from their parent)
    pub icon: Slot<Hsla>,
}

impl Paint {
    /// Every field `Token`
    pub const TOKEN: Paint = Paint { bg: Slot::Token, fg: Slot::Token, border: Slot::Token, icon: Slot::Token };
    /// Every field `Inherit`: this state changes nothing
    pub const INHERIT: Paint = Paint { bg: Slot::Inherit, fg: Slot::Inherit, border: Slot::Inherit, icon: Slot::Inherit };

    /// Each `Token` field taken from `token`
    pub fn or_token(self, token: Paint) -> Paint {
        Paint {
            bg: self.bg.or_token(token.bg),
            fg: self.fg.or_token(token.fg),
            border: self.border.or_token(token.border),
            icon: self.icon.or_token(token.icon),
        }
    }

    /// `self` laid over `base`: fields `self` leaves `Inherit` keep `base`'s
    pub fn over(self, base: Paint) -> Paint {
        let pick = |top: Slot<Hsla>, under: Slot<Hsla>| if top == Slot::Inherit { under } else { top };
        Paint {
            bg: pick(self.bg, base.bg),
            fg: pick(self.fg, base.fg),
            border: pick(self.border, base.border),
            icon: pick(self.icon, base.icon),
        }
    }
}

/// How a component looks when disabled
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Disabled {
    /// The resting look at this opacity
    Opacity(f32),
    /// The resting paint with these fields laid over it (`Inherit` keeps rest's)
    Paint(Paint),
}

/// A component's look: its defaults, resolved against the installed theme's
/// tokens at render. Any crate can define one, apps included.
pub trait Look: Clone + Send + Sync + 'static {
    /// The look a theme gets when it sets none: derived from the tokens alone
    fn from_tokens(theme: &Theme) -> Self;
}

/// The looks a theme carries, keyed by type
#[derive(Clone, Default)]
pub(crate) struct LookMap(HashMap<TypeId, Arc<dyn Any + Send + Sync>>);

impl LookMap {
    pub(crate) fn set<L: Look>(&mut self, look: L) {
        self.0.insert(TypeId::of::<L>(), Arc::new(look));
    }

    pub(crate) fn get<L: Look>(&self) -> Option<Arc<L>> {
        self.0.get(&TypeId::of::<L>()).and_then(|a| a.clone().downcast::<L>().ok())
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

impl Theme {
    /// Install a look for its component type, replacing any earlier one
    pub fn set_look<L: Look>(&mut self, look: L) {
        self.looks.set(look);
    }

    /// The component's look: the one set with [`Theme::set_look`], or else
    /// [`Look::from_tokens`]
    pub fn look<L: Look>(&self) -> Arc<L> {
        self.looks.get::<L>().unwrap_or_else(|| Arc::new(L::from_tokens(self)))
    }

    /// Whether a look of this type was set (rather than derived)
    pub fn has_look<L: Look>(&self) -> bool {
        self.looks.get::<L>().is_some()
    }
}
