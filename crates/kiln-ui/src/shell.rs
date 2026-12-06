//! The window shell every Kiln app has: the main window's options, quitting
//! once the last window closes, the band that drags a titlebar-less window,
//! the root view's frame, the standard app menu and its actions, and the zoom
//! keys. Each app keeps its own title, sizes, menus and actions; nothing here
//! adds a menu or a key on its own.
//!
//! ```ignore
//! gpui_kit::application().run(|cx| {
//!     gpui_kit::init(cx);
//!     kiln_ui::install(theme::kiln_theme(), cx);
//!     shell::bind_app_menu_actions(cx);
//!     cx.set_menus([shell::app_menu("Flint", [MenuItem::action("Settings…", OpenSettings), MenuItem::separator()])]);
//!     shell::quit_when_last_window_closes(cx);
//!     WindowSpec::new("Flint", size(px(1440.), px(900.)), size(px(800.), px(600.)))
//!         .transparent_titlebar(Some(point(px(20.), px(18.))))
//!         .open(cx, |window, cx| cx.new(|cx| App::new(window, cx)));
//! });
//! ```

use crate::theme::{Look, Slot, Theme, ThemeExt};
use crate::zoom::px;
use gpui_kit::{
    actions, div, Action, App, Bounds, Div, Entity, Hsla, InteractiveElement, KeyBinding, Menu, MenuItem,
    MouseButton, Pixels, Point, Render, SharedString, Size, Stateful, Styled,
    SystemMenuType, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
};

/// The main window: its title, size (centred on the screen), least size, and
/// whether the app draws under a transparent titlebar. Sizes are window
/// points (not zoomed).
#[derive(Clone, Debug)]
pub struct WindowSpec {
    pub title: SharedString,
    pub size: Size<Pixels>,
    pub min_size: Size<Pixels>,
    /// `Some`: the titlebar is transparent and the app's view reaches the
    /// window's top edge; the inner `Option` places the traffic lights
    /// (`None`: where the platform puts them)
    pub transparent_titlebar: Option<Option<Point<Pixels>>>,
    pub kind: WindowKind,
}

impl WindowSpec {
    /// A normal window `size` big, centred, never smaller than `min_size`,
    /// with the platform's titlebar
    pub fn new(title: impl Into<SharedString>, size: Size<Pixels>, min_size: Size<Pixels>) -> Self {
        Self { title: title.into(), size, min_size, transparent_titlebar: None, kind: WindowKind::Normal }
    }

    /// No titlebar drawn: the view reaches the top edge (pair it with a
    /// [`drag_band`]); `traffic_lights` places the window controls
    pub fn transparent_titlebar(mut self, traffic_lights: Option<Point<Pixels>>) -> Self {
        self.transparent_titlebar = Some(traffic_lights);
        self
    }

    /// The window's kind (a screenshot run floats as a `PopUp`, so a tiling
    /// window manager leaves its size alone)
    pub fn kind(mut self, kind: WindowKind) -> Self {
        self.kind = kind;
        self
    }

    /// GPUI's options for this window, centred on the main display
    pub fn options(&self, cx: &App) -> WindowOptions {
        let bounds = Bounds::centered(None, self.size, cx);
        let (appears_transparent, traffic_light_position) = match self.transparent_titlebar {
            Some(lights) => (true, lights),
            None => (false, None),
        };
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(self.min_size),
            titlebar: Some(TitlebarOptions { title: Some(self.title.clone()), appears_transparent, traffic_light_position }),
            window_background: WindowBackgroundAppearance::Opaque,
            kind: self.kind.clone(),
            ..Default::default()
        }
    }

    /// Opens the window with `build` as its root view (inside GPUI Kit's
    /// `Root`) and brings the app to the front. Panics if the window can't
    /// be opened: an app with no window has nothing to show.
    pub fn open<V: Render>(&self, cx: &mut App, build: impl FnOnce(&mut Window, &mut App) -> Entity<V>) {
        let options = self.options(cx);
        gpui_kit::open_window(options, cx, build).expect("open window");
        cx.activate(true);
    }
}

