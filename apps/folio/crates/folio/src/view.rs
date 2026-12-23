//! Reading modes (M5): one page at a time or the continuous column, facing pages (with a cover),
//! the view turned a quarter at a time, and presentation (full screen, nothing but the page).
//! The toolbar's View button opens a menu of them; each has a key, and a document remembers its
//! mode (`DocState::view`).

use crate::app::FolioApp;
use crate::theme;
use crate::viewer::ZoomMode;
use folio_core::layout::Spread;
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder;
use kiln_ui::px as zpx;
use kiln_ui::{PopoverDivider, PopoverItem};
use std::time::{Duration, Instant};

/// How long presentation's controls stay after the pointer stops
const PRESENT_CHROME: Duration = Duration::from_millis(1800);

/// What presentation changed, put back when it ends
pub struct Present {
    pub paged: bool,
    pub mode: ZoomMode,
    /// The window was already full screen
    pub was_full: bool,
    /// The controls show until then (the pointer moved)
    pub chrome_until: Instant,
}

/// A control's tooltip: what it does and its keys
pub fn tip(label: &str, mac: &'static str, other: &'static str) -> String {
    format!("{label}  {}", keys(mac, other))
}

/// The keys, as the menus and tooltips show them
pub fn keys(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

impl FolioApp {
    /// One page at a time (`true`) or the continuous column
    pub fn set_paged(&mut self, paged: bool, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_mut().filter(|v| v.opened) else { return };
        if v.paged == paged {
            return;
        }
        v.set_paged(paged);
        v.pump(&mut self.engine);
        self.notice(if paged { "Page by page" } else { "Continuous scroll" }, cx);
        self.save_place();
        cx.notify();
    }

    /// Pages alone, facing, or facing after a cover
    pub fn set_spread(&mut self, spread: Spread, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_mut().filter(|v| v.opened) else { return };
        let rot = v.layout.rotation();
        if v.layout.spread() == spread {
            return;
        }
        v.arrange(spread, rot, &mut self.engine);
        self.notice(
            match spread {
                Spread::Single => "One page",
                Spread::Two => "Two pages",
                Spread::Cover => "Two pages with cover",
            },
            cx,
        );
        self.save_place();
        cx.notify();
    }

    /// Turn the view a quarter turn right (`by` 1) or left (-1)
    pub fn rotate(&mut self, by: i8, cx: &mut Context<Self>) {
        if self.doc.viewer.as_ref().is_none_or(|v| !v.opened) {
            return;
        }
        // Marking up works on upright pages
        if self.doc.markup.on {
            self.markup_off(cx);
        }
        let Some(v) = self.doc.viewer.as_mut().filter(|v| v.opened) else { return };
        let rot = (v.layout.rotation() as i8 + by).rem_euclid(4) as u8;
        let spread = v.layout.spread();
        v.arrange(spread, rot, &mut self.engine);
        self.notice(if by > 0 { "Rotated right" } else { "Rotated left" }, cx);
        self.save_place();
        cx.notify();
    }

    /// The next (`by` > 0) or previous page or spread, in whichever mode
    pub fn step_page(&mut self, by: i32, cx: &mut Context<Self>) {
        self.with_viewer(cx, |v| {
            if v.paged {
                v.turn_page(by);
            } else {
                let r = v.layout.row_of(v.current_page()) as i64 + i64::from(by);
                let r = r.clamp(0, v.layout.rows().saturating_sub(1) as i64) as usize;
                let p = v.layout.row_pages(r).start;
                v.go_to_page(p, true);
            }
        });
    }

    pub fn presenting(&self) -> bool {
        self.present.is_some()
    }

    /// Full screen, the chrome gone, one page at a time, each fitted whole
    pub fn toggle_present(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.present.take() {
            if let Some(v) = self.doc.viewer.as_mut() {
                v.set_paged(p.paged);
                v.set_mode(p.mode);
                v.pump(&mut self.engine);
            }
            if !p.was_full && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        if self.doc.viewer.as_ref().is_some_and(|v| v.opened) && self.doc.markup.on {
            self.end_text(window, cx);
            self.markup_off(cx);
        }
        let Some(v) = self.doc.viewer.as_mut().filter(|v| v.opened) else { return };
        let was_full = window.is_fullscreen();
        self.present = Some(Present { paged: v.paged, mode: v.mode, was_full, chrome_until: Instant::now() + PRESENT_CHROME });
        v.set_paged(true);
        v.set_mode(ZoomMode::FitPage);
        v.pump(&mut self.engine);
        self.doc.text.sel = None;
        self.doc.text.menu = None;
        self.view_menu = None;
        if !was_full {
            window.toggle_fullscreen();
        }
        self.focus.focus(window, cx);
        self.wake_present_chrome(cx);
    }

    /// The pointer moved in presentation: its controls show for a moment
    pub fn wake_present_chrome(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.present.as_mut() else { return };
        let was = p.chrome_until > Instant::now();
        p.chrome_until = Instant::now() + PRESENT_CHROME;
        if !was {
            cx.notify();
        }
        let until = p.chrome_until;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PRESENT_CHROME + Duration::from_millis(30)).await;
            this.update(cx, |this, cx| {
                if this.present.as_ref().is_some_and(|p| p.chrome_until == until) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Presentation's controls at the foot of the screen: back, the page, forward, leave
    pub fn present_chrome(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.present.as_ref()?;
        let v = self.doc.viewer.as_ref()?;
        let left = p.chrome_until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let fade = (left.as_secs_f32() / 0.25).min(1.);
        let page = crate::app::fmt_n(v.current_page() + 1);
        let of = crate::app::fmt_n(v.pages);
        let button = |id: &'static str, icon: &'static str, tip: &'static str| {
            div()
                .id(id)
                .size(zpx(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|d| d.bg(theme::alpha(theme::hsl(0., 0., 100.), 0.14)))
                .active(|d| d.bg(theme::alpha(theme::hsl(0., 0., 100.), 0.22)))
                .tooltip(kiln_ui::tooltip(tip))
                .child(svg().path(icon).size(zpx(16.)).text_color(theme::hsl(0., 0., 96.)))
        };
        Some(
            div()
                .absolute()
                .bottom(zpx(28.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .opacity(fade)
                .child(
                    div()
                        .id("present-chrome")
                        .occlude()
                        .h(zpx(44.))
                        .px(zpx(8.))
                        .flex()
                        .items_center()
                        .gap(zpx(4.))
                        .rounded_full()
                        .bg(theme::alpha(theme::hsl(220., 8., 14.), 0.86))
                        .border_1()
                        .border_color(theme::alpha(theme::hsl(0., 0., 100.), 0.10))
                        .shadow(theme::popover_shadows().to_vec())
                        .on_mouse_move(cx.listener(|this, _, _, cx| this.wake_present_chrome(cx)))
                        .child(
                            button("present-prev", "icons/folio/chevron-left.svg", "Previous  ←")
                                .on_click(cx.listener(|this, _, _, cx| this.step_page(-1, cx))),
                        )
                        .child(
                            div()
                                .min_w(zpx(92.))
                                .flex()
                                .justify_center()
                                .text_size(zpx(13.))
                                .text_color(theme::hsl(0., 0., 92.))
                                .child(format!("{page} of {of}")),
                        )
                        .child(
                            button("present-next", "icons/folio/chevron-right.svg", "Next  →")
                                .on_click(cx.listener(|this, _, _, cx| this.step_page(1, cx))),
                        )
                        .child(div().w(zpx(1.)).h(zpx(20.)).mx(zpx(4.)).bg(theme::alpha(theme::hsl(0., 0., 100.), 0.16)))
                        .child(
                            button("present-exit", "icons/folio/exit-fullscreen.svg", "Leave Presentation  Esc")
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_present(window, cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The View menu, under its toolbar button
    pub fn view_menu_el(&self, max_h: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.view_menu?;
        let v = self.doc.viewer.as_ref()?;
        let (paged, spread) = (v.paged, v.layout.spread());
        let item = |id: &'static str, icon: &'static str, label: &'static str, on: bool, key: &'static str| {
            PopoverItem::new(id, false)
                .gap(px(9.))
                .child(div().w(px(14.)).flex_none().when(on, |d| d.child(svg().path("icons/folio/check.svg").size(px(14.)).text_color(theme::accent()))))
                .child(svg().path(icon).size(px(15.)).flex_none().text_color(theme::ink_muted()))
                .child(label)
                .child(div().ml_auto().pl(px(20.)).text_color(theme::ink_subtle()).child(key))
        };
        // Wider than the right-click menu: the labels and their keys side by side
        let menu = kiln_ui::ContextMenu::new(at, max_h)
            .w(px(300.))
            .child(
                item("view-continuous", "icons/folio/scroll.svg", "Continuous Scroll", !paged, keys("⌘1", "Ctrl+1"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_menu = None;
                        this.set_paged(false, cx);
                    })),
            )
            .child(
                item("view-single", "icons/folio/page.svg", "Page by Page", paged, keys("⌘2", "Ctrl+2")).on_click(cx.listener(|this, _, _, cx| {
                    this.view_menu = None;
                    this.set_paged(true, cx);
                })),
            )
            .child(PopoverDivider::new())
            .child(
                item("view-two", "icons/folio/spread.svg", "Two Pages", spread == Spread::Two, keys("⌘3", "Ctrl+3")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.view_menu = None;
                        this.set_spread(Spread::Two, cx);
                    },
                )),
            )
            .child(
                item("view-cover", "icons/folio/cover.svg", "Two Pages with Cover", spread == Spread::Cover, keys("⌘4", "Ctrl+4")).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.view_menu = None;
                        this.set_spread(Spread::Cover, cx);
                    }),
                ),
            )
            .child(
                item("view-one", "icons/folio/one-up.svg", "One Page", spread == Spread::Single, keys("⌘5", "Ctrl+5")).on_click(cx.listener(|this, _, _, cx| {
                    this.view_menu = None;
                    this.set_spread(Spread::Single, cx);
                })),
            )
            .child(PopoverDivider::new())
            .child(
                item("view-rotl", "icons/folio/rotate-ccw.svg", "Rotate Left", false, keys("⌘L", "Ctrl+L")).on_click(cx.listener(|this, _, _, cx| {
                    this.view_menu = None;
                    this.rotate(-1, cx);
                })),
            )
            .child(
                item("view-rotr", "icons/folio/rotate-cw.svg", "Rotate Right", false, keys("⌘R", "Ctrl+R")).on_click(cx.listener(|this, _, _, cx| {
                    this.view_menu = None;
                    this.rotate(1, cx);
                })),
            )
            .child(PopoverDivider::new())
            .child(
                item("view-present", "icons/folio/present.svg", "Presentation", false, keys("⇧⌘F", "Ctrl+Shift+F")).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.view_menu = None;
                        this.toggle_present(window, cx);
                    },
                )),
            );
        Some(menu.into_any_element())
    }
}
