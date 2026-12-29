//! Thread lists: the smart inbox (bundles + important conversations), one
//! bundle opened as a list, and the folder lists (Pins, Drafts, Sent, Trash,
//! Spam, Archive).

use crate::app::*;
use crate::theme::*;
use crate::util::dates::{group_by_bucket, short_date};
use crate::util::identity::normalize_subject;
use crate::util::replying::ReplyKind;
use crate::views::widgets::*;
use flint_core::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;
use std::rc::Rc;

impl FlintApp {
    /// Rows swap their date for their verbs while hovered. Tracked here rather
    /// than with group_hover styles, since GPUI cannot change an element's
    /// display between layout and paint.
    fn set_row_hover(&mut self, key: (&'static str, usize), hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_row = Some(key);
        } else if self.hovered_row == Some(key) {
            self.hovered_row = None;
        }
        cx.notify();
    }

    fn set_done_preview(&mut self, section: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.done_preview = Some(section);
        } else if self.done_preview == Some(section) {
            self.done_preview = None;
        }
        cx.notify();
    }

    /// Tallest a popover can be and still fit inside its 12px window margin
    pub fn popover_max_height(&self) -> Pixels {
        (self.viewport.height - px(24.)).max(px(1.))
    }

    /// Left margin: 9% of the window, widening only when interface zoom would
    /// otherwise put the page under the icon strip (14 left + 36 wide + 14 clear)
    pub fn page_left_gutter(&self) -> Pixels {
        (self.viewport.width * 0.09).max(px(64.))
    }

    /// The one layout: a scrolling column with generous side margins and no chrome
    pub fn page(&self, id: &'static str, content: impl IntoElement) -> AnyElement {
        div()
            .id(id)
            .size_full()
            .overflow_y_scroll()
            // GPUI otherwise turns a sideways swipe into vertical page movement
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .pl(self.page_left_gutter())
                    .pr(relative(0.09))
                    .pt(px(PAGE_TOP))
                    .pb(px(60.))
                    .child(content),
            )
            .into_any_element()
    }

    pub fn render_list(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.connected() {
            let empty = self.render_no_account(cx);
            return self.page("page-empty", empty);
        }

        // Infinite scroll: fetch the next page when the bottom is within 400px
        let near_bottom = {
            let offset = -self.scroll.offset().y;
            let max = self.scroll.max_offset().y;
            max - offset < px(400.)
        };
        if near_bottom {
            if let PageState::List(list) = &self.page {
                if list.has_more && !list.loading {
                    self.load_more(cx);
                } else if !list.has_more && list.loaded_once {
                    self.results_reached_end(cx);
                }
            }
        }

        let content = match self.view.clone() {
            Screen::Inbox => self.render_inbox(cx),
            Screen::Group(category) => self.render_group(category, cx),
            Screen::Folder(FolderView::Drafts) => self.render_drafts(cx),
            Screen::Folder(folder) => self.render_folder(folder, cx),
            Screen::Results(query) => self.render_results(query, cx),
            _ => div().into_any_element(),
        };
        self.page("page-list", content)
    }

    fn render_no_account(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .child(self.list_header("Inbox", None, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .pt(px(180.))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child("No account connected"))
                    .child(
                        div()
                            .max_w(px(320.))
                            .text_center()
                            .text_size(px(13.))
                            .line_height(px(21.))
                            .text_color(c(LABEL))
                            .child("Connect Gmail or iCloud to start syncing mail into Flint."),
                    )
                    .child(div().mt(px(12.)).child(primary_button(
                        "add-account",
                        "Add account",
                        true,
                        Box::new(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                    ))),
            )
            .into_any_element()
    }

    fn list(&self) -> Option<&ListPage> {
        match &self.page {
            PageState::List(l) => Some(l),
            _ => None,
        }
    }

    fn render_inbox(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let unread: u32 = self
            .unread
            .iter()
            .filter(|u| self.active_account.as_ref().is_none_or(|a| a == &u.account_id))
            .map(|u| u.inbox_unread)
            .sum();
        let Some(list) = self.list() else { return div().into_any_element() };
        // Reference counts, not copies: the rows stay put while this renders
        let overview = list.overview.clone();
        let groups = overview.as_ref().map_or(&[][..], |o| &o.groups);
        let threads = list.threads.clone();
        let empty = groups.is_empty() && threads.is_empty() && list.loaded_once && !list.loading;

        let mut col = div().child(self.list_header("Inbox", Some(format!("{unread} unread")), cx));
        if !groups.is_empty() {
            col = col.child(
                div()
                    .mt(px(18.))
                    .flex()
                    .flex_col()
                    .children(groups.iter().enumerate().map(|(i, g)| self.bundle_row(i, g, cx))),
            );
        }
        col = col.children(self.thread_sections(&threads, cx));
        if empty {
            col = col.child(empty_notice("Inbox zero — nothing left"));
        }
        col.into_any_element()
    }

    fn render_group(&mut self, category: Category, cx: &mut Context<Self>) -> AnyElement {
        let title = category.label();
        let Some(list) = self.list() else { return div().into_any_element() };
        let threads = list.threads.clone();
        let empty = threads.is_empty() && list.loaded_once && !list.loading;
        div()
            .child(
                top_row()
                    .child(self.back_link(cx))
                    .child(spacer())
                    .when(!threads.is_empty(), |d| {
                        d.child(trailing_actions().child(text_action(
                            "mark-all-done",
                            "Mark all done",
                            false,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.archive_group(category, cx);
                                this.go_inbox(window, cx);
                            })),
                        )))
                    }),
            )
            .child(page_title(title).mt(px(12.)))
            .children(self.thread_sections(&threads, cx))
            .when(empty, |d| d.child(empty_notice(format!("Nothing in {title}"))))
            .into_any_element()
    }

    fn render_folder(&mut self, folder: FolderView, cx: &mut Context<Self>) -> AnyElement {
        let title = folder.title();
        let Some(list) = self.list() else { return div().into_any_element() };
        let threads = list.threads.clone();
        let empty = threads.is_empty() && list.loaded_once && !list.loading;
        div()
            .child(self.list_header(title, None, cx))
            .children(self.thread_sections(&threads, cx))
            .when(empty, |d| d.child(empty_notice(format!("Nothing in {title}"))))
            .into_any_element()
    }

    fn render_drafts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = self.list() else { return div().into_any_element() };
        let drafts = list.drafts.clone();
        let empty = drafts.is_empty() && list.loaded_once && !list.loading;
        let count = drafts.len();
        let right = (count > 0).then(|| format!("{count} {}", if count == 1 { "draft" } else { "drafts" }));
        let mut col = div().child(self.list_header("Drafts", right, cx));
        let mut ix = 0;
        for (bucket, items) in group_by_bucket(&drafts, |m| m.date_ms) {
            let mut section = div().child(section_label(bucket.label()));
            for draft in items {
                section = section.child(self.draft_row(ix, draft, cx));
                ix += 1;
            }
            col = col.child(section);
        }
        if empty {
            col = col.child(empty_notice("Nothing in Drafts"));
        }
        col.into_any_element()
    }

    pub fn thread_sections(&mut self, threads: &[WireThread], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut ix = 0;
        let clearable = matches!(self.view, Screen::Inbox | Screen::Group(_));
        let has_more = self.list().is_some_and(|l| l.has_more);
        let sections = group_by_bucket(threads, |t| t.latest_date_ms);
        let last = sections.len().saturating_sub(1);
        for (si, (bucket, items)) in sections.into_iter().enumerate() {
            let refs: Vec<ThreadRef> = items.iter().filter(|t| can_mark_done(t)).map(|t| t.thread_ref()).collect();
            // The last section may run on past what has been loaded so far
            let open_ended = si == last;
            let key = ("section", si);
            let show_action = clearable && !refs.is_empty() && self.hovered_row == Some(key);
            let preview = show_action && self.done_preview == Some(si);
            let label: SharedString = match (preview, open_ended && has_more) {
                (false, _) => bucket.label().into(),
                (true, false) => format!("Mark all done ({})", refs.len()).into(),
                (true, true) => "Mark all done".into(),
            };
            // "Mark all done" is a check in the left gutter, level with each
            // row's Done; hovering the label shows it, hovering it previews
            // the rows it takes
            // The string from the header's check down to the last row it takes
            let last_done = items.iter().rposition(|t| can_mark_done(t)).unwrap_or(0);
            let header = section_row()
                .id(key)
                .relative()
                .ml(px(-12. - ROW_GUTTER))
                .on_hover(cx.listener(move |this, h: &bool, _, cx| this.set_row_hover(key, *h, cx)))
                .when(preview, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(ROW_GUTTER / 2. - 1.))
                            .top(px(SECTION_ROW / 2.))
                            .w(px(2.))
                            .h(px(SECTION_ROW / 2. + SECTION_GAP + last_done as f32 * ROW_HEIGHT + ROW_HEIGHT / 2.))
                            .bg(c(ACCENT_DIM)),
                    )
                })
                .child(div().w(px(ROW_GUTTER)).h_full().flex_none().when(show_action, |d| {
                    d.child(
                        div()
                            .id(("section-done", si))
                            .group("row-done")
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_hover(cx.listener(move |this, h: &bool, _, cx| this.set_done_preview(si, *h, cx)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hovered_row = None;
                                this.done_preview = None;
                                this.section_done(bucket, refs.clone(), open_ended, cx)
                            }))
                            .child(done_check(false)),
                    )
                }))
                .child(div().pl(px(12.)).when(preview, |d| d.text_color(c(STRONG))).child(label));
            let mut section = div().child(header);
            for thread in items {
                section = section.child(self.thread_row(ix, thread, preview, cx));
                ix += 1;
            }
            out.push(section.into_any_element());
        }
        out
    }

    /// "← Inbox", or wherever the reader came from
    pub fn back_link(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let from = match (&self.view, &self.results_from) {
            (Screen::Results(_), Some((from, _))) => Some(from),
            _ => self.prev_view.as_ref(),
        };
        let label = match from {
            Some(Screen::Group(c)) => c.label().to_string(),
            Some(Screen::Folder(f)) => f.title().to_string(),
            Some(Screen::Results(_)) => "Results".to_string(),
            Some(Screen::Thread(_)) => "Conversation".to_string(),
            _ => "Inbox".to_string(),
        };
        div()
            .id("back-link")
            .flex()
            .items_center()
            .h(px(BUTTON_SMALL))
            .ml(px(-BUTTON_PAD))
            .px(px(BUTTON_PAD))
            .rounded(px(7.))
            .whitespace_nowrap()
            .text_size(px(13.))
            .text_color(c(QUIET))
            .cursor_pointer()
            .hover(|s| s.bg(c(HOVER)).text_color(c(INK)))
            .on_click(cx.listener(|this, _, window, cx| {
                if matches!(this.view, Screen::Group(_)) {
                    this.go_inbox(window, cx)
                } else {
                    this.back(window, cx)
                }
            }))
            .child(format!("← {label}"))
    }

    /// The header is the menu: the title opens a panel with every place the
    /// old sidebar held, then vanishes.
    fn list_header(&mut self, title: &str, right: Option<String>, cx: &mut Context<Self>) -> impl IntoElement {
        let menu_open = self.popover == Some(Popover::Menu);
        let active = self.active_account.clone().and_then(|id| self.account(&id).cloned());
        top_row()
            .gap(px(10.))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        div()
                            .id("header-title")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(38.))
                            .mx(px(-BUTTON_PAD))
                            .px(px(BUTTON_PAD))
                            .rounded(px(8.))
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .when(menu_open, |d| d.bg(c(HOVER)))
                            .hover(|s| s.bg(c(HOVER)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_popover((!menu_open).then_some(Popover::Menu), cx)
                            }))
                            .child(page_title(title.to_string()))
                            .child(div().text_size(px(12.)).text_color(c(QUIET)).child(if menu_open { "▴" } else { "▾" })),
                    )
                    .when(menu_open, |d| d.child(self.header_menu(cx))),
            )
            .when_some(active, |d, a| {
                d.child(
                    div()
                        .id("account-chip")
                        // The address gives way before the unread count does,
                        // but the pill always holds its padding and its ✕
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .min_w(px(36.))
                        .rounded_full()
                        .h(px(26.))
                        .px(px(12.))
                        .bg(ca(ACCENT, 0.12))
                        .hover(|s| s.bg(ca(ACCENT, 0.2)))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(c(ACCENT_LIGHT))
                        .on_click(cx.listener(|this, _, window, cx| this.set_account(None, window, cx)))
                        .child(div().min_w_0().truncate().child(a.email.clone()))
                        .child(div().flex_none().child("✕")),
                )
            })
            .child(spacer())
            .when_some(right, |d, r| {
                d.child(div().flex_none().whitespace_nowrap().text_size(px(13.)).text_color(c(META)).child(r))
            })
    }

    fn header_menu(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view.clone();
        let mut panel = bounded_popover_panel(240., self.popover_max_height())
            .child(popover_label("Go to"))
            .child(
                popover_item("menu-inbox", view == Screen::Inbox, Box::new(cx.listener(|this, _, w, cx| this.go_inbox(w, cx))))
                    .child("Inbox"),
            );
        for f in FolderView::MENU {
            panel = panel.child(
                popover_item(("menu-folder", f as usize), view == Screen::Folder(f), Box::new(cx.listener(move |this, _, w, cx| this.open_folder(f, w, cx))))
                    .child(f.title())
                    .child(spacer())
                    .when_some(f.shortcut(), |d, k| d.child(key_hint(k))),
            );
        }
        panel = panel.child(
            popover_item("menu-settings", false, Box::new(cx.listener(|this, _, w, cx| this.open_settings(w, cx))))
                .child("Settings")
                .child(spacer())
                .child(key_hint("⌘,")),
        );
        if self.accounts.len() > 1 {
            panel = panel.child(popover_divider()).child(popover_label("Accounts"));
            for (i, a) in self.accounts.iter().enumerate() {
                let id = a.id.clone();
                let on = self.active_account.as_deref() == Some(a.id.as_str());
                panel = panel.child(
                    popover_item(("menu-acct", i), on, Box::new(cx.listener(move |this, _, w, cx| this.set_account(Some(id.clone()), w, cx))))
                        .child(dot(Some(a.color)))
                        .child(div().truncate().child(a.email.clone()))
                        .child(spacer())
                        .when(on, |d| d.child(check())),
                );
            }
            let all = self.active_account.is_none();
            panel = panel.child(
                popover_item("menu-all", all, Box::new(cx.listener(|this, _, w, cx| this.set_account(None, w, cx))))
                    .child(dot(None))
                    .child("All accounts")
                    .child(spacer())
                    .when(all, |d| d.child(check())),
            );
        }
        if !self.accounts.is_empty() {
            panel = panel.child(popover_divider()).child(
                popover_item("menu-refresh", false, Box::new(cx.listener(|this, _, _, cx| {
                    this.refresh(cx);
                    this.set_popover(None, cx);
                })))
                .child("Refresh"),
            );
        }
        div()
            .absolute()
            .left(px(-BUTTON_PAD))
            .top(px(TOP_ROW + 8.))
            .child(deferred(anchored().snap_to_window_with_margin(px(12.)).child(panel)).with_priority(1))
    }

    /// One smart-inbox bundle as a quiet line: who, what's new, an arrow
    fn bundle_row(&mut self, ix: usize, group: &InboxGroup, cx: &mut Context<Self>) -> AnyElement {
        const STACK_SHOWN: usize = 3;
        let label = group.category.label();
        let shown: Vec<_> = group.chips.iter().take(STACK_SHOWN).collect();
        let more = group.chips.len().saturating_sub(shown.len());
        let contacts = self.contacts.clone();
        let category = group.category;

        // Each disc rings itself in the row's ground so the overlap reads on hover too
        let ring = if self.hovered_row == Some(("bundle", ix)) { ROW } else { BG };
        let mut stack = div().flex().flex_shrink_0().flex_row_reverse();
        if more > 0 {
            stack = stack.child(avatar(format!("+{more}"), STACK, 20.).border(px(1.5)).border_color(c(ring)).ml(px(-6.)));
        }
        for (i, chip) in shown.iter().enumerate().rev() {
            let id = contacts.resolve(&chip.mailbox);
            stack = stack.child(avatar(id.initials, id.color, 20.).border(px(1.5)).border_color(c(ring)).when(i > 0, |d| d.ml(px(-6.))));
        }

        let hovered = self.hovered_row == Some(("bundle", ix));
        // The label starts on the page edge like the section labels; the
        // senders sit at the right, where a conversation's date would be
        div()
            .id(("bundle", ix))
            .on_hover(cx.listener(move |this, h: &bool, _, cx| this.set_row_hover(("bundle", ix), *h, cx)))
            .mx(px(-12.))
            .px(px(12.))
            .h(px(38.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(px(14.5))
            .text_color(c(MUTED))
            .hover(|s| s.bg(c(ROW)).text_color(c(INK)))
            .on_click(cx.listener(move |this, _, window, cx| this.open_group(category, window, cx)))
            .child(div().whitespace_nowrap().child(label))
            .child(if group.unread > 0 {
                div().whitespace_nowrap().text_size(px(13.)).text_color(c(ACCENT)).child(format!("{} new", group.unread))
            } else {
                div().whitespace_nowrap().text_size(px(13.)).text_color(c(META)).child(group.count.to_string())
            })
            .child(spacer())
            .when(hovered, |d| {
                d.child(div().text_size(px(13.)).text_color(c(STRONG)).child(row_action(
                    ("bundle-done", ix),
                    "Mark all done",
                    false,
                    Box::new(cx.listener(move |this, _, _, cx| this.archive_group(category, cx))),
                )))
            })
            .child(stack)
            .child(div().w(px(14.)).flex_none().text_right().text_color(c(if hovered { BODY } else { LABEL })).child("→"))
            .into_any_element()
    }

    /// One conversation: avatar, sender, subject, date; hover swaps the date
    /// for Done · Pin · Open; right-click has the rest
    /// `previewing`: its section's "Mark all done" is under the pointer
    fn thread_row(&mut self, ix: usize, t: &WireThread, previewing: bool, cx: &mut Context<Self>) -> AnyElement {
        let contacts = self.contacts.clone();
        let r = t.thread_ref();
        // Avatar identity is address-keyed: the counterpart, else the first recipient
        let avatar_mailbox = t.counterpart.clone().or_else(|| t.latest.to.first().cloned()).unwrap_or_else(|| t.latest.from.clone());
        let identity = contacts.resolve(&avatar_mailbox);
        let name = if t.counterpart.is_some() {
            identity.name.clone()
        } else if !t.latest.to.is_empty() {
            format!("To {}", contacts.names(&t.latest.to))
        } else {
            "To (no recipient)".into()
        };
        let unread = t.unread > 0;
        let f = t.folders;
        let archived = !f.contains(Folder::Inbox) && f.contains(Folder::Archive);
        let trash_or_spam = f.any(&[Folder::Trash, Folder::Spam]);
        // Has a message besides sent mail and drafts, for Trash and Spam to move
        let movable = f.any(&[Folder::Inbox, Folder::Archive, Folder::Trash, Folder::Spam]);
        let subject = Some(normalize_subject(&t.subject)).filter(|s| !s.is_empty()).unwrap_or_else(|| "(no subject)".into());
        let flagged = t.flagged;

        let primary: Option<(&'static str, ThreadAction, bool)> = if trash_or_spam {
            Some(("Restore to Inbox", ThreadAction::Inbox, false))
        } else if archived {
            Some(("Move to Inbox", ThreadAction::ToggleArchive, false))
        } else if f.contains(Folder::Inbox) {
            Some(("Done", ThreadAction::Archive, true))
        } else {
            None
        };

        let open_ref = r.clone();
        let hovered = self.hovered_row == Some(("thread", ix));
        let mut actions = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.))
            // The last verb's word ends where the date did
            .mr(px(-BUTTON_PAD))
            .text_size(px(13.))
            .text_color(c(STRONG));
        // Done lives in the left gutter, where the unread dot sits
        let done_ref = matches!(primary, Some((_, _, true))).then(|| r.clone());
        if let Some((name, action, _)) = primary.filter(|p| !p.2) {
            let r2 = r.clone();
            actions = actions.child(row_icon_action(
                ("row-primary", ix),
                "icons/move-to-inbox.svg",
                name,
                Box::new(cx.listener(move |this, _, _, cx| this.thread_action(vec![r2.clone()], action, cx))),
            ));
        }
        let r_pin = r.clone();
        let (pin_icon, pin_name) = pin_toggle(flagged);
        actions = actions
            .child(row_icon_action(
                ("row-pin", ix),
                pin_icon,
                pin_name,
                Box::new(cx.listener(move |this, _, _, cx| this.thread_action(vec![r_pin.clone()], ThreadAction::ToggleFlagged, cx))),
            ))
            .child(row_action(
                ("row-open", ix),
                "Open",
                true,
                Box::new(cx.listener({
                    let r = r.clone();
                    move |this, _, window, cx| this.open_thread(r.clone(), window, cx)
                })),
            ));

        let meta = row_meta(t.has_attachments, flagged, short_date(t.latest_date_ms));

        // The slot left of the row's hover ground: the unread dot, swapped for
        // a Done check while the row is hovered. It is inside the row's hit
        // area, so the pointer can reach the check without losing the hover.
        let gutter = div()
            .w(px(ROW_GUTTER))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .map(|d| match (hovered, done_ref) {
                (_, Some(_)) if previewing => d.child(done_check(true)),
                (true, Some(r)) => d.child(
                    div()
                        .id(("row-done", ix))
                        .group("row-done")
                        .size(px(ROW_GUTTER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.done(r.clone(), cx)
                        }))
                        .child(done_check(false)),
                ),
                _ if unread => d.child(div().size(px(UNREAD_DOT)).rounded_full().bg(c(ACCENT))),
                _ => d,
            });

        let menu_ref = r.clone();
        div()
            .id(("thread", ix))
            .on_hover(cx.listener({
                let r = r.clone();
                move |this, h: &bool, window, cx| {
                    this.set_row_hover(("thread", ix), *h, cx);
                    this.hover_thread(&r, *h, window, cx);
                }
            }))
            .ml(px(-12. - ROW_GUTTER))
            .mr(px(-12.))
            // Fixed, so swapping the date for taller verbs on hover moves nothing
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .cursor_pointer()
            .when(archived, |d| d.opacity(0.5))
            .on_click(cx.listener(move |this, _, window, cx| this.open_thread(open_ref.clone(), window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let entries = thread_menu(menu_ref.clone(), archived, trash_or_spam, movable, flagged, unread);
                    this.show_context_menu(ev.position, entries, cx);
                }),
            )
            .child(gutter)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .when(hovered, |d| d.bg(c(ROW)))
                    .child(avatar(identity.initials.clone(), identity.color, ROW_AVATAR))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(9.))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_baseline()
                                    .gap(px(9.))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .flex_shrink_0()
                                            .whitespace_nowrap()
                                            .text_size(px(14.5))
                                            .when(unread, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(c(INK)))
                                            .when(!unread, |d| d.text_color(c(MUTED)))
                                            .child(name)
                                            .when(t.count > 1, |d| {
                                                d.child(
                                                    div()
                                                        .ml(px(6.))
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::NORMAL)
                                                        .text_color(c(META))
                                                        .child(t.count.to_string()),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(14.5))
                                            .text_color(c(if unread { STRONG } else { QUIET }))
                                            .child(subject),
                                    )
                                    .when(t.latest.folder == Folder::Drafts, |d| {
                                        d.child(div().flex_shrink_0().text_size(px(12.)).text_color(c(WARN)).child("Draft"))
                                    })
                                    .children(send_status(t.latest.state)),
                            )
                            .child(if hovered { actions } else { meta }),
                    )
            )
            .into_any_element()
    }

    fn draft_row(&mut self, ix: usize, draft: &DraftRow, cx: &mut Context<Self>) -> AnyElement {
        let contacts = self.contacts.clone();
        let resolved = draft.to.first().map(|m| contacts.resolve(m));
        let name = if draft.to.is_empty() { "(no recipient)".to_string() } else { contacts.names(&draft.to) };
        let subject = if draft.subject.is_empty() || draft.subject == "(no subject)" { "Untitled".to_string() } else { draft.subject.clone() };
        let id = draft.id;
        let (acct, hdr) = (draft.account_id.clone(), draft.message_id_hdr.clone().unwrap_or_default());
        let (menu_acct, menu_hdr) = (acct.clone(), hdr.clone());
        let hovered = self.hovered_row == Some(("draft", ix));

        div()
            .id(("draft", ix))
            .on_hover(cx.listener(move |this, h: &bool, _, cx| this.set_row_hover(("draft", ix), *h, cx)))
            .mx(px(-12.))
            .px(px(12.))
            // Fixed, so swapping the date for taller verbs on hover moves nothing
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(c(ROW)))
            .on_click(cx.listener(move |this, _, window, cx| this.open_draft(id, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let (acct, hdr) = (menu_acct.clone(), menu_hdr.clone());
                    let entries = vec![
                        MenuEntry::Item("Edit draft".into(), Rc::new(move |this, w, cx| this.open_draft(id, w, cx))),
                        MenuEntry::Item(
                            "Delete draft".into(),
                            Rc::new(move |this, _, cx| this.delete_draft(acct.clone(), hdr.clone(), cx)),
                        ),
                    ];
                    this.show_context_menu(ev.position, entries, cx);
                }),
            )
            .child(match &resolved {
                Some(id) => avatar(id.initials.clone(), id.color, ROW_AVATAR),
                None => avatar("?", STACK, ROW_AVATAR),
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(9.))
                            .overflow_hidden()
                            .child(div().flex_shrink_0().whitespace_nowrap().text_size(px(14.5)).text_color(c(MUTED)).child(name))
                            .child(div().min_w_0().truncate().text_size(px(14.5)).text_color(c(QUIET)).child(subject)),
                    )
                    .child(if hovered {
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(2.))
                            .mr(px(-BUTTON_PAD))
                            .text_size(px(13.))
                            .text_color(c(STRONG))
                            .child(row_icon_action(("draft-del", ix), "icons/trash.svg", "Delete draft", Box::new(cx.listener(move |this, _, _, cx| this.delete_draft(acct.clone(), hdr.clone(), cx)))))
                            .child(row_action(("draft-open", ix), "Open", true, Box::new(cx.listener(move |this, _, w, cx| this.open_draft(id, w, cx)))))
                    } else {
                        row_meta(false, false, short_date(draft.date_ms))
                    }),
            )
            .into_any_element()
    }
}

