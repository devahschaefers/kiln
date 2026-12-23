//! The menu bar: the app menu (Settings, Hide, Quit), File > New Message
//! and Message > Reply, Reply All, Forward.
//! Without it a bundled Flint has no ⌘Q. The app menu's standard entries and
//! their keys are kiln-ui's (`kiln_ui::shell`); the rest are Flint's.

use crate::app::{Forward, NewMessage, OpenSettings, Reply, ReplyAll};
use gpui_kit::*;
use kiln_ui::shell;

pub fn install(cx: &mut App) {
    shell::bind_app_menu_actions(cx);
    cx.set_menus([
        shell::app_menu("Flint", [MenuItem::action("Settings…", OpenSettings), MenuItem::separator()]),
        Menu::new("File").items([MenuItem::action("New Message", NewMessage)]),
        Menu::new("Message").items([
            MenuItem::action("Reply", Reply),
            MenuItem::action("Reply All", ReplyAll),
            MenuItem::action("Forward", Forward),
        ]),
    ]);
}
