//! Design tokens, taken unchanged from Flint (`~/Dev/Flint/crates/flint/src/theme.rs`):
//! one ink ground, whitespace instead of rules, one blue accent. In Markify,
//! album art replaces Flint's avatars as the only ornament.

#![allow(dead_code)]

use gpui_kit::{rgb, rgba, Rgba};

pub const FONT: &str = "Helvetica Neue";
pub const MONO: &str = "Menlo";

/// How wide `text` comes out in [`FONT`] at `size` points in `weight`, in
/// points (where a layout has to know whether a line fits before it's laid out)
pub fn text_width(window: &gpui_kit::Window, text: &str, weight: gpui_kit::FontWeight, size: f32) -> f32 {
    use gpui_kit::{font, px, Hsla, TextRun};
    let font = gpui_kit::Font { weight, ..font(FONT) };
    let run = TextRun { len: text.len(), font, color: Hsla::default(), background_color: None, underline: None, strikethrough: None };
    window.text_system().shape_line(text.to_string().into(), px(size), &[run], None).width().into()
}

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
/// A `pill_icon_button`'s box (the hit target; it sets the pill's height)
/// and the glyph inside it, a row glyph's size
pub const PILL_ICON: f32 = 36.;
pub const PILL_GLYPH: f32 = 18.;
/// Side padding of text actions; rows pull them out by this much so the word
/// ends on the column edge
pub const BUTTON_PAD: f32 = 10.;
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

/// A grey ground (ROW, HOVER, HOVER_STRONG) as a veil of white: over BG it
/// is that same grey, and over a cover's wash it lifts the wash's own hue
/// instead of punching a grey hole in it
pub fn veil(grey: u32) -> Rgba {
    let level = |hex: u32| (hex & 0xff) as f32;
    ca(INK, (level(grey) - level(BG)) / (255. - level(BG)))
}

/// `hex` as the `Hsla` kiln-ui's tokens hold (the same conversion GPUI makes
/// from `c(hex)` when it styles an element)
fn h(hex: u32) -> kiln_ui::theme::Hsla {
    c(hex).into()
}

