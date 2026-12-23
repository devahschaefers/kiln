//! The To, Cc and Bcc fields of the composer and of a reply. People entered
//! are chips: a comma, ↩, ⇥ or leaving the field finishes the one being
//! typed, ⌫ in an empty field or a chip's ✕ removes one, and text that isn't
//! an address turns red (click it to correct it) and holds Send back. Cc and
//! Bcc stay behind "Cc/Bcc" until they are wanted.
//!
//! Under the field being typed in: who the user has written to or heard
//! from, and the system address book, ranked as `util/suggest.rs` describes.
//! ↑/↓ choose, ↩ or ⇥ take one, Esc hides them.
//!
//! The index is built off the main thread when a composer or reply opens
//! (again only if mail changed since). The address book is asked for once,
//! the first time.

use crate::app::*;
use crate::theme::*;
use crate::util::chips::{add_chips, parse_chips, recipients_of, take_finished, Chip, Chips};
use crate::util::identity::color_for_address;
use crate::util::replying::Recipients;
use crate::util::suggest::{self, Candidate, RecipientIndex};
use crate::views::thread::ReplyMode;
use crate::views::widgets::*;
use crate::zoom::px;
use flint_contacts::{Access, SystemContact};
use flint_core::Mailbox;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::sync::Arc;

/// What the fields' suggestions need, kept on the app
#[derive(Default)]
pub struct RecipientBook {
    pub index: Arc<RecipientIndex>,
    /// `mail_version` the index was built at
    built_at: Option<u64>,
    loading: bool,
    /// The address book; None until read
    system: Option<Arc<Vec<SystemContact>>>,
    asked: bool,
}

/// The suggestion list for the field being typed in
#[derive(Default)]
struct SuggestState {
    items: Vec<Candidate>,
    selected: usize,
    /// Esc, or a suggestion just taken: hidden until the field changes
    dismissed: bool,
}

/// Width of the "To", "Cc", "Bcc" (and "From") column
pub const RECIPIENT_LABEL: f32 = 34.;

const TO: usize = 0;
const CC: usize = 1;
const BCC: usize = 2;
const LABELS: [&str; 3] = ["To", "Cc", "Bcc"];

struct Row {
    chips: Vec<Chip>,
    input: Entity<InputState>,
    /// Being typed, not a chip yet
    text: String,
    scroll: ScrollHandle,
}

/// The three fields of one message being written
pub struct RecipientFields {
    rows: [Row; 3],
    /// Cc and Bcc are on screen
    shown: [bool; 3],
    focused: Option<usize>,
    suggest: SuggestState,
    /// Where the pointer rests: the list opening under it chooses no one
    pointer: Point<Pixels>,
    _subs: Vec<Subscription>,
}

impl RecipientFields {
    pub fn new(chips: Chips, window: &mut Window, cx: &mut Context<FlintApp>) -> Self {
        let mut subs = Vec::new();
        let rows = [TO, CC, BCC].map(|_| {
            let input = cx.new(|cx| InputState::new(window, cx));
            subs.push(cx.subscribe_in(&input, window, |this: &mut FlintApp, input, ev: &InputEvent, window, cx| {
                this.recipient_input_event(input, ev, window, cx)
            }));
            Row { chips: Vec::new(), input, text: String::new(), scroll: ScrollHandle::new() }
        });
        let mut fields =
            RecipientFields { rows, shown: [true, false, false], focused: None, suggest: Default::default(), pointer: window.mouse_position(), _subs: subs };
        fields.fill(chips, window, cx);
        fields
    }

    /// Replace everything with `chips`
    pub fn fill(&mut self, chips: Chips, window: &mut Window, cx: &mut Context<FlintApp>) {
        self.shown = [true, !chips[CC].is_empty(), !chips[BCC].is_empty()];
        for (row, chips) in self.rows.iter_mut().zip(chips) {
            row.chips = chips;
            if !std::mem::take(&mut row.text).is_empty() {
                row.input.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }
        self.suggest = Default::default();
    }

    /// All three fields, what is still being typed included
    pub fn chips(&self) -> Chips {
        [TO, CC, BCC].map(|i| {
            let mut all = self.rows[i].chips.clone();
            add_chips(&mut all, parse_chips(&self.rows[i].text));
            all
        })
    }

    pub fn recipients(&self) -> Recipients {
        recipients_of(&self.chips())
    }

    /// The first entry that isn't an address
    pub fn mistake(&self) -> Option<String> {
        self.chips().iter().flatten().find(|c| c.mailbox.is_none()).map(|c| c.text.clone())
    }

    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(|r| r.chips.is_empty() && r.text.trim().is_empty())
    }

