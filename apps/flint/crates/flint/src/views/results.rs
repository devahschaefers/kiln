//! Every conversation a search finds, as a list like any other: newest
//! first, a page at a time, with the usual row actions.
//!
//! The store answers at once. The mail servers are asked meanwhile, and what
//! they have that the store didn't goes into the store and so into this
//! list. Nothing on screen moves for it: rows that belong further down are
//! added there, and any that belong above what is loaded wait behind a
//! "Show" in the header. Offline, the local results stand.

use crate::app::*;
use crate::theme::*;
use crate::views::list::empty_notice;
use crate::views::widgets::*;
use flint_core::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Rounds of server search the bottom of the list starts by itself before it
/// asks whether to go on (a round reads up to 1000 ids)
const AUTO_ROUNDS: u32 = 5;

/// What a results list knows beyond its rows
pub struct ResultsState {
    /// Finds the list again when a server answers: it may have been put away
    /// for a conversation opened from it
    id: u64,
    /// Messages the servers found that only they can vouch for
    hits: Vec<MessageId>,
    /// Where each account's search goes on; None before the first round
    next: Option<Vec<(AccountId, Option<String>)>>,
    asking: bool,
    /// Some account couldn't be asked
    failed: bool,
    rounds: u32,
    /// Conversations found that belong above rows already shown
    waiting: usize,
    /// The next reload may put them there
    show_waiting: bool,
}

impl ResultsState {
    fn new() -> Self {
        ResultsState {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            hits: Vec::new(),
            next: None,
            asking: false,
            failed: false,
            rounds: 0,
            waiting: 0,
            show_waiting: false,
        }
    }

    pub fn hits(&self) -> Vec<MessageId> {
        self.hits.clone()
    }

    /// The rows to show after a reload
    pub fn take_in(&mut self, shown: &[WireThread], fresh: Vec<WireThread>) -> Vec<WireThread> {
        if std::mem::take(&mut self.show_waiting) {
            self.waiting = 0;
            return fresh;
        }
        let (rows, waiting) = merge(shown, fresh);
        self.waiting = waiting;
        rows
    }

    fn has_more(&self) -> bool {
        self.next.as_ref().is_some_and(|n| !n.is_empty())
    }
}

/// `fresh` (newest first) worked into the rows on screen without moving any:
/// those stay where they are, updated; new ones after the last of them are
/// added; new ones before it are only counted.
fn merge(shown: &[WireThread], fresh: Vec<WireThread>) -> (Vec<WireThread>, usize) {
    let Some(last) = shown.last().map(WireThread::cursor) else { return (fresh, 0) };
    let mut by_ref: HashMap<ThreadRef, usize> = fresh.iter().enumerate().map(|(i, t)| (t.thread_ref(), i)).collect();
    let mut fresh: Vec<Option<WireThread>> = fresh.into_iter().map(Some).collect();
    let mut rows: Vec<WireThread> = shown
        .iter()
        .filter_map(|old| {
            let now = fresh[by_ref.remove(&old.thread_ref())?].take()?;
            // It keeps its place, so it keeps the date that put it there
            Some(WireThread { latest_date_ms: old.latest_date_ms, ..now })
        })
        .collect();
    let mut waiting = 0;
    for t in fresh.into_iter().flatten() {
        if last.is_before(&t.cursor()) {
            rows.push(t);
        } else {
            waiting += 1;
        }
    }
    (rows, waiting)
}

impl FlintApp {
    /// Open the full list for what is typed in the search box
    pub fn open_results(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        // As for opening a conversation from the search box
        if self.composer_put_away(window, cx) {
            self.show_toast("Saved to Drafts", None, cx);
        }
        if self.composer.is_some() {
            return;
        }
        if !matches!(self.view, Screen::Results(_)) {
            let from = if self.view == Screen::Settings { self.prev_view.clone().unwrap_or(Screen::Inbox) } else { self.view.clone() };
            self.results_from = Some((from, self.prev_view.take()));
        }
        self.enter(Screen::Results(query.into()), window, cx);
    }

