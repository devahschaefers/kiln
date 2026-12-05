//! The in-between states, in one quiet grammar on every page:
//!
//! * **Loading:** ghosts in the exact shape of what's coming (the same card
//!   sizes, tile heights and row heights), breathing slowly, so nothing
//!   moves when the real thing lands.
//! * **Failing:** a glyph in a soft circle, a title in the owner's terms, a
//!   sentence, and what to do. Waits Markify can sit out (offline, rate
//!   limited) count down and retry by themselves. Signed out offers the
//!   sign-in command to copy. No modals, no red.
//! * **Empty:** what isn't there yet, and what would fill it.
//! * **Set up playback:** what playback needs, step by step, while
//!   browsing and the queue keep working.

use crate::app::*;
use crate::session::{Playback, Problem};
use crate::views::pages::{CARD_GAP, MIN_CARD};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::music::tabular;
use hearth::theme::*;
use hearth::widgets::*;
use hearth::zoom::px;
use std::time::{Duration, Instant};

/// How many ghost rows a loading track list shows
const GHOST_ROWS: usize = 10;

/// A placeholder block
pub fn ghost(w: f32, h: f32) -> Div {
    div()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px((h / 2.).min(6.)))
        .bg(c(HOVER))
}

/// A text-line placeholder: `h` is the line's cap height, centred in `line`
fn ghost_line(w: f32, h: f32, line: f32) -> Div {
    div().h(px(line)).flex().items_center().child(ghost(w, h))
}

/// Breathe slowly while loading (one animation for the whole block)
pub fn breathing(id: impl Into<ElementId>, el: impl IntoElement + 'static) -> AnyElement {
    div()
        .child(el)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1400))
                .repeat()
                .with_easing(bounce(ease_in_out)),
            |d, t| d.opacity(0.55 + 0.45 * t),
        )
        .into_any_element()
}

/// The glyph for a problem
pub(crate) fn problem_icon(problem: &Problem) -> &'static str {
    match problem {
        Problem::Offline => "icons/wifi-off.svg",
        Problem::SignedOut => "icons/log-in.svg",
        Problem::RateLimited(_) => "icons/hourglass.svg",
        Problem::Other(_) => "icons/circle-alert.svg",
    }
}

/// A glyph in a soft circle
fn badge(icon: &'static str) -> Div {
    div()
        .size(px(44.))
        .rounded_full()
        .bg(c(HOVER))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path(icon).size(px(20.)).text_color(c(DIM)))
}

/// "Trying again in 12 s"
fn countdown(at: Instant) -> String {
    let secs = at
        .saturating_duration_since(Instant::now())
        .as_secs_f32()
        .ceil() as u64;
    if secs <= 1 {
        "Trying again…".into()
    } else if secs < 90 {
        format!("Trying again in {secs} s")
    } else {
        format!("Trying again in {} min", secs.div_ceil(60))
    }
}

/// A centred message: glyph, title, sentence, then an action row
pub fn message(
    icon: &'static str,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    actions: Option<AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .pt(px(140.))
        .child(badge(icon))
        .child(
            div()
                .mt(px(16.))
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(INK))
                .child(title.into()),
        )
        .child(
            div()
                .mt(px(6.))
                .max_w(px(400.))
                .text_center()
                .text_size(px(13.))
                .line_height(px(20.))
                // QUIET, not LABEL: a sentence to read needs 4.5:1
                .text_color(c(QUIET))
                .child(detail.into()),
        )
        .when_some(actions, |d, a| d.child(div().mt(px(18.)).child(a)))
}

impl MarkifyApp {
    /// A problem, with what the owner can do about it. Waits Markify sits
    /// out by itself (offline, rate limited) show the countdown; a rate
    /// limit offers no "Try again", since trying sooner only makes it
    /// longer. Signed out offers the sign-in command: Markify never signs
    /// in by itself.
    pub fn problem_state(
        &mut self,
        problem: &Problem,
        retry_at: Option<Instant>,
        retry: fn(&mut MarkifyApp, &mut Context<MarkifyApp>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let action = match problem {
            Problem::RateLimited(_) => None,
            Problem::SignedOut => Some(self.sign_in_action(cx)),
            Problem::Offline | Problem::Other(_) => Some(
                outline_button(
                    "problem-retry",
                    "Try again",
                    Box::new(cx.listener(move |this, _, _, cx| retry(this, cx))),
                )
                .into_any_element(),
            ),
        };
        let actions = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .children(action)
            // Tabular figures: the seconds tick without the line shifting
            .when_some(retry_at, |d, at| {
                d.child(
                    div()
                        .text_size(px(12.5))
                        .font_features(tabular())
                        .text_color(c(META))
                        .child(countdown(at)),
                )
            });
        message(
            problem_icon(problem),
            problem.title(),
            problem.detail(),
            Some(actions.into_any_element()),
        )
        .into_any_element()
    }

    /// "Copy sign-in command", and where to run it
    fn sign_in_action(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .child(outline_button(
                "sign-in-copy",
                "Copy sign-in command",
                Box::new(cx.listener(|this, _, _, cx| this.copy_sign_in(cx))),
            ))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(c(META))
                    .child("Run it in Terminal, then reopen Markify"),
            )
            .into_any_element()
    }