fn thread_menu(r: ThreadRef, archived: bool, trash_or_spam: bool, movable: bool, flagged: bool, unread: bool) -> Vec<MenuEntry> {
    let act = |label: &str, action: ThreadAction, r: &ThreadRef| {
        let r = r.clone();
        MenuEntry::Item(label.to_string().into(), Rc::new(move |this: &mut FlintApp, _: &mut Window, cx: &mut Context<FlintApp>| this.thread_action(vec![r.clone()], action, cx)))
    };
    let mut entries = Vec::new();
    if !trash_or_spam {
        for (label, kind) in [("Reply", ReplyKind::Reply), ("Reply all", ReplyKind::ReplyAll), ("Forward", ReplyKind::Forward)] {
            let r = r.clone();
            entries.push(MenuEntry::Item(label.into(), Rc::new(move |this, window, cx| this.open_thread_to_reply(r.clone(), kind, window, cx))));
        }
        entries.push(MenuEntry::Separator);
        if archived {
            entries.push(act("Move to Inbox", ThreadAction::ToggleArchive, &r));
        } else {
            let r2 = r.clone();
            entries.push(MenuEntry::Item("Done".into(), Rc::new(move |this, _, cx| this.done(r2.clone(), cx))));
        }
    }
    entries.push(act(if flagged { "Unpin" } else { "Pin" }, ThreadAction::ToggleFlagged, &r));
    entries.push(act(if unread { "Mark as read" } else { "Mark as unread" }, ThreadAction::ToggleSeen, &r));
    if trash_or_spam || movable {
        entries.push(MenuEntry::Separator);
    }
    if trash_or_spam {
        entries.push(act("Move to Inbox", ThreadAction::Inbox, &r));
    } else if movable {
        entries.push(act("Move to Trash", ThreadAction::Trash, &r));
        entries.push(act("Move to Spam", ThreadAction::Spam, &r));
    }
    entries
}