/// Quit once the last window has closed
pub fn quit_when_last_window_closes(cx: &mut App) {
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

/// The band that stands in for a titlebar: a press drags the window, a
/// double-click does what the platform's titlebar does (zoom or minimise).
/// Its size and place are the app's (`.h(..)`, `.absolute()`, ...). Element
/// id `"drag-band"`.
pub fn drag_band() -> Stateful<Div> {
    div().id("drag-band").on_mouse_down(MouseButton::Left, |ev, window, _| {
        if ev.click_count >= 2 {
            window.titlebar_double_click();
        } else {
            window.start_window_move();
        }
    })
}

/// The root view's ground and the text everything in it inherits
#[derive(Clone, Debug, PartialEq)]
pub struct RootLook {
    /// `Token`: the palette's surface
    pub bg: Slot<Hsla>,
    /// `Token`: the palette's foreground
    pub fg: Slot<Hsla>,
    /// `Token`: the theme's UI font
    pub font: Slot<SharedString>,
    /// `Token`: the body text size
    pub text: Slot<f32>,
}

impl RootLook {
    /// Every field `Inherit`
    pub const INHERIT: RootLook = RootLook { bg: Slot::Inherit, fg: Slot::Inherit, font: Slot::Inherit, text: Slot::Inherit };
    /// Every field `Token`
    pub const TOKEN: RootLook = RootLook { bg: Slot::Token, fg: Slot::Token, font: Slot::Token, text: Slot::Token };

    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> RootLook {
        let l = theme.look::<RootLook>();
        let t = RootLook::from_tokens(theme);
        RootLook {
            bg: l.bg.or_token(t.bg),
            fg: l.fg.or_token(t.fg),
            font: l.font.clone().or_token_ref(t.font),
            text: l.text.or_token(t.text),
        }
    }

    fn apply<E: Styled>(&self, mut el: E) -> E {
        if let Some(bg) = self.bg.value() {
            el = el.bg(bg);
        }
        if let Slot::Set(font) = &self.font {
            el = el.font_family(font.clone());
        }
        if let Some(size) = self.text.value() {
            el = el.text_size(px(size));
        }
        if let Some(fg) = self.fg.value() {
            el = el.text_color(fg);
        }
        el
    }
}

impl Look for RootLook {
    fn from_tokens(t: &Theme) -> Self {
        RootLook {
            bg: Slot::Set(t.palette.surface),
            fg: Slot::Set(t.palette.fg),
            font: Slot::Set(t.fonts.ui.clone()),
            text: Slot::Set(t.text.body.size),
        }
    }
}

/// The root view's frame: the whole window, a column, on the app's ground
/// in its text ([`RootLook`]). Styles set after it win.
pub fn root_frame<E: Styled>(el: E, cx: &App) -> E {
    RootLook::resolve(&cx.kiln_theme()).apply(el.relative().size_full().flex().flex_col())
}

actions!(kiln_shell, [Quit, Hide, HideOthers, ShowAll]);

/// What the standard app menu's entries do, and their keys: ⌘Q quits, ⌘H
/// hides the app, ⌥⌘H hides the others. An app that calls this has ⌘Q even
/// before it sets a menu bar.
pub fn bind_app_menu_actions(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
    ]);
}

/// The standard app menu (the one named after the app): the app's own
/// entries first (`lead`, e.g. Settings… and a separator), then Services,
/// Hide, Hide Others, Show All and Quit. Its actions need
/// [`bind_app_menu_actions`].
pub fn app_menu(name: &str, lead: impl IntoIterator<Item = MenuItem>) -> Menu {
    let mut items: Vec<MenuItem> = lead.into_iter().collect();
    items.extend([
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action(format!("Hide {name}"), Hide),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action(format!("Quit {name}"), Quit),
    ]);
    Menu::new(name.to_string()).items(items)
}

