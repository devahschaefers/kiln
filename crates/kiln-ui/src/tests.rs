//! Theme tests: look fallback, slot resolution, shadows under zoom, install/read.

use crate::theme::*;
use gpui_kit::{hsla, px, TestAppContext};

#[derive(Clone, Debug, PartialEq)]
struct ProbeLook {
    bg: Slot<gpui_kit::Hsla>,
    radius: f32,
}

impl Look for ProbeLook {
    fn from_tokens(t: &Theme) -> Self {
        ProbeLook { bg: Slot::Set(t.palette.raised), radius: t.radii.md }
    }
}

#[test]
fn a_look_falls_back_to_its_tokens_until_set() {
    let mut t = Theme::dark();
    assert!(!t.has_look::<ProbeLook>());
    let derived = t.look::<ProbeLook>();
    assert_eq!(derived.bg, Slot::Set(t.palette.raised));
    assert_eq!(derived.radius, t.radii.md);

    t.set_look(ProbeLook { bg: Slot::Inherit, radius: 3. });
    assert!(t.has_look::<ProbeLook>());
    assert_eq!(*t.look::<ProbeLook>(), ProbeLook { bg: Slot::Inherit, radius: 3. });

    // Looks travel with clones of the theme
    let copy = t.clone();
    assert_eq!(copy.look::<ProbeLook>().radius, 3.);
}

#[test]
fn slots_resolve_against_tokens() {
    let token = Slot::Set(1.0f32);
    assert_eq!(Slot::Token.resolve(token), Some(1.0));
    assert_eq!(Slot::<f32>::Inherit.resolve(token), None);
    assert_eq!(Slot::Set(2.0).resolve(token), Some(2.0));
    // A token rule that itself inherits sets nothing
    assert_eq!(Slot::<f32>::Token.resolve(Slot::Inherit), None);
    assert_eq!(Slot::<f32>::Token.resolve(Slot::Token), None);
    assert_eq!(Slot::from(4.0f32), Slot::Set(4.0));
}

#[test]
fn paints_layer_and_resolve() {
    let red = hsla(0., 1., 0.5, 1.);
    let blue = hsla(0.6, 1., 0.5, 1.);
    let rest = Paint { bg: Slot::Set(red), fg: Slot::Set(blue), ..Paint::INHERIT };
    let disabled = Paint { bg: Slot::Set(blue), ..Paint::INHERIT };
    let over = disabled.over(rest);
    assert_eq!(over.bg, Slot::Set(blue));
    assert_eq!(over.fg, Slot::Set(blue));
    assert_eq!(over.border, Slot::Inherit);

    let tokens = Paint { bg: Slot::Set(red), fg: Slot::Inherit, ..Paint::TOKEN };
    let resolved = Paint::TOKEN.or_token(tokens);
    assert_eq!(resolved.bg, Slot::Set(red));
    assert_eq!(resolved.fg, Slot::Inherit);
}

#[test]
fn shadows_are_unzoomed_until_rendered() {
    let s = ShadowSpec { color: hsla(0., 0., 0., 0.5), x: 1., y: 16., blur: 48., spread: 2. };
    let one = s.box_shadow_at(1.0);
    assert_eq!(one.offset.x, px(1.));
    assert_eq!(one.offset.y, px(16.));
    assert_eq!(one.blur_radius, px(48.));
    assert_eq!(one.spread_radius, px(2.));
    assert!(!one.inset);
    let big = s.box_shadow_at(1.5);
    assert_eq!(big.offset.y, px(24.));
    assert_eq!(big.blur_radius, px(72.));
    assert_eq!(big.spread_radius, px(3.));
    assert_eq!(big.color, s.color);
}

#[test]
fn density_tables_pick_whole_points() {
    let t = DensityTable::new(28., 32., 36.);
    assert_eq!(t.get(Density::Compact), 28.);
    assert_eq!(t.get(Density::Regular), 32.);
    assert_eq!(t.get(Density::Comfortable), 36.);
    assert_eq!(DensityTable::all(30.).get(Density::Compact), 30.);
}

#[test]
fn the_neutral_default_is_dark_and_has_no_looks() {
    let t = Theme::default();
    assert_eq!(t.appearance, Appearance::Dark);
    assert_eq!(t.palette, Palette::neutral_dark());
    assert_eq!(Theme::light().appearance, Appearance::Light);
    assert!(!t.has_look::<ProbeLook>());
}

#[test]
fn install_then_read_and_update() {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        assert!(!is_installed(cx));
        let mut theme = Theme::light();
        theme.radii.md = 9.;
        theme.set_look(ProbeLook { bg: Slot::Inherit, radius: 5. });
        install(theme, cx);
        assert!(is_installed(cx));

        let read = cx.kiln_theme();
        assert_eq!(read.appearance, Appearance::Light);
        assert_eq!(read.radii.md, 9.);
        assert_eq!(read.look::<ProbeLook>().radius, 5.);

        update_theme(cx, |t| t.density = Density::Compact);
        let after = cx.kiln_theme();
        assert_eq!(after.density, Density::Compact);
        // The earlier Arc still holds what it read; looks survive the update
        assert_eq!(read.density, Density::Regular);
        assert_eq!(after.look::<ProbeLook>().radius, 5.);
    });
}