/// Hearth's theme for kiln-ui: the consts above mapped onto its roles, plus
/// the looks of the widgets kiln-ui draws for Hearth. The app installs it
/// once at startup, projected onto gpui-kit's theme too
/// (`kiln_ui::install_with(.., ProjectGpuiKit::Yes)`, docs/projection.md).
pub fn kiln_theme() -> kiln_ui::Theme {
    use kiln_ui::theme::*;
    use kiln_ui::popover::{DividerLook, PanelLook, PopoverItemLook, PopoverLabelLook};
    use kiln_ui::{AppearLook, BreatheLook, ButtonLook, ButtonLooks, ContextMenuLook, Easing, KeyHintLook, ModalLook, PopoverLook, StatesLook, ToastLook, TooltipLook};
    use kiln_ui::states::{GhostLook, MessageLook};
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
        // Hovers are veils, so they lift a cover's wash instead of greying it
        fill_hover: veil(HOVER).into(),
        fill_pressed: h(LINE_STRONG),
        fill_selected: veil(HOVER_STRONG).into(),
        control_off: h(OFF),
        accent: h(ACCENT),
        accent_hover: h(ACCENT_HOVER),
        accent_soft: ca(ACCENT, 0.15).into(),
        on_accent: h(ON_ACCENT),
        danger: h(DANGER),
        on_danger: h(INK),
        warn: h(WARN),
        // Hearth has no success colour of its own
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
        // The command palette
        modal: ShadowSpec { color: kiln_ui::theme::hsla(0., 0., 0., 0.55), x: 0., y: 24., blur: 64., spread: 0. },
    };

    // The button family (widgets.rs wrappers), each look today's values exactly.
    // A variant no widget uses keeps the token-derived look.
    // pill_button ("Undo", "Set up"): a text verb in a pill; text size and
    // weight from the pill around it
    let pill = ButtonLook {
        height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
        pad_x: Slot::Set(BUTTON_PAD),
        my: Slot::Set(-4.),
        radius: Slot::Set(7.),
        no_shrink: Slot::Set(true),
        rest: Paint { fg: Slot::Set(h(QUIET)), ..Paint::INHERIT },
        hover: Paint { bg: Slot::Set(h(BUTTON_HOVER)), fg: Slot::Set(h(INK)), ..Paint::INHERIT },
        ..ButtonLook::INHERIT
    };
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
        ghost: pill,
        // outline_button ("Try again", "Search"): the pill's button, wider,
        // level, and set apart at rest by a hairline
        outline: ButtonLook {
            pad_x: Slot::Set(14.),
            my: Slot::Set(0.),
            border_w: Slot::Set(1.),
            rest: Paint { fg: Slot::Set(h(BODY)), border: Slot::Set(h(LINE_STRONG)), ..pill.rest },
            ..pill
        },
        ..ButtonLooks::from_tokens(&t)
    };
    t.set_look(buttons);
    // The root view's frame (kiln_ui::shell::root_frame): BG, STRONG and FONT are
    // the tokens' surface, fg and ui font; the window's text is 14, not body's 13.5
    t.set_look(kiln_ui::shell::RootLook { text: Slot::Set(14.), ..kiln_ui::shell::RootLook::TOKEN });
    // The transport glyphs (music.rs): a square box sized per call, the glyph
    // inside it a fraction of that, no ground until hovered. The inert ones
    // (nothing to act on) set no pointer (`no_cursor`) and change nothing on
    // hover.
    let glyph_box = ButtonLook { no_shrink: Slot::Set(true), center: Slot::Set(true), ..ButtonLook::INHERIT };
    // transport_button (previous, next, lyrics, queue, devices, mute)
    let transport = ButtonLook {
        radius: Slot::Set(8.),
        rest: Paint { icon: Slot::Set(h(MUTED)), ..Paint::INHERIT },
        hover: Paint { bg: Slot::Set(veil(HOVER).into()), ..Paint::INHERIT },
        ..glyph_box
    };
    let transport_looks = TransportLooks {
        transport,
        // toggle_button, icon_button (shuffle and repeat off, a page's queue
        // verbs): a step quieter than previous and next
        toggle: ButtonLook { rest: Paint { icon: Slot::Set(h(QUIET)), ..Paint::INHERIT }, ..transport },
        // inert_button: a faint glyph
        inert: ButtonLook { rest: Paint { icon: Slot::Set(h(HINT)), ..Paint::INHERIT }, ..glyph_box }.no_cursor(),
        // play_button: the accent disc (round per call)
        play: ButtonLook {
            rest: Paint { bg: Slot::Set(h(ACCENT)), icon: Slot::Set(h(ON_ACCENT)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(ACCENT_HOVER)), ..Paint::INHERIT },
            ..glyph_box
        },
        // inert_play_button: Flint's disabled look, a grey disc, a grey glyph
        inert_play: ButtonLook {
            rest: Paint { bg: Slot::Set(h(LINE_STRONG)), icon: Slot::Set(h(LABEL)), ..Paint::INHERIT },
            ..glyph_box
        }
        .no_cursor(),
    };
    t.set_look(HearthButtons {
        // text_action ("Search your library", "Search Spotify")
        text_action: ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
            pad_x: Slot::Set(BUTTON_PAD),
            radius: Slot::Set(7.),
            text: Slot::Set(13.),
            nowrap: Slot::Set(true),
            rest: Paint { fg: Slot::Set(h(DIM)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(veil(HOVER).into()), fg: Slot::Set(h(INK)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
        // pill_icon_button (the selection bar's queue verbs): a square glyph
        // in the pill, grounded like the pill's text verbs; the glyph lifts
        // to ink on hover
        pill_icon: ButtonLook {
            height: Slot::Set(DensityTable::all(PILL_ICON)),
            width: Slot::Set(PILL_ICON),
            pad_x: Slot::Inherit,
            radius: Slot::Set(8.),
            center: Slot::Set(true),
            icon_size: Slot::Set(PILL_GLYPH),
            rest: Paint { icon: Slot::Set(h(QUIET)), ..Paint::INHERIT },
            hover: Paint { bg: pill.hover.bg, icon: Slot::Set(h(INK)), ..Paint::INHERIT },
            ..pill
        },
        // glyph_button, row_icon_button (a row's or a card's queue verbs, the
        // queue's ×): no ground until hovered, then the glyph brightens. The
        // box and the glyph are sized per call.
        glyph: ButtonLook {
            radius: Slot::Set(7.),
            no_shrink: Slot::Set(true),
            center: Slot::Set(true),
            rest: Paint { icon: Slot::Set(h(QUIET)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(BUTTON_HOVER)), icon: Slot::Set(h(INK)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        },
        transport: transport_looks.transport,
        toggle: transport_looks.toggle,
        inert: transport_looks.inert,
        play: transport_looks.play,
        inert_play: transport_looks.inert_play,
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
    // key_hint ("esc", "⌘,")
    t.set_look(KeyHintLook { text: Slot::Set(11.5), fg: Slot::Set(h(LABEL)) });
    // tip (tooltips): the popover's ground, in the app's font
    t.set_look(TooltipLook {
        font: Slot::Token,
        pad_x: Slot::Set(9.),
        pad_y: Slot::Set(5.),
        radius: Slot::Set(7.),
        border_w: Slot::Set(1.),
        text: Slot::Set(12.),
        paint: Paint { bg: Slot::Set(h(POPOVER)), fg: Slot::Set(h(BODY)), border: Slot::Set(h(EDGE)), icon: Slot::Inherit },
    });
    // pill (the toast, the selection bar): a raised row with a hairline,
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
    // The toast's entrance: it rises 8 pt into place as it fades in
    t.set_look(AppearLook { duration_ms: Slot::Set(180), rise: Slot::Set(8.), easing: Slot::Set(Easing::EaseOutQuint) });
    // The in-between states (markify views/states.rs), today's values exactly:
    // ghost (a loading placeholder) and message (a problem, an empty library).
    // Hearth has no one-line notice.
    t.set_look(StatesLook {
        ghost: GhostLook { bg: Slot::Set(h(HOVER)), max_radius: Slot::Set(6.) },
        message: MessageLook {
            pad_top: Slot::Set(140.),
            badge: Slot::Set(44.),
            badge_bg: Slot::Set(h(HOVER)),
            glyph: Slot::Set(20.),
            glyph_color: Slot::Set(h(DIM)),
            title_gap: Slot::Set(16.),
            title_text: Slot::Set(15.),
            title_weight: Slot::Set(FontWeight::SEMIBOLD),
            title_fg: Slot::Set(h(INK)),
            detail_gap: Slot::Set(6.),
            detail_max_w: Slot::Set(400.),
            detail_text: Slot::Set(13.),
            detail_line: Slot::Set(20.),
            // QUIET, not LABEL: a sentence to read needs 4.5:1
            detail_fg: Slot::Set(h(QUIET)),
            actions_gap: Slot::Set(18.),
        },
        notice: StatesLook::from_tokens(&t).notice,
    });
    // breathing (the loading ghosts): 1.4 s, between 0.55 and full
    t.set_look(BreatheLook { period_ms: Slot::Set(1400), low: Slot::Set(0.55), high: Slot::Set(1.), easing: Slot::Set(Easing::BounceInOut) });
    // context_menu (a row's or a card's right-click menu); its margin from the window's edge in window points
    t.set_look(ContextMenuLook { width: Slot::Set(220.), margin: Slot::Set(8.), margin_zooms: Slot::Set(false), text: Slot::Set(13.5), fg: Slot::Set(h(BODY)) });
    // The command palette (markify views/palette.rs) and the scrim behind it,
    // today's values exactly
    t.set_look(ModalLook {
        scrim: Slot::Set(kiln_ui::theme::hsla(0., 0., 0., 0.35)),
        radius: Slot::Set(12.),
        border_w: Slot::Set(1.),
        paint: Paint { bg: Slot::Set(h(POPOVER)), border: Slot::Set(h(EDGE)), ..Paint::INHERIT },
        shadow: Slot::Set(t.elevation.modal),
    });
    t
}

/// Looks of this app's own button widgets (widgets.rs), beyond kiln-ui's five
/// variants; set in [`kiln_theme`], read when the button renders
#[derive(Clone, Copy, Debug)]
pub struct HearthButtons {
    pub text_action: kiln_ui::ButtonLook,
    pub pill_icon: kiln_ui::ButtonLook,
    pub glyph: kiln_ui::ButtonLook,
    /// music.rs's transport glyphs
    pub transport: kiln_ui::ButtonLook,
    pub toggle: kiln_ui::ButtonLook,
    pub inert: kiln_ui::ButtonLook,
    pub play: kiln_ui::ButtonLook,
    pub inert_play: kiln_ui::ButtonLook,
}

/// The transport looks, built together in [`kiln_theme`]
struct TransportLooks {
    transport: kiln_ui::ButtonLook,
    toggle: kiln_ui::ButtonLook,
    inert: kiln_ui::ButtonLook,
    play: kiln_ui::ButtonLook,
    inert_play: kiln_ui::ButtonLook,
}

impl kiln_ui::theme::Look for HearthButtons {
    fn from_tokens(t: &kiln_ui::Theme) -> Self {
        let ghost = kiln_ui::ButtonLooks::from_tokens(t).ghost;
        HearthButtons { text_action: ghost, pill_icon: ghost, glyph: ghost, transport: ghost, toggle: ghost, inert: ghost, play: ghost, inert_play: ghost }
    }
}

// Music pieces (Markify's own; everything above is Flint's)
/// Album art in a track row
pub const ROW_ART: f32 = 40.;
/// One track row: Flint's row, a little taller for the two-line title
pub const TRACK_ROW: f32 = 56.;
/// Album, playlist and artist page headers
pub const HEADER_ART: f32 = 200.;
/// The now-playing bar's art, and the bar itself
pub const BAR_ART: f32 = 56.;
pub const BAR_HEIGHT: f32 = 80.;
/// The left sidebar and the queue panel
pub const SIDEBAR: f32 = 232.;
pub const QUEUE_PANEL: f32 = 340.;
/// Corner radius of art, by size: small art gets a small radius
pub fn art_radius(size: f32) -> f32 {
    if size <= 48. {
        4.
    } else if size <= 120. {
        6.
    } else {
        8.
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
    fn the_outline_button_is_the_pill_button_plus_its_own() {
        use kiln_ui::theme::{DensityTable, Paint, Slot};
        use kiln_ui::{ButtonLook, ButtonLooks};
        let t = kiln_theme();
        let looks = t.look::<ButtonLooks>();
        // extract-2's outline look, written out
        let outline = ButtonLook {
            height: Slot::Set(DensityTable::all(BUTTON_SMALL)),
            pad_x: Slot::Set(14.),
            my: Slot::Set(0.),
            radius: Slot::Set(7.),
            border_w: Slot::Set(1.),
            no_shrink: Slot::Set(true),
            rest: Paint { fg: Slot::Set(h(BODY)), border: Slot::Set(h(LINE_STRONG)), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(h(BUTTON_HOVER)), fg: Slot::Set(h(INK)), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        };
        assert_eq!(looks.outline, outline);
        // and it follows the pill: everything it doesn't set is the pill's
        assert_eq!(ButtonLook { pad_x: looks.ghost.pad_x, my: looks.ghost.my, border_w: looks.ghost.border_w, rest: looks.ghost.rest, ..looks.outline }, looks.ghost);
    }

    #[test]
    fn every_button_points_but_the_inert_ones_which_also_never_change_on_hover() {
        use kiln_ui::theme::{CursorStyle, Paint, Slot};
        use kiln_ui::{ButtonLooks, ButtonVariant};
        let t = kiln_theme();
        let pointer = Slot::Set(CursorStyle::PointingHand);
        let looks = t.look::<ButtonLooks>();
        let h = t.look::<HearthButtons>();
        for (name, look) in [
            ("primary", looks.primary),
            ("ghost", looks.ghost),
            ("outline", looks.outline),
            ("text_action", h.text_action),
            ("pill_icon", h.pill_icon),
            ("glyph", h.glyph),
            ("transport", h.transport),
            ("toggle", h.toggle),
            ("play", h.play),
        ] {
            assert_eq!(ButtonVariant::Custom(std::sync::Arc::new(look)).resolve(&t).cursor, pointer, "{name}");
        }
        for (name, look) in [("inert", h.inert), ("inert_play", h.inert_play)] {
            let r = ButtonVariant::Custom(std::sync::Arc::new(look)).resolve(&t);
            assert_eq!(r.cursor, Slot::Inherit, "{name}: no pointer");
            assert_eq!((r.hover, r.active), (Paint::INHERIT, Paint::INHERIT), "{name}: nothing on hover or press");
        }
    }

    #[test]
    fn a_veil_over_bg_is_the_grey_it_stands_for() {
        let bg = (BG & 0xff) as f32 / 255.;
        for grey in [ROW, PANEL, HOVER, HOVER_STRONG] {
            let v = veil(grey);
            let over = v.r * v.a + bg * (1. - v.a);
            let want = (grey & 0xff) as f32 / 255.;
            assert!((over - want).abs() < 1.5 / 255., "{grey:06x}: {over} vs {want}");
        }
    }
}
