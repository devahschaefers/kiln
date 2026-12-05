//! The full-window lyrics view (opens with `L` or the lyrics button in the
//! now-playing bar). The lyrics workstream (`night/2026-12-05-lyrics`) owns
//! this file and fills it in; until then it says so, quietly.
//!
//! Entry point: [`MarkifyApp::render_lyrics`], drawn over the page area while
//! `MarkifyApp::lyrics_open` is set.

use crate::app::MarkifyApp;
use gpui_kit::*;
use hearth::px;
use hearth::theme::*;

impl MarkifyApp {
    pub fn render_lyrics(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        let title = self
            .now
            .track
            .as_ref()
            .map(|t| t.name.clone())
            .unwrap_or_default();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .bg(c(BG))
            .child(
                div()
                    .text_size(px(28.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(INK))
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(c(LABEL))
                    .child("Lyrics aren't here yet."),
            )
            .into_any_element()
    }
}