    /// Someone to send to, and nothing left to correct
    pub fn ready(&self) -> bool {
        self.mistake().is_none() && !self.recipients().is_empty()
    }

    pub fn focus_to(&self, window: &mut Window, cx: &mut Context<FlintApp>) {
        self.rows[TO].input.update(cx, |s, cx| s.focus(window, cx));
    }

    fn row_of(&self, input: &Entity<InputState>) -> Option<usize> {
        self.rows.iter().position(|r| r.input == *input)
    }

    fn suggesting(&self) -> bool {
        self.focused.is_some() && !self.suggest.dismissed && !self.suggest.items.is_empty()
    }

    /// Turn what is typed in row `i` into chips
    fn commit(&mut self, i: usize, window: &mut Window, cx: &mut Context<FlintApp>) {
        let row = &mut self.rows[i];
        let text = std::mem::take(&mut row.text);
        if text.is_empty() {
            return;
        }
        add_chips(&mut row.chips, parse_chips(&text));
        row.scroll.scroll_to_bottom();
        row.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.suggest = Default::default();
    }

    /// Type `text` into the To field, as dev.rs does for screenshots
    pub fn type_to(&mut self, text: &str, window: &mut Window, cx: &mut Context<FlintApp>) {
        self.rows[TO].input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.replace_all(text.to_string(), window, cx);
        });
    }
}

fn initials(name: &str, address: &str) -> String {
    let source = if name.trim().is_empty() { address } else { name };
    let letters: String = if name.trim().is_empty() {
        source.chars().next().into_iter().collect()
    } else {
        source.split_whitespace().take(2).filter_map(|w| w.chars().next()).collect()
    };
    let up = letters.to_uppercase();
    if up.is_empty() { "?".into() } else { up }
}

impl FlintApp {
    /// Build the index if mail changed since it was built (and ask for the
    /// address book the first time)
    pub fn ensure_recipient_index(&mut self, cx: &mut Context<Self>) {
        if !self.recipient_book.asked {
            self.recipient_book.asked = true;
            if flint_contacts::access() == Access::NotDetermined {
                let (tx, rx) = futures::channel::oneshot::channel();
                flint_contacts::request_access(move |granted| {
                    let _ = tx.send(granted);
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(true) = rx.await {
                        this.update(cx, |this, cx| {
                            // Read the address book and rebuild with it
                            this.recipient_book.system = None;
                            this.recipient_book.built_at = None;
                            this.ensure_recipient_index(cx);
                        })
                        .ok();
                    }
                })
                .detach();
            }
        }
        let book = &mut self.recipient_book;
        if book.loading || book.built_at == Some(self.mail_version) {
            return;
        }
        book.loading = true;
        let version = self.mail_version;
        let system = book.system.clone();
        self.bg(
            cx,
            move |engine| {
                let system = system.unwrap_or_else(|| Arc::new(flint_contacts::load()));
                let index = engine.store().correspondents().map(|list| RecipientIndex::build(&list, &system, now_ms()));
                (system, index)
            },
            move |this, (system, index), cx| {
                let book = &mut this.recipient_book;
                book.loading = false;
                book.system = Some(system);
                match index {
                    Ok(index) => {
                        log::info!("[compose] {} recipients to suggest", index.len());
                        book.index = Arc::new(index);
                        book.built_at = Some(version);
                    }
                    Err(err) => log::error!("recipient suggestions failed: {err:#}"),
                }
                this.refresh_suggestions(cx);
            },
        );
    }

    /// The fields being edited: the composer's, or the open reply's under it
    fn fields_mut(&mut self) -> Option<&mut RecipientFields> {
        if let Some(comp) = self.composer.as_mut() {
            return Some(&mut comp.recipients);
        }
        match &mut self.page {
            PageState::Thread(t) if t.reply_mode != ReplyMode::Collapsed => Some(&mut t.recipients),
            _ => None,
        }
    }