/// Still in the inbox (not trash or spam), so "Done" applies, as on its row
pub fn can_mark_done(t: &WireThread) -> bool {
    let f = t.folders;
    f.contains(Folder::Inbox) && !f.any(&[Folder::Trash, Folder::Spam])
}

/// One quiet centred line for an empty list (its look is
/// `StatesLook::notice` in the theme's `kiln_theme()`)
pub fn empty_notice(text: impl Into<SharedString>) -> kiln_ui::Notice {
    kiln_ui::Notice::new(text)
}

/// The round Done check of the left gutter. Hollow until the "row-done" group
/// under it is hovered; `previewed` fills it in a quieter blue, for rows a
/// hovered "Mark all done" would take.
fn done_check(previewed: bool) -> Div {
    div()
        .size(px(DONE_CHECK))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border(px(1.5))
        .map(|d| {
            if previewed {
                d.bg(c(ACCENT_DIM)).border_color(c(ACCENT_DIM))
            } else {
                d.border_color(c(HINT)).group_hover("row-done", |s| s.bg(c(ACCENT)).border_color(c(ACCENT)))
            }
        })
        .child(svg().path("icons/check.svg").size(px(DONE_CHECK - 8.)).map(|s| {
            if previewed {
                s.text_color(c(ACCENT_LIGHT))
            } else {
                s.text_color(c(META)).group_hover("row-done", |s| s.text_color(c(ON_ACCENT)))
            }
        }))
}