    /// Back to where the search was opened
    pub fn leave_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (view, prev) = self.results_from.take().unwrap_or((Screen::Inbox, None));
        self.enter(view, window, cx);
        self.prev_view = prev;
    }

    /// A new results list: ask the servers for it too
    pub fn start_results(&mut self, cx: &mut Context<Self>) {
        let PageState::List(list) = &mut self.page else { return };
        list.results = Some(ResultsState::new());
        self.ask_servers(cx);
    }

    fn results_mut(&mut self, id: u64) -> Option<&mut ResultsState> {
        let here = match &mut self.page {
            PageState::List(l) => l.results.as_mut(),
            _ => None,
        };
        here.into_iter().chain(self.saved_list.iter_mut().filter_map(|(_, l, _)| l.results.as_mut())).find(|r| r.id == id)
    }

    fn ask_servers(&mut self, cx: &mut Context<Self>) {
        let Screen::Results(query) = self.view.clone() else { return };
        let scope = self.scope();
        let PageState::List(ListPage { results: Some(results), .. }) = &mut self.page else { return };
        if results.asking {
            return;
        }
        results.asking = true;
        results.rounds += 1;
        let id = results.id;
        let next = results.next.take();
        self.bg(
            cx,
            move |engine| engine.search_servers(&query, scope.as_ref(), next),
            move |this, answer, cx| {
                let Some(results) = this.results_mut(id) else { return };
                results.asking = false;
                results.next = Some(Vec::new());
                match answer {
                    Ok(answer) => {
                        results.failed |= answer.failed > 0;
                        results.next = Some(answer.next);
                        for hit in answer.hits {
                            if !results.hits.contains(&hit) {
                                results.hits.push(hit);
                            }
                        }
                    }
                    Err(err) => {
                        log::error!("server search failed: {err:#}");
                        results.failed = true;
                    }
                }
                // Put away, it reloads when it comes back
                if matches!(&this.page, PageState::List(ListPage { results: Some(r), .. }) if r.id == id) {
                    this.reload_page(cx);
                }
            },
        );
    }

    /// The bottom of the list is near and the store has no more
    pub fn results_reached_end(&mut self, cx: &mut Context<Self>) {
        if let PageState::List(ListPage { results: Some(r), .. }) = &self.page {
            if r.has_more() && !r.asking && r.rounds < AUTO_ROUNDS {
                self.ask_servers(cx);
            }
        }
    }

    pub fn render_results(&mut self, query: Arc<str>, cx: &mut Context<Self>) -> AnyElement {
        let PageState::List(list) = &self.page else { return div().into_any_element() };
        let Some(results) = &list.results else { return div().into_any_element() };
        let threads = list.threads.clone();
        let settled = list.loaded_once && !list.loading;
        let (asking, waiting) = (results.asking, results.waiting);
        // In the header, so its coming and going moves nothing
        let status: Option<AnyElement> = if waiting > 0 {
            let label = format!("{waiting} more found · Show");
            let show = text_action(
                "results-show",
                label,
                true,
                Box::new(cx.listener(|this, _, _, cx| {
                    if let PageState::List(ListPage { results: Some(r), .. }) = &mut this.page {
                        r.show_waiting = true;
                    }
                    this.reload_page(cx);
                })),
            );
            Some(trailing_actions().child(show).into_any_element())
        } else {
            let text = match (asking, results.failed) {
                (true, _) => Some("Searching the server…"),
                (false, true) => Some("Couldn't reach the server"),
                (false, false) => None,
            };
            text.map(|t| div().flex_none().whitespace_nowrap().text_size(px(13.)).text_color(c(META)).child(t).into_any_element())
        };
        let keep_going = settled && !list.has_more && !asking && results.has_more() && results.rounds >= AUTO_ROUNDS;
        let nothing = (settled && threads.is_empty()).then(|| {
            if asking {
                "Nothing on this computer. Searching the server…".to_string()
            } else {
                format!("No mail matches “{query}”")
            }
        });
        div()
            .child(top_row().child(self.back_link(cx)).child(spacer()).children(status))
            .child(
                // The title is the search: click it to change it
                div().flex().mt(px(12.)).child(
                    div()
                        .id("results-title")
                        .min_w_0()
                        .mx(px(-BUTTON_PAD))
                        .px(px(BUTTON_PAD))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(HOVER)))
                        .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)))
                        .child(page_title(query.to_string()).truncate()),
                ),
            )
            .children(self.thread_sections(&threads, cx))
            .children(nothing.map(empty_notice))
            .when(keep_going, |d| {
                d.child(div().flex().mt(px(16.)).ml(px(-BUTTON_PAD)).child(text_action(
                    "results-further",
                    "Search further back on the server",
                    true,
                    Box::new(cx.listener(|this, _, _, cx| {
                        if let PageState::List(ListPage { results: Some(r), .. }) = &mut this.page {
                            r.rounds = 0;
                        }
                        this.ask_servers(cx);
                    })),
                )))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // (Not all of it: gpui has a `test` macro of its own)
    use super::{merge, ResultsState};
    use flint_core::*;

    fn row(key: &str, date: i64) -> WireThread {
        WireThread {
            account_id: "a".into(),
            thread_key: key.into(),
            subject: String::new(),
            latest_date_ms: date,
            count: 1,
            unread: 0,
            flagged: false,
            category: Category::People,
            folders: FolderSet::EMPTY,
            latest: ThreadLatest {
                from: Mailbox { name: None, address: "x@y.z".into() },
                to: vec![],
                folder: Folder::Inbox,
                state: MessageState::Synced,
            },
            counterpart: None,
            has_attachments: false,
        }
    }

    fn keys(rows: &[WireThread]) -> Vec<&str> {
        rows.iter().map(|t| t.thread_key.as_str()).collect()
    }

    #[test]
    fn server_finds_never_move_a_row() {
        let shown = [row("a", 90), row("b", 70), row("c", 50)];
        let fresh = vec![row("new", 95), row("a", 90), row("mid", 80), row("b", 70), row("c", 50), row("old", 40), row("older", 10)];
        let (rows, waiting) = merge(&shown, fresh.clone());
        assert_eq!(keys(&rows), ["a", "b", "c", "old", "older"]);
        assert_eq!(waiting, 2);
        // Still waiting, and nothing twice, when it reloads again
        let (again, waiting) = merge(&rows, fresh.clone());
        assert_eq!((keys(&again), waiting), (vec!["a", "b", "c", "old", "older"], 2));

        let mut state = ResultsState::new();
        assert_eq!(keys(&state.take_in(&shown, fresh.clone())).len(), 5);
        assert_eq!(state.waiting, 2);
        state.show_waiting = true;
        assert_eq!(keys(&state.take_in(&rows, fresh)), ["new", "a", "mid", "b", "c", "old", "older"]);
        assert_eq!(state.waiting, 0);
    }

    #[test]
    fn with_nothing_on_screen_everything_shows() {
        let (rows, waiting) = merge(&[], vec![row("a", 2), row("b", 1)]);
        assert_eq!((keys(&rows), waiting), (vec!["a", "b"], 0));
    }

    #[test]
    fn rows_update_in_place_and_leave_when_they_stop_matching() {
        let shown = [row("a", 90), row("gone", 80), row("b", 70)];
        // "b" got a reply (now newest) and was read; "gone" no longer matches
        let fresh = vec![WireThread { count: 2, ..row("b", 100) }, row("a", 90)];
        let (rows, waiting) = merge(&shown, fresh);
        assert_eq!((keys(&rows), waiting), (vec!["a", "b"], 0));
        assert_eq!((rows[1].count, rows[1].latest_date_ms), (2, 70));
    }

    #[test]
    fn a_tie_on_the_date_is_settled_by_the_key() {
        let (rows, waiting) = merge(&[row("m", 50)], vec![row("c", 50), row("m", 50), row("z", 50)]);
        assert_eq!((keys(&rows), waiting), (vec!["m", "z"], 1));
    }
}
