//! Installing the theme in an app and reading it back through `cx`.

use super::{Appearance, Theme};
use gpui_kit::{App, Global};
use std::sync::Arc;

/// Whether [`install_with`] also projects the theme onto gpui-kit's own
/// component theme. Off by default: projecting changes pixels (input caret,
/// placeholder, selection), so turning it on is its own, visible step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ProjectGpuiKit {
    #[default]
    No,
    Yes,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct InstallOptions {
    pub project_gpui_kit: ProjectGpuiKit,
}

/// The installed theme. Private, so every write goes through [`install`] or
/// [`update_theme`] (which keep the projection in step and refresh windows).
struct InstalledTheme {
    theme: Arc<Theme>,
    options: InstallOptions,
}

impl Global for InstalledTheme {}

/// Install the app's theme, once, at startup (after `gpui_kit::init`)
pub fn install(theme: Theme, cx: &mut App) {
    install_with(theme, InstallOptions::default(), cx)
}

/// [`install`] with options (gpui-kit projection)
pub fn install_with(theme: Theme, options: InstallOptions, cx: &mut App) {
    let theme = Arc::new(theme);
    if options.project_gpui_kit == ProjectGpuiKit::Yes {
        project_gpui_kit(&theme, cx);
    }
    cx.set_global(InstalledTheme { theme, options });
    cx.refresh_windows();
}

/// Edit the installed theme in place, re-project it if projection is on, and
/// refresh every window
pub fn update_theme(cx: &mut App, f: impl FnOnce(&mut Theme)) {
    let (mut theme, options) = match cx.try_global::<InstalledTheme>() {
        Some(installed) => ((*installed.theme).clone(), installed.options),
        None => {
            debug_assert!(false, "kiln_ui::update_theme before kiln_ui::install");
            (Theme::default(), InstallOptions::default())
        }
    };
    f(&mut theme);
    install_with(theme, options, cx);
}

/// Whether a theme has been installed
pub fn is_installed(cx: &App) -> bool {
    cx.has_global::<InstalledTheme>()
}

/// Reading the installed theme. An `Arc`, so no borrow is held on `cx`.
pub trait ThemeExt {
    /// The installed theme. Before [`install`] this panics in debug builds and
    /// returns the neutral default in release builds.
    fn kiln_theme(&self) -> Arc<Theme>;
}

impl ThemeExt for App {
    fn kiln_theme(&self) -> Arc<Theme> {
        match self.try_global::<InstalledTheme>() {
            Some(installed) => installed.theme.clone(),
            None => {
                debug_assert!(false, "kiln_ui theme read before kiln_ui::install");
                Arc::new(Theme::default())
            }
        }
    }
}

/// gpui-kit projection: through `gpui_component::Theme` only, never
/// `gpui_base::Theme` (which `sync_base` overwrites). Mode first, with
/// `Theme::change`, because a mode change reloads that mode's colours; then
/// colours, fonts and caret blink in a second `Theme::update`. `font_size`
/// stays at gpui-kit's 16, since the root sets the rem size from it.
fn project_gpui_kit(theme: &Theme, cx: &mut App) {
    use gpui_kit::component::{Theme as KitTheme, ThemeMode};
    let mode = match theme.appearance {
        Appearance::Dark => ThemeMode::Dark,
        Appearance::Light => ThemeMode::Light,
    };
    KitTheme::change(mode, None, cx);
    let p = theme.palette;
    let fonts = theme.fonts.clone();
    let blink = theme.motion.caret_blink;
    KitTheme::update(cx, move |k| {
        k.colors.background = p.surface;
        k.colors.foreground = p.fg;
        k.colors.muted_foreground = p.fg_muted;
        k.colors.border = p.border;
        // gpui-base's input paints its selection from `accent` (at 0.4)
        k.colors.accent = p.accent;
        k.colors.primary = p.accent;
        k.colors.primary_foreground = p.on_accent;
        k.colors.popover = p.overlay;
        k.colors.danger = p.danger;
        k.colors.ring = p.focus_ring;
        k.colors.caret = p.caret;
        k.colors.selection = p.selection;
        k.font_family = fonts.ui;
        k.mono_font_family = fonts.mono;
        k.cursor_blink = if blink { Default::default() } else { gpui_kit::base::input::CursorBlink::steady() };
    });
}
