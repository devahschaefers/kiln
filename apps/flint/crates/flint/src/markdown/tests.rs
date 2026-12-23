//! The editor driven as a person drives it: keys through the real bindings,
//! the mouse through the window, the input method through its handler.

use super::layout::Place;
use super::BodyEditor;
use crate::theme::kiln_theme;
use gpui_kit::base::input::InputEvent;
use core::prelude::v1::test; // (what `gpui::test` expands to, not the one below)
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

struct Page {
    editor: Entity<BodyEditor>,
    fill: bool,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(400.))
            .h(px(240.))
            .text_size(px(14.5))
            .line_height(px(24.))
            .child(BodyEditor::area(&self.editor, self.fill))
    }
}

/// An editor holding `text`, focused, the caret at its end
fn open<'a>(text: &str, cx: &'a mut TestAppContext) -> (Entity<BodyEditor>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        let mut theme = kiln_theme();
        theme.motion.caret_blink = false;
        let options = kiln_ui::theme::InstallOptions { project_gpui_kit: kiln_ui::theme::ProjectGpuiKit::Yes };
        kiln_ui::install_with(theme, options, cx);
    });
    let text = text.to_string();
    let (page, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| {
            let mut e = BodyEditor::new(window, cx).placeholder("Write").auto_grow(2, 6);
            e.set_value(text.clone(), window, cx);
            e.focus(window, cx);
            e.set_selected_range(text.len()..text.len(), cx);
            e
        });
        Page { editor, fill: true }
    });
    let editor = page.read_with(cx, |p, _| p.editor.clone());
    cx.run_until_parked();
    (editor, cx)
}

fn text(e: &Entity<BodyEditor>, cx: &mut VisualTestContext) -> String {
    e.read_with(cx, |e, _| {
        let mut s = e.value().to_string();
        let range = e.selected_range();
        if !range.is_empty() {
            s.insert(range.end, '|');
        }
        s.insert(range.start, '|');
        s
    })
}

/// Where a place in the text is on screen
fn point_of(e: &Entity<BodyEditor>, at: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
    e.read_with(cx, |e, _| {
        let caret = e.layout().caret(e.doc(), Place { at, upper: false });
        caret.center() + point(px(0.), e.scroll_y())
    })
}

const MOD: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

#[::gpui::test]
fn typing_a_list_and_leaving_it(cx: &mut TestAppContext) {
    let (e, cx) = open("", cx);
    cx.simulate_input("- one");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("two");
    cx.simulate_keystrokes("tab enter");
    cx.simulate_input("three");
    assert_eq!(text(&e, cx), "- one\n  - two\n  - three|");
    cx.simulate_keystrokes("shift-tab enter enter");
    cx.simulate_input("done");
    assert_eq!(text(&e, cx), "- one\n  - two\n- three\n\ndone|");
}

#[::gpui::test]
fn undo_and_redo_keep_the_caret(cx: &mut TestAppContext) {
    let (e, cx) = open("", cx);
    cx.simulate_input("- one two");
    cx.simulate_keystrokes("enter");
    let undo = format!("{MOD}-z");
    cx.simulate_keystrokes(&undo);
    assert_eq!(text(&e, cx), "- one two|");
    cx.simulate_keystrokes(&undo);
    assert_eq!(text(&e, cx), "- one |");
    let redo = if cfg!(target_os = "macos") { "cmd-shift-z" } else { "ctrl-y" };
    cx.simulate_keystrokes(&format!("{redo} {redo}"));
    assert_eq!(text(&e, cx), "- one two\n- |");
}

#[::gpui::test]
fn copy_cut_and_paste_are_the_markdown(cx: &mut TestAppContext) {
    let (e, cx) = open("a **b** c", cx);
    cx.simulate_keystrokes(&format!("{MOD}-a {MOD}-x"));
    assert_eq!(text(&e, cx), "|");
    cx.simulate_keystrokes(&format!("{MOD}-v {MOD}-v"));
    assert_eq!(text(&e, cx), "a **b** ca **b** c|");
    cx.write_to_clipboard(ClipboardItem::new_string("x\r\ny".into()));
    cx.simulate_keystrokes(&format!("{MOD}-a {MOD}-v"));
    assert_eq!(text(&e, cx), "x\ny|");
}

#[::gpui::test]
fn the_caret_steps_through_shown_markers(cx: &mut TestAppContext) {
    let (e, cx) = open("é **🙂** x", cx);
    // x, the space, each star of the closing marker, the emoji: one key each
    cx.simulate_keystrokes("left left left left left");
    assert_eq!(text(&e, cx), "é **|🙂** x");
    cx.simulate_keystrokes("shift-right");
    assert_eq!(text(&e, cx), "é **|🙂|** x");
    cx.simulate_keystrokes("backspace home");
    assert_eq!(text(&e, cx), "|é **** x");
}