    /// The first run, before there's any sign-in on this Mac
    pub fn first_run(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let actions = self.sign_in_action(cx);
        message(
            "icons/log-in.svg",
            "Sign in to Spotify",
            "Markify uses your Premium account. Your sign-in stays on this Mac.",
            Some(actions),
        )
        .into_any_element()
    }

    /// One quiet line over what did load: "Couldn't load saved albums · Try again"
    pub fn partial_problem(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lib = &self.library;
        let problem = lib.problem.as_ref()?;
        if let (true, Some(at)) = (lib.failed.is_empty(), lib.cached_since) {
            return Some(self.cached_line(problem, at, cx));
        }
        if lib.failed.is_empty() {
            return None;
        }
        let what = match lib.failed.as_slice() {
            [one] => one.to_string(),
            [a, b] => format!("{a} and {b}"),
            many => format!("{} parts of your library", many.len()),
        };
        let reason = match problem {
            Problem::Other(_) => String::new(),
            p => format!(" ({})", p.title().to_lowercase()),
        };
        Some(
            div()
                .mt(px(14.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .text_color(c(LABEL))
                .child(
                    svg()
                        .path(problem_icon(problem))
                        .size(px(14.))
                        .text_color(c(META)),
                )
                .child(
                    div()
                        .truncate()
                        .child(format!("Couldn't load {what}{reason}")),
                )
                .when_some(lib.retry_at, |d, at| {
                    d.child(
                        div()
                            .font_features(tabular())
                            .text_color(c(META))
                            .child(format!("· {}", countdown(at).to_lowercase())),
                    )
                })
                .child(
                    text_action(
                        "partial-retry",
                        "Try again",
                        true,
                        Box::new(cx.listener(|this, _, _, cx| this.load_library(cx))),
                    )
                    .ml(px(-2.)),
                )
                .into_any_element(),
        )
    }

    /// Offline or rate limited with the mirror's library on screen:
    /// "You're offline · your library, last synced 2 hr ago · trying again in 15 s"
    fn cached_line(&self, problem: &Problem, synced_at: i64, cx: &mut Context<Self>) -> AnyElement {
        let now = now_ms().unwrap_or(synced_at);
        let rate_limited = matches!(problem, Problem::RateLimited(_));
        div()
            .mt(px(14.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(c(LABEL))
            .child(
                svg()
                    .path(problem_icon(problem))
                    .size(px(14.))
                    .text_color(c(META)),
            )
            .child(div().truncate().child(format!(
                "{} · your library, last synced {}",
                problem.title(),
                since(now - synced_at)
            )))
            .when_some(self.library.retry_at, |d, at| {
                d.child(
                    div()
                        .font_features(tabular())
                        .text_color(c(META))
                        .child(format!("· {}", countdown(at).to_lowercase())),
                )
            })
            // Spotify asked for a pause: no button that asks again
            .when(!rate_limited, |d| {
                d.child(
                    text_action(
                        "cached-retry",
                        "Try again",
                        true,
                        Box::new(cx.listener(|this, _, _, cx| this.load_library(cx))),
                    )
                    .ml(px(-2.)),
                )
            })
            .into_any_element()
    }

    /// The cards of a grid that hasn't loaded: the real grid's columns and sizes
    pub fn ghost_grid(&self, rows: usize, round: bool) -> AnyElement {
        let width = self.content_width() + CARD_GAP;
        let columns = ((width / (MIN_CARD + CARD_GAP)).floor() as usize).max(2);
        let card_w = width / columns as f32;
        let art = (card_w - CARD_GAP).floor();
        let cards = (0..rows * columns).map(|i| {
            // As a card: half a gap of padding, art, 9 gap, title, subtitle
            div().w(px(card_w)).p(px(CARD_GAP / 2.)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .when(round, |d| d.items_center())
                    .child(div().mb(px(9.)).child(if round {
                        ghost(art, art).rounded_full()
                    } else {
                        ghost(art, art)
                    }))
                    .child(ghost_line(art * [0.62, 0.48, 0.7, 0.55][i % 4], 9., 20.))
                    .child(ghost_line(art * [0.4, 0.34, 0.3, 0.44][i % 4], 7., 17.)),
            )
        });
        div()
            .mx(px(-CARD_GAP / 2.))
            .flex()
            .flex_wrap()
            .children(cards)
            .into_any_element()
    }

    /// Home's tiles that haven't loaded
    pub fn ghost_tiles(&self, count: usize) -> AnyElement {
        const COLUMNS: usize = 4;
        const GAP: f32 = 12.;
        let tile_w =
            ((self.content_width() - GAP * (COLUMNS as f32 - 1.)) / COLUMNS as f32).floor();
        let tiles = (0..count).map(|i| {
            div()
                .w(px(tile_w))
                .h(px(64.))
                .p(px(8.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(8.))
                .bg(c(PANEL))
                .child(ghost(48., 48.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(ghost_line(tile_w * [0.42, 0.32, 0.5, 0.38][i % 4], 9., 19.))
                        .child(ghost_line(tile_w * [0.3, 0.36, 0.26, 0.33][i % 4], 7., 17.)),
                )
        });
        div()
            .flex()
            .flex_wrap()
            .gap(px(GAP))
            .children(tiles)
            .into_any_element()
    }

    /// Track rows that haven't loaded (TRACK_ROW tall, art, two lines)
    pub fn ghost_rows(&self, art: bool) -> AnyElement {
        let rows = (0..GHOST_ROWS).map(|i| {
            div()
                .h(px(TRACK_ROW))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(14.))
                // Art leads a list's rows, a number an album's (as in track_row)
                .when(!art, |d| {
                    d.child(div().w(px(24.)).flex().justify_end().child(ghost(10., 8.)))
                })
                .when(art, |d| d.child(ghost(ROW_ART, ROW_ART)))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(ghost_line([210., 160., 240., 180., 140.][i % 5], 9., 20.))
                        .child(ghost_line([120., 90., 140., 100., 110.][i % 5], 7., 17.)),
                )
                .child(ghost(32., 8.))
        });
        div()
            .mx(px(-10.))
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }

    /// A collection page that's on its way: header and rows in their shapes
    pub fn render_page_loading(&mut self, round: bool) -> AnyElement {
        let art = self.header_art();
        let head = div()
            .flex()
            .items_end()
            .gap(px(28.))
            .pb(px(4.))
            .child(if round {
                ghost(art, art).rounded_full()
            } else {
                ghost(art, art).rounded(px(8.))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .pb(px(4.))
                    .child(ghost_line(52., 7., 14.))
                    .child(div().mt(px(6.)).child(ghost_line(300., 26., 44.)))
                    .child(div().mt(px(10.)).child(ghost_line(220., 9., 20.))),
            );
        let actions = div()
            .mt(px(20.))
            .mb(px(22.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(ghost(48., 48.).rounded_full());
        let body = div()
            .child(head)
            .child(actions)
            .child(self.ghost_rows(!round));
        self.page_frame(
            "page-loading",
            vec![breathing("page-ghost", body)],
            vec![],
            vec![],
            None,
        )
    }

    /// Home before the library has loaded
    pub fn render_home_loading(&mut self) -> AnyElement {
        let label = |w: f32| section_row().child(ghost(w, 9.));
        let body = div()
            .child(label(96.))
            .child(self.ghost_tiles(8))
            .child(label(104.))
            .child(self.ghost_grid(2, false));
        let header = div()
            .flex()
            .items_center()
            .h(px(TOP_ROW))
            .child(page_title("Home"));
        self.page_frame(
            "page-home",
            vec![header.into_any_element(), breathing("home-ghost", body)],
            vec![],
            vec![],
            None,
        )
    }

    /// The sidebar's playlist list before it has loaded
    pub fn ghost_sidebar_rows(&self) -> AnyElement {
        let rows = (0..9).map(|i| {
            // A sidebar_playlist's exact box: 36 tall, 6 in, 26 art
            div()
                .flex_none()
                .h(px(36.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(ghost(26., 26.).rounded(px(4.)))
                .child(ghost(
                    [96., 120., 80., 108., 72., 116., 90., 100., 84.][i],
                    8.,
                ))
        });
        breathing(
            "sidebar-ghost",
            div().flex().flex_col().gap(px(2.)).children(rows),
        )
    }

    /// Home with nothing saved yet
    pub fn empty_library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let actions = outline_button(
            "empty-search",
            "Search",
            Box::new(cx.listener(|this, _, window, cx| this.focus_search(window, cx))),
        );
        message(
            "icons/library.svg",
            "Your library is empty",
            "Playlists, albums and artists you save in Spotify show up here. Search to find something to start with.",
            Some(actions.into_any_element()),
        )
        .into_any_element()
    }

    // Set up playback

    pub fn render_setup(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .items_center()
            .h(px(TOP_ROW))
            .child(page_title("Set up playback"));
        let (reason, steps) = match &self.playback {
            Playback::Ready => {
                let body = message(
                    "icons/check.svg",
                    "Playback is ready",
                    "Nothing to set up. Pick something and press play.",
                    None,
                );
                return self.page_frame(
                    "page-setup",
                    vec![header.into_any_element(), body.into_any_element()],
                    vec![],
                    vec![],
                    None,
                );
            }
            Playback::NeedsSetup { reason, steps } => (reason.clone(), steps.clone()),
        };
        let intro = div()
            .mt(px(10.))
            .max_w(px(560.))
            .text_size(px(14.))
            .line_height(px(22.))
            .text_color(c(BODY))
            .child(format!(
                "{reason} Until then, everything else works: browse your library, search, and line songs up in the queue."
            ));
        let step_rows = steps.iter().enumerate().map(|(i, step)| {
            let mark = div()
                .flex_none()
                .size(px(26.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .when(step.done, |d| {
                    d.bg(ca(ACCENT, 0.16)).child(
                        svg()
                            .path("icons/check.svg")
                            .size(px(14.))
                            .text_color(c(ACCENT)),
                    )
                })
                .when(!step.done, |d| {
                    d.bg(veil(HOVER))
                        .text_color(c(DIM))
                        .child(format!("{}", i + 1))
                });
            div()
                .flex()
                .gap(px(16.))
                // Space between the steps, not rules
                .py(px(10.))
                .child(mark)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .pt(px(3.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if step.done { c(DIM) } else { c(INK) })
                                .child(step.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .text_color(c(QUIET))
                                .child(step.detail.clone()),
                        ),
                )
        });
        let steps_el = div()
            .mt(px(22.))
            .max_w(px(560.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(step_rows);
        // One command does every step that's left: it asks for the key, then
        // waits while you pair
        let command = div()
            .mt(px(18.))
            .max_w(px(560.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(c(LABEL))
                    .child("In Terminal, in the Markify folder:"),
            )
            .child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(veil(HOVER))
                    .font_family(hearth::theme::MONO)
                    .text_size(px(12.5))
                    .text_color(c(INK))
                    .child("cargo run -p markify-cli -- playback setup"),
            );
        let note = div()
            .mt(px(22.))
            .max_w(px(560.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.5))
            .text_color(c(META))
            .child(svg().path("icons/info.svg").size(px(14.)).flex_none().text_color(c(META)))
            // Pairing is the one exception: choosing Markify moves what's playing
            .child("Pairing moves what's playing to Markify once, at volume 0. Markify never takes over your other devices.");
        let back = text_action(
            "setup-back",
            "Back to your library",
            true,
            Box::new(cx.listener(|this, _, _, cx| this.go_back(cx))),
        )
        .ml(px(-BUTTON_PAD))
        .mt(px(18.));
        self.page_frame(
            "page-setup",
            vec![
                header.into_any_element(),
                intro.into_any_element(),
                steps_el.into_any_element(),
                command.into_any_element(),
                note.into_any_element(),
                back.into_any_element(),
            ],
            vec![],
            vec![],
            None,
        )
    }
}

/// Now, in ms since the epoch (the mirror's clock)
pub fn now_ms() -> Option<i64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}

/// How long ago, in a few words: "just now", "5 min ago", "2 hr ago", "3 days ago"
pub fn since(ms: i64) -> String {
    let min = ms.max(0) / 60_000;
    match min {
        0 => "just now".into(),
        1..=59 => format!("{min} min ago"),
        60..=2879 => format!("{} hr ago", min / 60),
        _ => format!("{} days ago", min / 1440),
    }
}

#[cfg(test)]
mod since_tests {
    use super::since;

    #[test]
    fn since_reads_as_words() {
        assert_eq!(since(-5), "just now");
        assert_eq!(since(30_000), "just now");
        assert_eq!(since(5 * 60_000), "5 min ago");
        assert_eq!(since(125 * 60_000), "2 hr ago");
        assert_eq!(since(47 * 3_600_000), "47 hr ago");
        assert_eq!(since(3 * 86_400_000), "3 days ago");
    }
}