/// The zoom keys, global (no context, so they work in text fields too):
/// ⌘= ⌘+ ⇧⌘= zoom in, ⌘- out, ⌘0 back to 100%. ⌘ is GPUI's `cmd` (Super on
/// Linux); on Windows it's Ctrl.
pub fn zoom_bindings<I: Action + Clone, O: Action, R: Action>(zoom_in: I, zoom_out: O, reset: R) -> [KeyBinding; 5] {
    #[cfg(target_os = "windows")]
    let keys = ["ctrl-=", "ctrl-+", "ctrl-shift-=", "ctrl--", "ctrl-0"];
    #[cfg(not(target_os = "windows"))]
    let keys = ["cmd-=", "cmd-+", "cmd-shift-=", "cmd--", "cmd-0"];
    [
        KeyBinding::new(keys[0], zoom_in.clone(), None),
        KeyBinding::new(keys[1], zoom_in.clone(), None),
        KeyBinding::new(keys[2], zoom_in, None),
        KeyBinding::new(keys[3], zoom_out, None),
        KeyBinding::new(keys[4], reset, None),
    ]
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{install, Appearance, Palette};
    use gpui_kit::{canvas, point, px as wpx, size, Bounds, ParentElement, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    actions!(shell_test, [Settings, ZoomIn, ZoomOut, ZoomReset]);

    fn entries(menu: &Menu) -> Vec<String> {
        menu.items
            .iter()
            .map(|i| match i {
                MenuItem::Separator => "-".to_string(),
                MenuItem::Action { name, action, .. } => format!("{name}={}", action.name()),
                MenuItem::SystemMenu(m) => format!("[{}]", m.name),
                MenuItem::Submenu(m) => format!("{}>", m.name),
            })
            .collect()
    }

    #[test]
    fn the_app_menu_puts_the_apps_entries_before_the_standard_ones() {
        let menu = app_menu("Ember", [MenuItem::action("Settings…", Settings), MenuItem::separator()]);
        assert_eq!(menu.name.as_ref(), "Ember");
        assert_eq!(
            entries(&menu),
            [
                "Settings…=shell_test::Settings",
                "-",
                "[Services]",
                "-",
                "Hide Ember=kiln_shell::Hide",
                "Hide Others=kiln_shell::HideOthers",
                "Show All=kiln_shell::ShowAll",
                "-",
                "Quit Ember=kiln_shell::Quit",
            ]
        );
        assert_eq!(entries(&app_menu("Ember", [])).len(), 7, "nothing of the app's own unless given");
    }

    #[test]
    fn zoom_keys_are_global_and_in_order() {
        let keys = zoom_bindings(ZoomIn, ZoomOut, ZoomReset);
        let names: Vec<&str> = keys.iter().map(|k| k.action().name()).collect();
        assert_eq!(names, ["shell_test::ZoomIn", "shell_test::ZoomIn", "shell_test::ZoomIn", "shell_test::ZoomOut", "shell_test::ZoomReset"]);
        assert!(keys.iter().all(|k| k.predicate().is_none()), "no context: they work in text fields too");
        #[cfg(not(target_os = "windows"))]
        {
            for (k, typed) in keys.iter().zip(["cmd-=", "cmd-+", "cmd-shift-=", "cmd--", "cmd-0"]) {
                assert_eq!(k.keystrokes(), KeyBinding::new(typed, ZoomIn, None).keystrokes(), "{typed}");
            }
        }
    }

    #[test]
    fn window_options_follow_the_spec() {
        let cx = TestAppContext::single();
        cx.update(|cx| {
            let plain = WindowSpec::new("Ember", size(wpx(1000.), wpx(700.)), size(wpx(600.), wpx(400.))).options(cx);
            let bar = plain.titlebar.as_ref().expect("a titlebar");
            assert_eq!(bar.title.as_ref().map(|t| t.as_ref()), Some("Ember"));
            let appears = bar.appears_transparent;
            assert!(!appears);
            assert_eq!(plain.kind, WindowKind::Normal);
            assert_eq!(plain.window_min_size, Some(size(wpx(600.), wpx(400.))));
            let Some(WindowBounds::Windowed(b)) = plain.window_bounds else { panic!("windowed") };
            assert_eq!(b.size, size(wpx(1000.), wpx(700.)));
            assert_eq!(plain.window_background, WindowBackgroundAppearance::Opaque);

            let lights = point(wpx(20.), wpx(18.));
            let bare = WindowSpec::new("Ember", size(wpx(1000.), wpx(700.)), size(wpx(600.), wpx(400.)))
                .transparent_titlebar(Some(lights))
                .kind(WindowKind::PopUp)
                .options(cx);
            let bar = bare.titlebar.expect("a titlebar");
            assert!(bar.appears_transparent);
            assert_eq!(bar.traffic_light_position, Some(lights));
            assert_eq!(bare.kind, WindowKind::PopUp);
        });
    }

    #[test]
    fn the_root_look_falls_back_to_the_tokens() {
        let mut t = Theme::new(Appearance::Dark, Palette::neutral_dark());
        let tokens = RootLook::resolve(&t);
        assert_eq!(tokens.bg, Slot::Set(t.palette.surface));
        assert_eq!(tokens.fg, Slot::Set(t.palette.fg));
        assert_eq!(tokens.font, Slot::Set(t.fonts.ui.clone()));
        assert_eq!(tokens.text, Slot::Set(t.text.body.size));
        t.set_look(RootLook { text: Slot::Set(14.), bg: Slot::Inherit, ..RootLook::TOKEN });
        let r = RootLook::resolve(&t);
        assert_eq!((r.text, r.bg, r.fg), (Slot::Set(14.), Slot::Inherit, Slot::Set(t.palette.fg)));
        let s = r.apply(div()).style().clone();
        assert_eq!(s.background, None, "Inherit sets no ground");
        assert_eq!(s.text.color, Some(t.palette.fg));
    }

    #[test]
    fn the_root_frame_fills_the_window_and_the_band_lays_out_like_a_div() {
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        type Probe = Rc<Cell<Bounds<Pixels>>>;
        let (root, band): (Probe, Probe) = Default::default();
        let (r2, b2) = (root.clone(), band.clone());
        struct View(Probe, Probe);
        impl Render for View {
            fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
                let probe = |cell: Probe| canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                root_frame(div(), cx)
                    .child(probe(self.0.clone()))
                    .child(drag_band().h(px(30.)).flex_shrink_0().relative().child(probe(self.1.clone())))
            }
        }
        let mut cx = TestAppContext::single();
        cx.update(|cx| install(Theme::new(Appearance::Dark, Palette::neutral_dark()), cx));
        let (_view, vcx) = cx.add_window_view(|_, _| View(r2, b2));
        vcx.run_until_parked();
        let viewport = vcx.update(|window, _| window.viewport_size());
        let (root, band) = (root.get(), band.get());
        assert_eq!(root.size, viewport, "the whole window");
        assert_eq!(band.origin, root.origin, "the band at the top");
        assert_eq!((band.size.width, band.size.height), (root.size.width, wpx(30.)), "a full-width row, as tall as the app says");
    }
}