#[::gpui::test]
fn home_goes_to_the_text_then_the_marker(cx: &mut TestAppContext) {
    let (e, cx) = open("- item", cx);
    cx.simulate_keystrokes("home");
    assert_eq!(text(&e, cx), "- |item");
    cx.simulate_keystrokes("home");
    assert_eq!(text(&e, cx), "|- item");
    cx.simulate_keystrokes("end");
    assert_eq!(text(&e, cx), "- item|");
}

#[::gpui::test]
fn up_and_down_cross_headings_wraps_and_blocks(cx: &mut TestAppContext) {
    let long = "word ".repeat(60);
    let md = format!("top\n# Title\n{long}\n```\ncode\n```\nend");
    let (e, cx) = open(&md, cx);
    let rows = e.read_with(cx, |e, _| (e.layout().height / px(24.)).floor() as usize);
    let mut seen = vec![];
    for _ in 0..rows + 4 {
        cx.simulate_keystrokes("up");
        seen.push(e.read_with(cx, |e, _| e.cursor()));
    }
    assert!(seen.windows(2).all(|w| w[1] < w[0] || w[1] == 0), "each Up goes up: {seen:?}");
    assert_eq!(seen.last(), Some(&0));
    for _ in 0..rows + 4 {
        cx.simulate_keystrokes("down");
    }
    assert_eq!(e.read_with(cx, |e, _| e.cursor()), md.len());
}

#[::gpui::test]
fn a_wrapped_row_has_its_own_end(cx: &mut TestAppContext) {
    let (e, cx) = open(&"word ".repeat(60), cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-up" } else { "ctrl-home" });
    cx.simulate_keystrokes("end");
    let first = e.read_with(cx, |e, _| (e.head(), e.layout().caret(e.doc(), e.head())));
    assert!(first.0.at > 0 && first.0.at < 300 && first.0.upper, "{:?}", first.0);
    assert_eq!(first.1.top(), px(0.), "drawn at the end of the first row");
    cx.simulate_keystrokes("home");
    assert_eq!(e.read_with(cx, |e, _| e.cursor()), 0);
}

#[::gpui::test]
fn clicks_land_where_the_text_is(cx: &mut TestAppContext) {
    let md = "# Title\n- one **two** three\n> quoted\n\nlast";
    let (e, cx) = open(md, cx);
    for word in ["Title", "one", "three", "quoted", "last"] {
        // (In the word, not at its edge)
        let at = md.find(word).unwrap() + 2;
        let p = point_of(&e, at, cx);
        cx.simulate_click(p, Modifiers::default());
        assert_eq!(e.read_with(cx, |e, _| e.cursor()), at, "{word}");
    }
}

#[::gpui::test]
fn a_dragged_selection_ignores_markers_appearing(cx: &mut TestAppContext) {
    let md = "a **bold** word\nlast";
    let (e, cx) = open(md, cx);
    let (from, to) = (point_of(&e, 5, cx), point_of(&e, 13, cx));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to + point(px(0.), px(1.)), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(text(&e, cx), "a **b|old** wo|rd\nlast");
    assert!(!e.read_with(cx, |e, _| e.dragging()));
}

/// The press and the release of a quick click come between two frames
#[::gpui::test]
fn a_quick_click_is_no_drag(cx: &mut TestAppContext) {
    let (e, cx) = open("a **bold** word", cx);
    let position = point_of(&e, 6, cx);
    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
    cx.update(|window, cx| {
        let down = MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false };
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
    });
    assert!(!e.read_with(cx, |e, _| e.dragging()));
}

#[::gpui::test]
fn double_click_takes_the_word(cx: &mut TestAppContext) {
    let (e, cx) = open("a **bold** word", cx);
    let position = point_of(&e, 6, cx);
    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
    cx.simulate_event(MouseDownEvent { button, position, modifiers, click_count: 2, first_mouse: false });
    cx.simulate_event(MouseUpEvent { button, position, modifiers, click_count: 2 });
    assert_eq!(text(&e, cx), "a **|bold|** word");
}

#[::gpui::test]
fn an_input_method_composes_in_place(cx: &mut TestAppContext) {
    let (e, cx) = open("é🙂 ", cx);
    let step = |s: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            e.update(cx, |e, cx| e.replace_and_mark_text_in_range(None, s, None, window, cx));
        });
    };
    step("に", cx);
    step("にほん", cx);
    assert_eq!(text(&e, cx), "é🙂 にほん|");
    cx.update(|window, cx| {
        e.update(cx, |e, cx| {
            // In UTF-16: é 1, 🙂 2, space 1
            assert_eq!(e.marked_text_range(window, cx), Some(4..7));
            e.replace_text_in_range(None, "日本", window, cx);
            assert_eq!(e.marked_text_range(window, cx), None);
            assert_eq!(e.selected_text_range(false, window, cx).map(|s| s.range), Some(6..6));
            assert_eq!(e.text_for_range(1..5, &mut None, window, cx).as_deref(), Some("🙂 日"));
        })
    });
    assert_eq!(text(&e, cx), "é🙂 日本|");
    cx.simulate_keystrokes(&format!("{MOD}-z"));
    assert_eq!(text(&e, cx), "é🙂 |", "the whole composition is one step");
}