/// What gpui-kit's own widgets read once projection is on (theme-api §2):
/// gpui-base's input resolves its placeholder, caret and selection from the
/// Base tokens, which `sync_base` builds from gpui-component's theme
#[test]
fn projection_reaches_gpui_base_through_the_component_theme() {
    use gpui_kit::base::input::InputEditorStyle;
    use gpui_kit::base::{Theme as BaseTheme, ThemeAppearance};
    use gpui_kit::component::Theme as KitTheme;
    let cx = TestAppContext::single();
    cx.update(|cx| {
        gpui_kit::init(cx);
        // Projection off (the default): gpui-kit keeps its own light theme
        install(Theme::dark(), cx);
        assert!(!KitTheme::global(cx).is_dark());
        assert_eq!(BaseTheme::global(cx).appearance, ThemeAppearance::Light);

        let mut theme = Theme::dark();
        theme.fonts.ui = "Probe Sans".into();
        let p = theme.palette;
        install_with(theme, InstallOptions { project_gpui_kit: ProjectGpuiKit::Yes }, cx);
        let kit = KitTheme::global(cx);
        assert!(kit.is_dark());
        assert_eq!(kit.font_family.as_ref(), "Probe Sans");
        assert_eq!(kit.font_size, px(16.), "the root's rem size stays gpui-kit's");
        let base = BaseTheme::global(cx);
        assert_eq!(base.appearance, ThemeAppearance::Dark);
        let t = &base.tokens.colors;
        assert_eq!((t.foreground, t.muted_foreground, t.accent, t.border), (p.fg, p.fg_muted, p.accent, p.border));
        assert_eq!((t.background, t.surface, t.selection), (p.surface, p.overlay, p.selection));
        // An input nothing styles: caret in the foreground, placeholder in
        // fg_muted, selection the accent at 0.4
        let input = InputEditorStyle::default().resolved(&base.tokens);
        assert_eq!(input.caret, p.fg);
        assert_eq!(input.muted_foreground, p.fg_muted);
        assert_eq!(input.selection, hsla(p.accent.h, p.accent.s, p.accent.l, 0.4));
        assert!(base.cursor_blink.interval().is_some(), "carets blink by default");

        // update_theme re-projects
        update_theme(cx, |t| {
            t.palette.fg = hsla(0., 0., 0.5, 1.);
            t.motion.caret_blink = false;
        });
        let base = BaseTheme::global(cx);
        assert_eq!(base.tokens.colors.foreground, hsla(0., 0., 0.5, 1.));
        assert_eq!(base.cursor_blink.interval(), None, "a steady caret");
        assert_eq!(KitTheme::global(cx).font_size, px(16.));
    });
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "before kiln_ui::install")]
fn reading_before_install_panics_in_debug() {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        let _ = cx.kiln_theme();
    });
}

/// A component sizes at the zoom of the piece it was built in
/// (`zoom::scoped`), though GPUI renders it after that scope has ended; built
/// outside any scope, at the chosen zoom
#[test]
fn components_size_at_the_zoom_they_were_built_in() {
    use crate::zoom::{scoped, set_zoom, TEST_LOCK};
    use crate::{Button, ButtonLook, ButtonLooks, ButtonVariant, ContextMenu, ContextMenuLook, KeyHint, KeyHintLook};
    use gpui_kit::{canvas, div, Bounds, IntoElement, ParentElement, Pixels, Styled, Window};
    use std::cell::Cell;
    use std::rc::Rc;

    let _zoom = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_zoom(3.0);
    type Probe = Rc<Cell<Bounds<Pixels>>>;
    let probes: [Probe; 6] = Default::default();
    let mine = probes.clone();

    struct View([Probe; 6]);
    impl gpui_kit::Render for View {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let probe = |cell: &Probe| {
                let cell = cell.clone();
                canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
            };
            let p = &self.0;
            let build = |i: usize| {
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(Button::bare(("b", i)).variant(ButtonVariant::Ghost).relative().child(probe(&p[i])))
                    .child(KeyHint::new("esc").relative().child(probe(&p[i + 1])))
                    .child(ContextMenu::new(Default::default(), gpui_kit::px(400.)).relative().child(probe(&p[i + 2])))
            };
            div().child(scoped(1.5, || build(0))).child(build(3))
        }
    }

    let mut cx = TestAppContext::single();
    cx.update(|cx| {
        let mut t = Theme::dark();
        let ghost = ButtonLook { width: Slot::Set(20.), ..ButtonLook::INHERIT };
        let looks = ButtonLooks::from_tokens(&t);
        t.set_look(ButtonLooks { ghost, ..looks });
        t.set_look(KeyHintLook { text: Slot::Set(10.), ..KeyHintLook::INHERIT });
        t.set_look(ContextMenuLook { width: Slot::Set(100.), ..ContextMenuLook::INHERIT });
        install(t, cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| View(mine));
    vcx.run_until_parked();
    set_zoom(1.0);
    let [button, hint, menu, button3, hint3, menu3] = probes.map(|p| p.get());
    assert_eq!(button.size.width, px(30.), "the button's look at the piece's 150%");
    assert_eq!(button3.size.width, px(60.), "and at the chosen 300% outside it");
    // (inside the panel's hairline border, which doesn't zoom)
    assert_eq!(menu3.size.width - menu.size.width, px(150.), "the menu's panel at 150% and 300%");
    // (a line's height is rounded to device pixels, so within one point of twice)
    let (h, h3) = (f32::from(hint.size.height), f32::from(hint3.size.height));
    assert!(h > 10. && (h3 - 2. * h).abs() <= 1., "the hint's text at 150% and 300%: {h} and {h3}");
}
