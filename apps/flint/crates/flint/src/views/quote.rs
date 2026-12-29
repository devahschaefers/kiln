//! The quoted original under a reply or a forward while it is being written:
//! out of the way behind "•••", where it can be read or left out.

use crate::app::*;
use crate::theme::*;
use crate::util::replying::Quote;
use crate::views::thread::ReplyMode;
use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// Most of a quote's text laid out in its preview
const PREVIEW_CHARS: usize = 6000;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuoteState {
    quote: Option<Quote>,
    /// Left out by the user; kept so they can change their mind
    removed: bool,
    open: bool,
}

impl QuoteState {
    pub fn new(quote: Option<Quote>) -> Self {
        QuoteState { quote, ..Default::default() }
    }

    /// The quote to send, unless it was left out
    pub fn get(&self) -> Option<&Quote> {
        self.quote.as_ref().filter(|_| !self.removed)
    }
}

/// The quote as it reads beside the bar drawn along it: without the ">" the
/// text version marks its lines with
fn preview(text: &str) -> SharedString {
    let marked = text.lines().skip(1).all(|l| l.is_empty() || l.starts_with('>'));
    let text = if marked {
        text.lines().map(|l| l.strip_prefix("> ").or(l.strip_prefix('>')).unwrap_or(l)).collect::<Vec<_>>().join("\n")
    } else {
        text.to_string()
    };
    match text.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()).into(),
        None => text.into(),
    }
}

impl FlintApp {
    /// The composer's quote, or the open reply's under it
    fn quote_mut(&mut self) -> Option<&mut QuoteState> {
        if let Some(comp) = self.composer.as_mut() {
            return Some(&mut comp.quote);
        }
        match &mut self.page {
            PageState::Thread(t) if t.reply_mode != ReplyMode::Collapsed => Some(&mut t.quote),
            _ => None,
        }
    }

    fn change_quote(&mut self, change: impl FnOnce(&mut QuoteState), cx: &mut Context<Self>) {
        if let Some(q) = self.quote_mut() {
            change(q);
        }
        cx.notify();
    }

    pub fn toggle_quote(&mut self, cx: &mut Context<Self>) {
        self.change_quote(|q| q.open = !q.open, cx);
    }

    /// The row under the message text, or nothing when there is no quote
    pub fn render_quote(&self, state: &QuoteState, inset: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let quote = state.quote.as_ref()?;
        let row = div().flex().flex_shrink_0().items_center().gap(px(10.)).px(px(inset)).pb(px(10.)).text_size(px(12.5)).text_color(c(META));
        if state.removed {
            return Some(
                row.child("Quoted text left out")
                    .child(quiet_link("quote-restore", "Put back").on_click(cx.listener(|this, _, _, cx| this.change_quote(|q| q.removed = false, cx))))
                    .into_any_element(),
            );
        }
        let toggle_name = if state.open { "Hide quoted text" } else { "Show quoted text" };
        let toggle = div()
            // By name, as a tooltip keeps the word it was first built with
            .id((ElementId::from("quote-toggle"), toggle_name))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(18.))
            .px(px(8.))
            .rounded_full()
            .cursor_pointer()
            .bg(c(if state.open { OFF } else { LINE_STRONG }))
            .text_size(px(10.))
            .text_color(c(MUTED))
            .hover(|s| s.bg(c(OFF)).text_color(c(INK)))
            .tooltip(kiln_ui::tooltip(toggle_name))
            // Keep typing (and ⌘↩) where it was
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_quote(cx)))
            .child("•••");
        let head = row.child(toggle).when(state.open, |d| {
            d.child(quiet_link("quote-remove", "Leave out").on_click(cx.listener(|this, _, _, cx| {
                this.change_quote(
                    |q| {
                        q.removed = true;
                        q.open = false;
                    },
                    cx,
                )
            })))
        });
        let text = state.open.then(|| {
            div()
                .id("quote-text")
                .flex_shrink_0()
                .mx(px(inset))
                .mb(px(12.))
                .max_h(px(170.))
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .border_l_2()
                .border_color(c(EDGE))
                .pl(px(12.))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(c(QUIET))
                .child(preview(&quote.text))
        });
        Some(div().flex().flex_col().flex_shrink_0().child(head).children(text).into_any_element())
    }
}

fn quiet_link(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_color(c(MUTED))
        .hover(|s| s.text_color(c(INK)).underline())
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::{preview, QuoteState, PREVIEW_CHARS};
    use crate::util::replying::Quote;

    #[test]
    fn a_quote_left_out_is_not_sent_but_not_lost() {
        let q = Quote { html: "<p>q</p>".into(), text: "q".into() };
        let mut s = QuoteState::new(Some(q.clone()));
        assert_eq!(s.get(), Some(&q));
        s.removed = true;
        assert_eq!(s.get(), None);
        s.removed = false;
        assert_eq!(s.get(), Some(&q));
    }

    #[test]
    fn a_long_quote_is_cut_in_the_preview_only() {
        let text = "é".repeat(PREVIEW_CHARS + 5);
        assert_eq!(preview(&text).chars().count(), PREVIEW_CHARS + 1);
        assert_eq!(preview("short"), "short");
    }

    #[test]
    fn the_preview_drops_the_quote_marks() {
        assert_eq!(preview("On Friday, Ann wrote:\n\n> hi\n>\n> > older\n>"), "On Friday, Ann wrote:\n\nhi\n\n> older\n");
        // A forward isn't marked; one ">" in it is the writer's own
        assert_eq!(preview("---- Forwarded ----\nFrom: Ann\n\n> x"), "---- Forwarded ----\nFrom: Ann\n\n> x");
    }
}
