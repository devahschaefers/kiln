//! The menu bar: the app menu (Settings, Hide, Quit) and File > New Message.
//! Without it a bundled Flint has no ⌘Q. The app menu's standard entries and
//! their keys are kiln-ui's (`kiln_ui::shell`); Settings… and File are Flint's.

use crate::app::{NewMessage, OpenSettings};
use gpui_kit::*;
use kiln_ui::shell;

pub fn install(cx: &mut App) {
    shell::bind_app_menu_actions(cx);
    cx.set_menus([
        shell::app_menu("Flint", [MenuItem::action("Settings…", OpenSettings), MenuItem::separator()]),
        Menu::new("File").items([MenuItem::action("New Message", NewMessage)]),
    ]);
}