#[::gpui::test]
fn bullets_line_up_under_numbers(cx: &mut TestAppContext) {
    for md in ["1. yes\n2. no\n\nand\n\n- so\n- not\n\nEnd", "> 1. yes\n>\n> and\n>\n> - so\n\nEnd"] {
        let (e, cx) = open(md, cx);
        e.read_with(cx, |e, _| {
            let marked: Vec<_> = e.layout().lines.iter().map(|l| &l.shaped).filter_map(|s| Some((s, s.prefix.as_ref()?))).collect();
            let (number, digit) = marked[0];
            let middle = number.prefix_x + digit.x_for_index(1) / 2.;
            for (line, marker) in &marked {
                let own = line.prefix_x + marker.x_for_index(if marker.text.ends_with('.') { 1 } else { marker.text.len() }) / 2.;
                assert!((own - middle).abs() < px(1.), "{:?} at {own}, not {middle}", marker.text);
                assert_eq!(line.x, number.x);
            }
            assert!(marked.iter().any(|(_, m)| m.text.starts_with('•')));
        });
    }
}

#[::gpui::test]
fn only_what_changed_is_shaped_again(cx: &mut TestAppContext) {
    let md: String = (0..2000).map(|i| format!("Line {i} with **bold** and `code`\n- item {i}\n\n")).collect();
    let (e, cx) = open(&md, cx);
    let (all, shaped) = e.read_with(cx, |e, _| (e.layout().lines.len(), e.layout().shaped));
    assert!(shaped > 0 && all == 6001);
    e.update(cx, |e, cx| e.set_selected_range(6..6, cx));
    cx.run_until_parked();
    cx.simulate_input("x");
    let shaped = e.read_with(cx, |e, _| e.layout().shaped);
    assert_eq!(shaped, 1);
    // A new line moves the rest without shaping it
    cx.simulate_keystrokes("enter");
    assert!(e.read_with(cx, |e, _| e.layout().shaped) <= 2);
}

#[::gpui::test]
fn the_caret_stays_in_view(cx: &mut TestAppContext) {
    let (e, cx) = open("", cx);
    for _ in 0..40 {
        cx.simulate_keystrokes("enter");
    }
    let bottom = |e: &Entity<BodyEditor>, cx: &mut VisualTestContext| {
        e.read_with(cx, |e, _| e.layout().caret(e.doc(), e.head()).bottom() + e.scroll_y())
    };
    let at = bottom(&e, cx);
    assert!(at > px(200.) && at <= px(240.), "{at:?}");
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-up" } else { "ctrl-home" });
    assert_eq!(e.read_with(cx, |e, _| e.scroll_y()), px(0.));
}

#[::gpui::test]
fn setting_the_value_is_not_an_edit(cx: &mut TestAppContext) {
    let (e, cx) = open("old", cx);
    let changes = Rc::new(Cell::new(0));
    let seen = changes.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&e, move |_, ev: &InputEvent, _| {
            if let InputEvent::Change = ev {
                seen.set(seen.get() + 1);
            }
        })
    });
    cx.update(|window, cx| e.update(cx, |e, cx| e.set_value("new", window, cx)));
    cx.simulate_keystrokes(&format!("{MOD}-z"));
    assert_eq!((text(&e, cx).as_str(), changes.get()), ("|new", 0));
    cx.simulate_input("x");
    assert_eq!(changes.get(), 1);
}

#[::gpui::test]
fn the_toolbar_wraps_and_unwraps(cx: &mut TestAppContext) {
    use crate::views::editor::{apply, apply_slash, EditOp};
    let (e, cx) = open("one two", cx);
    e.update(cx, |e, cx| e.set_selected_range(4..7, cx));
    let run = |op, cx: &mut VisualTestContext| cx.update(|window, cx| apply(&e, op, window, cx));
    run(EditOp::Bold, cx);
    assert_eq!(text(&e, cx), "one **|two|**");
    run(EditOp::Italic, cx);
    assert_eq!(text(&e, cx), "one ***|two|***");
    run(EditOp::Italic, cx);
    run(EditOp::Bold, cx);
    assert_eq!(text(&e, cx), "one |two|");
    run(EditOp::Bullets, cx);
    assert_eq!(text(&e, cx), "- one two|");
    run(EditOp::Bullets, cx);
    run(EditOp::Heading, cx);
    assert_eq!(text(&e, cx), "# one two|");
    cx.update(|window, cx| {
        e.update(cx, |e, cx| {
            e.set_value("/", window, cx);
            e.set_selected_range(1..1, cx);
        });
        apply_slash(&e, EditOp::Code, window, cx);
    });
    assert_eq!(text(&e, cx), "```\n|\n```");
}
