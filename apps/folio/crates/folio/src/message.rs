//! A calm message for the reader that stays long enough to read: a small card at the foot of the
//! window, on the start screen as well as over a document. It goes after a while (not while the
//! pointer rests on it) or when closed. For things worth telling once (Folio's memory had to be
//! started afresh, a page has more text than Folio reads), not for every action (that's the pill).

use crate::app::FolioApp;
use crate::theme;
use gpui_kit::*;
use kiln_ui::px as zpx;
use std::time::{Duration, Instant};

/// How long a message stays (longer for longer ones)
fn stay(text: &str) -> Duration {
    Duration::from_millis(5000 + 60 * text.chars().count() as u64)
}

pub struct Message {
    pub text: SharedString,
    until: Instant,
    hovered: bool,
    _timer: Option<Task<()>>,
}

impl FolioApp {
    /// Tell the reader something (replacing what was shown)
    pub fn tell(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        log::info!("told the reader: {text}");
        let until = Instant::now() + stay(&text);
        self.message = Some(Message { text, until, hovered: false, _timer: None });
        self.arm_message(cx);
        cx.notify();
    }

    fn arm_message(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.message.as_mut() else { return };
        let wait = m.until.saturating_duration_since(Instant::now()) + Duration::from_millis(20);
        m._timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                if this.message.as_ref().is_some_and(|m| !m.hovered && Instant::now() >= m.until) {
                    this.message = None;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub fn message_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.message.as_ref()?;
        let card = div()
            .id("message")
            .occlude()
            .max_w(zpx(460.))
            .flex()
            .items_start()
            .gap(zpx(10.))
            .pl(zpx(14.))
            .pr(zpx(6.))
            .py(zpx(10.))
            .rounded(zpx(10.))
            .bg(theme::toolbar_bg())
            .border_1()
            .border_color(theme::hairline())
            .shadow(theme::popover_shadows().to_vec())
            .text_size(zpx(13.))
            .text_color(theme::ink())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if let Some(m) = this.message.as_mut() {
                    m.hovered = *hovered;
                    if !*hovered {
                        m.until = m.until.max(Instant::now() + Duration::from_millis(2500));
                        this.arm_message(cx);
                    }
                }
            }))
            // min_w_0: the words wrap inside the card, never run past it
            .child(div().flex_1().min_w_0().pt(zpx(1.)).child(m.text.clone()))
            .child(
                div()
                    .id("message-close")
                    .flex_none()
                    .size(zpx(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(zpx(6.))
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::hover_bg()))
                    .tooltip(kiln_ui::tooltip("Close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.message = None;
                        cx.notify();
                    }))
                    .child(svg().path("icons/folio/x.svg").size(zpx(12.)).text_color(theme::ink_muted())),
            );
        Some(div().absolute().left_0().right_0().bottom(zpx(22.)).flex().justify_center().child(card).into_any_element())
    }
}
