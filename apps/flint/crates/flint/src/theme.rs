//! Design tokens (the flat "dead simple" language: one ink ground, whitespace instead of rules, one
//! blue accent, avatars as the only ornament).

#![allow(dead_code)]

use gpui_kit::{rgb, rgba, Rgba};

pub const FONT: &str = "Helvetica Neue";
pub const MONO: &str = "Menlo";

// Page rhythm: every page's first line (title, or back link + actions) sits in
// a row this tall, this far below the drag band, level with the icon strip
/// The band under the traffic lights that drags the window
pub const DRAG_BAND: f32 = 30.;
pub const PAGE_TOP: f32 = 24.;
pub const TOP_ROW: f32 = 30.;
/// Button heights: a filled button ("Send"), and a text action or row verb
pub const BUTTON: f32 = 34.;
pub const BUTTON_SMALL: f32 = 30.;
/// The filter / search / compose glyphs in the strip under the traffic lights
pub const STRIP_BUTTON: f32 = 36.;
/// Side padding of text actions; rows pull them out by this much so the word
/// ends on the column edge
pub const BUTTON_PAD: f32 = 10.;
/// Side padding of icon actions: less than a text action's by the margin a
/// glyph has inside its own box, so its strokes end on the column edge too
pub const ICON_BUTTON_PAD: f32 = 8.;
/// Avatar column of every list row; bundle labels and section labels align to it
pub const ROW_AVATAR: f32 = 28.;
/// One conversation row
pub const ROW_HEIGHT: f32 = 48.;

// Grounds, darkest to lightest
pub const BG: u32 = 0x151515;
pub const PILL: u32 = 0x1a1a1a;
pub const ROW: u32 = 0x1f1f1f;
pub const PANEL: u32 = 0x1c1c1c;
pub const POPOVER: u32 = 0x1d1d1d;
pub const PILL_HOVER: u32 = 0x1e1e1e;
pub const HOVER: u32 = 0x222222;
pub const HOVER_STRONG: u32 = 0x242424;
pub const LINE: u32 = 0x262626;
pub const LINE_STRONG: u32 = 0x2a2a2a;
pub const EDGE: u32 = 0x2e2e2e;
pub const BUTTON_HOVER: u32 = 0x2f2f2f;
pub const OFF: u32 = 0x333333;
pub const STACK: u32 = 0x3a3a3a;
pub const RULE_HOVER: u32 = 0x444444;

// Text ramp, brightest to faintest
pub const INK: u32 = 0xffffff;
pub const STRONG: u32 = 0xdddddd;
pub const BODY: u32 = 0xcccccc;
pub const BRIGHT: u32 = 0xbbbbbb;
pub const MUTED: u32 = 0xaaaaaa;
pub const DIM: u32 = 0x999999;
pub const QUIET: u32 = 0x888888;
pub const META: u32 = 0x7d7d7d;
pub const LABEL: u32 = 0x707070;
pub const HINT: u32 = 0x5e5e5e;

// The one accent
pub const ACCENT: u32 = 0x6f9df0;
pub const ACCENT_HOVER: u32 = 0x8db1f4;
pub const ACCENT_LIGHT: u32 = 0x9cbcf5;
pub const ON_ACCENT: u32 = 0x10131a;

// Status
pub const DANGER: u32 = 0xe06c6c;
pub const WARN: u32 = 0xe8b04c;

pub fn c(hex: u32) -> Rgba {
    rgb(hex)
}

/// `hex` at `alpha` (0..=1)
pub fn ca(hex: u32, alpha: f32) -> Rgba {
    rgba((hex << 8) | ((alpha.clamp(0.0, 1.0) * 255.0).round() as u32))
}

/// `hex` as the `Hsla` kiln-ui's tokens hold (the same conversion GPUI makes
/// from `c(hex)` when it styles an element)
fn h(hex: u32) -> kiln_ui::theme::Hsla {
    c(hex).into()
}