    fn suggesting(&mut self) -> bool {
        self.fields_mut().is_some_and(|f| f.suggesting())
    }

    fn recipient_input_event(&mut self, input: &Entity<InputState>, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A reply can lie open under the composer: the fields the event came from
        let reply = match &mut self.page {
            PageState::Thread(t) => Some(&mut t.recipients),
            _ => None,
        };
        let mut open = self.composer.as_mut().map(|c| &mut c.recipients).into_iter().chain(reply);
        let Some((fields, i)) = open.find_map(|f| f.row_of(input).map(|i| (f, i))) else { return };
        fields.pointer = window.mouse_position();
        match ev {
            InputEvent::Change => {
                let text = input.read(cx).value().to_string();
                if text == fields.rows[i].text {
                    return;
                }
                let (done, rest) = take_finished(&text);
                // A window that isn't active yet gets no Focus event
                fields.focused = Some(i);
                let row = &mut fields.rows[i];
                row.text = text;
                if !done.is_empty() || (rest.is_empty() && !row.text.trim().is_empty()) {
                    add_chips(&mut row.chips, done);
                    row.text = rest.clone();
                    row.scroll.scroll_to_bottom();
                    input.update(cx, |s, cx| s.replace_all(rest, window, cx));
                }
                fields.suggest.dismissed = false;
                self.refresh_suggestions(cx);
            }
            InputEvent::Focus => {
                fields.focused = Some(i);
                self.refresh_suggestions(cx);
            }
            InputEvent::Blur => {
                if fields.focused == Some(i) {
                    fields.focused = None;
                }
                // Switching to another app isn't leaving the field
                if window.is_window_active() {
                    fields.commit(i, window, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    /// Recompute the suggestions for the field being typed in
    pub fn refresh_suggestions(&mut self, cx: &mut Context<Self>) {
        let index = self.recipient_book.index.clone();
        let Some(fields) = self.fields_mut() else { return };
        let Some(i) = fields.focused else { return };
        let taken: HashSet<String> =
            fields.rows.iter().flat_map(|r| &r.chips).filter_map(|c| c.mailbox.as_ref()).map(|m| m.address.to_lowercase()).collect();
        let items = index.suggest(fields.rows[i].text.trim(), &taken, suggest::SHOWN);
        let s = &mut fields.suggest;
        // Keep the same person chosen while the list reshuffles under them
        let chosen = s.items.get(s.selected).map(|c| c.address.clone());
        s.selected = chosen.and_then(|a| items.iter().position(|c| c.address == a)).unwrap_or(0);
        s.items = items;
        cx.notify();
    }

    fn move_suggestion(&mut self, by: isize, cx: &mut Context<Self>) {
        match self.fields_mut().filter(|f| f.suggesting()) {
            Some(f) => {
                let n = f.suggest.items.len() as isize;
                f.suggest.selected = (f.suggest.selected as isize + by).rem_euclid(n) as usize;
                cx.notify();
            }
            None => cx.propagate(),
        }
    }

    pub fn on_recipient_up(&mut self, _: &RecipientUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_suggestion(-1, cx);
    }

    pub fn on_recipient_down(&mut self, _: &RecipientDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_suggestion(1, cx);
    }

    /// ↩: take the chosen suggestion, or finish what is typed
    pub fn on_recipient_accept(&mut self, _: &RecipientAccept, window: &mut Window, cx: &mut Context<Self>) {
        if !self.recipient_finish(window, cx) {
            cx.propagate();
        }
    }

    /// ⇥: take the chosen suggestion, or go on to the next field (leaving
    /// this one finishes what is typed)
    pub fn on_recipient_tab(&mut self, _: &RecipientTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.suggesting() || !self.recipient_finish(window, cx) {
            cx.propagate();
        }
    }

    fn recipient_finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(fields) = self.fields_mut() else { return false };
        if fields.suggesting() {
            let ix = fields.suggest.selected;
            self.accept_suggestion(ix, window, cx);
            return true;
        }
        match fields.focused {
            Some(i) if !fields.rows[i].text.trim().is_empty() => {
                fields.commit(i, window, cx);
                cx.notify();
                true
            }
            _ => false,
        }
    }

    pub fn on_recipient_dismiss(&mut self, _: &RecipientDismiss, _: &mut Window, cx: &mut Context<Self>) {
        if !self.suggesting() {
            cx.propagate();
            return;
        }
        if let Some(f) = self.fields_mut() {
            f.suggest.dismissed = true;
        }
        cx.notify();
    }

    /// ⌫ with nothing typed takes the last person off
    pub fn on_recipient_backspace(&mut self, _: &RecipientBackspace, _: &mut Window, cx: &mut Context<Self>) {
        let popped = self.fields_mut().and_then(|f| {
            let i = f.focused?;
            let row = &mut f.rows[i];
            let gone = if row.text.is_empty() { row.chips.pop() } else { None };
            gone
        });
        if popped.is_none() {
            cx.propagate();
            return;
        }
        self.refresh_suggestions(cx);
        cx.notify();
    }

    fn remove_recipient(&mut self, i: usize, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        // The ✕ leaves the focus where it was. If that was nowhere, it goes
        // to the field, so the keys do something.
        let editing = self.editing(window, cx);
        if let Some(f) = self.fields_mut() {
            if ix < f.rows[i].chips.len() {
                f.rows[i].chips.remove(ix);
            }
            if !editing {
                f.rows[i].input.update(cx, |s, cx| s.focus(window, cx));
            }
        }
        self.refresh_suggestions(cx);
        cx.notify();
    }

    /// Take a chip back into the field as text, to correct it
    fn edit_recipient(&mut self, i: usize, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.fields_mut() else { return };
        if ix >= f.rows[i].chips.len() {
            return;
        }
        let chip = f.rows[i].chips.remove(ix);
        f.commit(i, window, cx);
        f.rows[i].text = chip.text.clone();
        f.rows[i].input.update(cx, |s, cx| {
            s.replace_all(chip.text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Show Cc and Bcc, ready to type in the first that was hidden
    fn show_more_recipients(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.fields_mut() else { return };
        let first = if f.shown[CC] { BCC } else { CC };
        f.shown = [true; 3];
        f.rows[first].input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Add suggestion `ix` in place of what is being typed, ready for the next
    fn accept_suggestion(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.fields_mut() else { return };
        let (Some(i), Some(pick)) = (f.focused, f.suggest.items.get(ix).cloned()) else { return };
        let mailbox = Mailbox { name: Some(pick.name).filter(|n| !n.trim().is_empty()), address: pick.address };
        let row = &mut f.rows[i];
        row.text.clear();
        add_chips(&mut row.chips, vec![Chip::by_hand(&mailbox)]);
        row.scroll.scroll_to_bottom();
        row.input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        f.suggest = SuggestState { dismissed: true, ..Default::default() };
        cx.notify();
    }

    /// The fields, one ruled row each. `inset` is the card's side padding,
    /// `end` what the first row leaves free at its right end.
    pub fn render_recipients(&self, fields: &RecipientFields, inset: f32, end: f32, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col().flex_shrink_0();
        for i in [TO, CC, BCC] {
            if !fields.shown[i] {
                continue;
            }
            let row = &fields.rows[i];
            let chips: Vec<_> = row.chips.iter().enumerate().map(|(ix, chip)| self.recipient_chip(i, ix, chip, cx)).collect();
            let input = row.input.clone();
            let entry = div()
                .key_context("Recipients")
                .flex_1()
                .min_w(px(120.))
                .h(px(26.))
                .flex()
                .items_center()
                .child(gpui_kit::base::Input::new(&row.input));
            let more = (i == TO && !(fields.shown[CC] && fields.shown[BCC])).then(|| {
                div()
                    .id("recipients-more")
                    .flex_none()
                    .h(px(42.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(c(META))
                    .hover(|s| s.text_color(c(INK)))
                    .on_click(cx.listener(|this, _, window, cx| this.show_more_recipients(window, cx)))
                    .child(if fields.shown[CC] { "Bcc" } else { "Cc/Bcc" })
            });
            let suggestions = (fields.focused == Some(i)).then(|| self.render_suggestions(fields, cx)).flatten();
            col = col.child(
                div()
                    .relative()
                    .flex()
                    .flex_shrink_0()
                    .items_start()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(c(LINE_STRONG))
                    .pl(px(inset))
                    .pr(px(if i == TO { end } else { inset }))
                    .text_size(px(14.))
                    .text_color(c(STRONG))
                    .child(div().flex_none().w(px(RECIPIENT_LABEL)).h(px(42.)).flex().items_center().text_color(c(META)).child(LABELS[i]))
                    .child(
                        div()
                            .id(("recipients", i))
                            .flex_1()
                            .min_w_0()
                            // Capped so a long list can't push the message out of the card
                            .max_h(px(108.))
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&row.scroll)
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .py(px(8.))
                            .cursor_text()
                            .on_click(move |_, window, cx| input.update(cx, |s, cx| s.focus(window, cx)))
                            .children(chips)
                            .child(entry),
                    )
                    .children(more)
                    .children(suggestions),
            );
        }
        col
    }

    fn recipient_chip(&self, i: usize, ix: usize, chip: &Chip, cx: &mut Context<Self>) -> AnyElement {
        let who = chip.mailbox.as_ref().map(|m| (self.contacts.resolve(m), m.address.clone()));
        let bad = who.is_none();
        let remove = div()
            .id(("recipient-remove", i * 1000 + ix))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(18.))
            .rounded_full()
            .text_size(px(9.5))
            .text_color(c(QUIET))
            .hover(|s| s.bg(ca(INK, 0.1)).text_color(c(INK)))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.remove_recipient(i, ix, window, cx)
            }))
            .child("✕");
        div()
            .id(("recipient", i * 1000 + ix))
            .flex()
            .flex_none()
            .max_w_full()
            .h(px(26.))
            .items_center()
            .gap(px(6.))
            .rounded_full()
            .cursor_default()
            .bg(if bad { ca(DANGER, 0.16) } else { c(LINE_STRONG) })
            .pl(px(if bad { 10. } else { 4. }))
            .pr(px(4.))
            .text_size(px(12.5))
            .text_color(c(if bad { DANGER } else { BRIGHT }))
            // Pressing on a person doesn't take the keys from where one was typing
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .map(|d| match who {
                Some((id, address)) => {
                    let named = !id.is_bare_address;
                    d.on_click(|_, _, cx| cx.stop_propagation())
                        .when(named, |d| d.tooltip(kiln_ui::tooltip(address)))
                        .child(avatar(id.initials, id.color, 18.))
                        .child(div().min_w_0().truncate().child(id.name))
                }
                None => d
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.edit_recipient(i, ix, window, cx)
                    }))
                    .child(div().min_w_0().truncate().child(chip.text.clone())),
            })
            .child(remove)
            .into_any_element()
    }

    /// The list under the field being typed in, or nothing
    fn render_suggestions(&self, fields: &RecipientFields, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !fields.suggesting() {
            return None;
        }
        let selected = fields.suggest.selected;
        let mut panel = popover_panel(440.).text_color(c(MUTED));
        for (i, s) in fields.suggest.items.iter().enumerate() {
            let named = !s.name.trim().is_empty();
            let current = i == selected;
            panel = panel.child(
                kiln_ui::PopoverItem::new(("suggest", i), current)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.accept_suggestion(i, window, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        if let Some(f) = this.fields_mut().filter(|f| f.pointer != ev.position) {
                            f.pointer = ev.position;
                            if f.suggest.selected != i {
                                f.suggest.selected = i;
                                cx.notify();
                            }
                        }
                    }))
                    .child(avatar(initials(&s.name, &s.address), color_for_address(&s.address), 22.))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(8.))
                            .overflow_hidden()
                            .text_size(px(13.5))
                            .when(named, |d| {
                                d.child(div().flex_shrink_0().whitespace_nowrap().text_color(c(if current { INK } else { BODY })).child(s.name.clone()))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c(if named { META } else if current { INK } else { BODY }))
                                    .child(s.address.clone()),
                            ),
                    ),
            );
        }
        Some(div().absolute().top_full().left(px(RECIPIENT_LABEL)).child(deferred(anchored().child(panel)).with_priority(3)).into_any_element())
    }
}
