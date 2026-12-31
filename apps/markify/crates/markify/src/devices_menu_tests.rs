//! The devices menu as it's drawn: `cargo test -p markify --features
//! screenshots devices_menu_tests`

use crate::playlist_tests::Run;
use crate::views::overlays::MENU_WIDEST;
use gpui_kit::*;
use markify_core::connect::cluster::DeviceKind;
use markify_core::player::DeviceChoice;
use markify_core::soloist::SpeakerName;

/// However long the name, "(this Mac)" is all there, on the menu's row
#[::core::prelude::v1::test]
fn this_mac_is_told_apart_whatever_its_name() {
    let mut run = Run::new();
    let longest = "W".repeat(63);
    let mut widths = Vec::new();
    for name in ["Den", &longest] {
        assert_eq!(SpeakerName::new(name).unwrap().as_str(), name, "a name Markify allows");
        run.act(|app, _, cx| {
            app.now.devices = vec![DeviceChoice { id: "x".into(), name: name.into(), kind: DeviceKind::Computer, active: true, ours: true }];
            app.devices_menu(point(px(100.), px(100.)), cx);
        });
        run.settle();
        let note = run.cx.debug_bounds("menu-choice-note").expect("drawn");
        let label = run.cx.debug_bounds("menu-choice-label").expect("drawn");
        assert!(label.size.width > px(0.) && label.right() <= note.left(), "{name}: {label:?}, then {note:?}");
        assert!(note.right() - label.left() < px(MENU_WIDEST), "{name}: {note:?} is off the menu");
        widths.push(note.size.width);
    }
    assert_eq!(widths[0], widths[1], "not squeezed");
}