/// Flint's theme for kiln-ui: the consts above mapped onto its roles, plus
/// the looks of the widgets kiln-ui draws for Flint. Installed once in main.
pub fn kiln_theme() -> kiln_ui::Theme {
    use kiln_ui::theme::*;
    use kiln_ui::popover::{DividerLook, PanelLook, PopoverItemLook, PopoverLabelLook};
    use kiln_ui::{ButtonLook, ButtonLooks, ContextMenuLook, KeyHintLook, ModalLook, PopoverLook, StatesLook, ToastLook, ToggleLook};
    use kiln_ui::states::NoticeLook;
    let palette = Palette {
        surface: h(BG),
        raised: h(PANEL),
        overlay: h(POPOVER),
        fg: h(STRONG),
        fg_muted: h(DIM),
        fg_subtle: h(LABEL),
        fg_disabled: h(HINT),
        border: h(LINE),
        border_strong: h(EDGE),
        fill_hover: h(HOVER),
        fill_pressed: h(LINE_STRONG),
        fill_selected: h(HOVER_STRONG),
        control_off: h(OFF),
        accent: h(ACCENT),
        accent_hover: h(ACCENT_HOVER),
        accent_soft: ca(ACCENT, 0.15).into(),
        on_accent: h(ON_ACCENT),
        danger: h(DANGER),
        on_danger: h(INK),
        warn: h(WARN),
        // Flint has no success colour of its own
        success: Palette::neutral_dark().success,
        focus_ring: ca(ACCENT, 0.6).into(),
        selection: ca(ACCENT, 0.3).into(),
        caret: h(INK),
        scrim: ca(0x000000, 0.5).into(),
    };
    let mut t = Theme::new(Appearance::Dark, palette);
    t.fonts = Fonts { ui: FONT.into(), mono: MONO.into() };
    t.text = TypeScale {
        caption: TextSize::new(10.5, 14.),
        small: TextSize::new(12.5, 16.),
        body: TextSize::new(13.5, 20.),
        ui: TextSize::new(13.5, 18.),
        title: TextSize::new(18., 24.),
        page: TextSize::new(24., 30.),
    };
    t.radii = Radii { sm: 7., md: 8., lg: 10., pill: 20. };
    t.space = Spacing { xs: 4., sm: 8., md: 12., lg: 16., xl: 28. };
    let shade = kiln_ui::theme::hsla(0., 0., 0., 0.5);
    t.elevation = Elevation {
        popover: ShadowSpec { color: shade, x: 0., y: 16., blur: 48., spread: 0. },
        toast: ShadowSpec { color: shade, x: 0., y: 6., blur: 20., spread: 0. },
        // The search sheet
        modal: ShadowSpec { color: kiln_ui::theme::hsla(0., 0., 0., 0.55), x: 0., y: 24., blur: 70., spread: 0. },
    };

    // The button family (widgets.rs wrappers), each look today's values exactly.
    // A variant no widget uses keeps the token-derived look.
    let buttons = ButtonLooks {
        // primary_button ("Send", "Add account")
        primary: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON)),
            min_w: Slot::Set(76.),
            pad_x: Slot::Set(18.),
            radius: Slot::Set(8.),
            text: Slot::Set(13.5),
            weight: Slot::Set(FontWeight::SEMIBOLD),
            no_shrink: Slot::Set(true),
            center: Slot::Set(true),
            rest: Paint { bg: Slot::Set(h(ACCENT)), fg: Slot::Set(h(ON_ACCENT)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(ACCENT_HOVER)), ..Paint::INHERIT },
            // Disabled reads as a plain grey button, not a dimmed blue one
            disabled: Disabled::Paint(Paint { bg: Slot::Set(h(LINE_STRONG)), fg: Slot::Set(h(LABEL)), ..Paint::INHERIT }),
            ..ButtonLook::INHERIT
        },
        // quiet_button ("Save draft", "Cancel")
        secondary: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON)),
            pad_x: Slot::Set(12.),
            radius: Slot::Set(8.),
            text: Slot::Set(13.5),
            no_shrink: Slot::Set(true),
            rest: Paint { fg: Slot::Set(h(DIM)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(LINE_STRONG)), fg: Slot::Set(h(BODY)), ..Paint::INHERIT },
            disabled: Disabled::Opacity(0.4),
            ..ButtonLook::INHERIT
        },
        // pill_button (the toast's "Undo", the outbox banner's verbs): text
        // size and weight from the pill around it
        ghost: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
            pad_x: Slot::Set(BUTTON_PAD),
            my: Slot::Set(-4.),
            radius: Slot::Set(7.),
            no_shrink: Slot::Set(true),
            rest: Paint { fg: Slot::Set(h(QUIET)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(BUTTON_HOVER)), fg: Slot::Set(h(INK)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
        ..ButtonLooks::from_tokens(&t)
    };
    t.set_look(buttons);
    // The root view's frame (kiln_ui::shell::root_frame): BG, STRONG and FONT are
    // the tokens' surface, fg and ui font; the window's text is 14, not body's 13.5
    t.set_look(kiln_ui::shell::RootLook { text: Slot::Set(14.), ..kiln_ui::shell::RootLook::TOKEN });
    t.set_look(FlintButtons {
        // text_action ("Mark all done")
        text_action: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
            pad_x: Slot::Set(BUTTON_PAD),
            radius: Slot::Set(7.),
            text: Slot::Set(13.),
            nowrap: Slot::Set(true),
            rest: Paint { fg: Slot::Set(h(DIM)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(HOVER)), fg: Slot::Set(h(INK)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
        // row_action: a verb that appears on row hover; text size and colour
        // from the row unless the wrapper lights it
        row_action: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
            pad_x: Slot::Set(BUTTON_PAD),
            radius: Slot::Set(7.),
            hover: Paint { bg: Slot::Set(h(LINE_STRONG)), fg: Slot::Set(h(ACCENT)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
        // icon_action (a conversation's Reply, Forward, Done, Pin): the
        // glyph lights in the accent on hover
        icon_action: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
            pad_x: Slot::Set(ICON_BUTTON_PAD),
            radius: Slot::Set(7.),
            icon_size: Slot::Set(18.),
            no_shrink: Slot::Set(true),
            rest: Paint { icon: Slot::Set(h(DIM)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(HOVER)), icon: Slot::Set(h(ACCENT)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
        // row_icon_action: the same on a hovered row, whose ground is lighter
        row_icon_action: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
            pad_x: Slot::Set(ICON_BUTTON_PAD),
            radius: Slot::Set(7.),
            icon_size: Slot::Set(17.),
            no_shrink: Slot::Set(true),
            rest: Paint { icon: Slot::Set(h(STRONG)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(LINE_STRONG)), icon: Slot::Set(h(ACCENT)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
        // The strip's glyphs (filter, search, compose): the ground comes up
        // on hover; the glyph keeps its colour (an svg takes none from its
        // parent, and this look gives it no hover colour)
        strip: ButtonLook {
            height: Slot::Set(DensityTable::all(STRIP_BUTTON)),
            width: Slot::Set(STRIP_BUTTON),
            radius: Slot::Set(9.),
            center: Slot::Set(true),
            icon_size: Slot::Set(18.),
            rest: Paint { fg: Slot::Set(h(QUIET)), icon: Slot::Set(h(QUIET)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(HOVER)), fg: Slot::Set(h(BODY)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
    });
    // The popover parts (widgets.rs popover_*), today's values exactly
    t.set_look(PopoverLook {
        panel: PanelLook {
            pad_y: Slot::Set(8.),
            radius: Slot::Set(10.),
            border_w: Slot::Set(1.),
            text: Slot::Set(13.5),
            paint: Paint { bg: Slot::Set(h(POPOVER)), border: Slot::Set(h(EDGE)), ..Paint::INHERIT },
            shadow: Slot::Set(t.elevation.popover),
        },
        label: PopoverLabelLook {
            pad_x: Slot::Set(16.),
            pad_top: Slot::Set(4.),
            pad_bottom: Slot::Set(6.),
            text: Slot::Set(10.5),
            weight: Slot::Set(FontWeight::MEDIUM),
            fg: Slot::Set(h(LABEL)),
            uppercase: Slot::Set(true),
        },
        item: PopoverItemLook {
            gap: Slot::Set(9.),
            pad_x: Slot::Set(16.),
            pad_y: Slot::Set(7.),
            rest: Paint { fg: Slot::Set(h(BODY)), ..Paint::INHERIT },
            current: Paint { fg: Slot::Set(h(INK)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(HOVER_STRONG)), fg: Slot::Set(h(INK)), ..Paint::INHERIT },
        },
        divider: DividerLook { my: Slot::Set(8.), thickness: Slot::Set(1.), color: Slot::Set(h(EDGE)) },
    });
    // toggle (Settings' switches): 36×20, accent when on
    t.set_look(ToggleLook {
        track_w: Slot::Set(36.),
        track_h: Slot::Set(20.),
        knob: Slot::Set(16.),
        inset: Slot::Set(2.),
        on: Slot::Set(h(ACCENT)),
        off: Slot::Set(h(OFF)),
        knob_color: Slot::Set(h(INK)),
    });
    // key_hint ("esc", "⌘,")
    t.set_look(KeyHintLook { text: Slot::Set(11.5), fg: Slot::Set(h(LABEL)) });
    // pill (the toast, the outbox banner): a raised row with a hairline,
    // today's values exactly
    t.set_look(ToastLook {
        gap: Slot::Set(12.),
        radius: Slot::Set(20.),
        border_w: Slot::Set(1.),
        pad_y: Slot::Set(8.),
        pad_l: Slot::Set(18.),
        pad_r: Slot::Set(8.),
        text: Slot::Set(13.),
        paint: Paint { bg: Slot::Set(h(HOVER_STRONG)), fg: Slot::Set(h(STRONG)), border: Slot::Set(h(EDGE)), icon: Slot::Inherit },
        shadow: Slot::Set(t.elevation.toast),
    });
    // empty_notice ("Nothing in Drafts"), today's values exactly. Flint has
    // no ghosts or centred messages.
    t.set_look(StatesLook {
        notice: NoticeLook { pad_y: Slot::Set(60.), text: Slot::Set(14.), fg: Slot::Set(h(META)) },
        ..StatesLook::from_tokens(&t)
    });
    // context_menu (a row's right-click menu), today's values exactly
    t.set_look(ContextMenuLook { width: Slot::Set(190.), margin: Slot::Set(8.), margin_zooms: Slot::Set(true), text: Slot::Inherit, fg: Slot::Set(h(MUTED)) });
    // The search sheet (views/search.rs) and the scrim behind it, today's
    // values exactly
    t.set_look(ModalLook {
        scrim: Slot::Set(kiln_ui::theme::hsla(0., 0., 0., 0.35)),
        radius: Slot::Set(14.),
        border_w: Slot::Set(1.),
        paint: Paint { bg: Slot::Set(h(PANEL)), border: Slot::Set(h(EDGE)), ..Paint::INHERIT },
        shadow: Slot::Set(t.elevation.modal),
    });
    t
}

/// Looks of this app's own button widgets (widgets.rs), beyond kiln-ui's five
/// variants; set in [`kiln_theme`], read when the button renders
#[derive(Clone, Copy, Debug)]
pub struct FlintButtons {
    pub text_action: kiln_ui::ButtonLook,
    pub row_action: kiln_ui::ButtonLook,
    pub icon_action: kiln_ui::ButtonLook,
    pub row_icon_action: kiln_ui::ButtonLook,
    pub strip: kiln_ui::ButtonLook,
}

impl kiln_ui::theme::Look for FlintButtons {
    fn from_tokens(t: &kiln_ui::Theme) -> Self {
        let ghost = kiln_ui::ButtonLooks::from_tokens(t).ghost;
        FlintButtons { text_action: ghost, row_action: ghost, icon_action: ghost, row_icon_action: ghost, strip: ghost }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_frame_is_the_old_root_divs_values() {
        use kiln_ui::shell::RootLook;
        use kiln_ui::theme::Slot;
        let r = RootLook::resolve(&kiln_theme());
        assert_eq!(r.bg, Slot::Set(c(BG).into()), "bg(c(BG))");
        assert_eq!(r.fg, Slot::Set(c(STRONG).into()), "text_color(c(STRONG))");
        assert_eq!(r.font, Slot::Set(FONT.into()), "font_family(FONT)");
        assert_eq!(r.text, Slot::Set(14.), "text_size(px(14.))");
    }

    #[test]
    fn every_button_look_keeps_the_pointer() {
        use kiln_ui::theme::{CursorStyle, Slot};
        use kiln_ui::{ButtonLooks, ButtonVariant};
        let t = kiln_theme();
        let looks = t.look::<ButtonLooks>();
        let f = t.look::<FlintButtons>();
        for (name, look) in [
            ("primary", looks.primary),
            ("secondary", looks.secondary),
            ("ghost", looks.ghost),
            ("text_action", f.text_action),
            ("row_action", f.row_action),
            ("icon_action", f.icon_action),
            ("row_icon_action", f.row_icon_action),
            ("strip", f.strip),
        ] {
            let r = ButtonVariant::Custom(std::sync::Arc::new(look)).resolve(&t);
            assert_eq!(r.cursor, Slot::Set(CursorStyle::PointingHand), "{name}");
        }
    }
}