/// Section header geometry (see `section_row`): row height, margin below;
/// places the preview string's ends on the checks' centres
const SECTION_ROW: f32 = 26.;
const SECTION_GAP: f32 = 4.;
/// The accent at about a third over the page ground, opaque so the preview
/// string runs behind the checks rather than through them
const ACCENT_DIM: u32 = 0x344562;

const UNREAD_DOT: f32 = 7.;
/// Slot left of a thread row's hover ground, holding the dot or the Done check
const ROW_GUTTER: f32 = 28.;
const DONE_CHECK: f32 = 18.;

/// The right end of a row: marks, then the date right-aligned in a fixed
/// column, so dates line up down the list
fn row_meta(attachments: bool, flagged: bool, date: String) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.))
        .when(attachments, |d| d.child(svg().path("icons/paperclip.svg").size(px(13.)).flex_shrink_0().text_color(c(META))))
        .when(flagged, |d| d.child(div().text_size(px(10.)).text_color(ca(WARN, 0.85)).child("◆")))
        .child(div().min_w(px(58.)).whitespace_nowrap().text_right().text_size(px(12.5)).text_color(c(META)).child(date))
}

/// Compact lifecycle label for mail that hasn't reached Gmail (or failed to)
pub fn send_status(state: MessageState) -> Option<Div> {
    let (label, failed) = match state {
        MessageState::Failed => ("Failed to send", true),
        MessageState::Queued | MessageState::Sending => ("Sending…", false),
        _ => return None,
    };
    Some(
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(c(if failed { DANGER } else { META }))
            .when(!failed, |d| d.child(spinner()))
            .child(label),
    )
}
