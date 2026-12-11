//! Debug-build hook for screenshots: `FLINT_OPEN=<screen>` opens a screen once
//! the first data arrives. Screens: `thread:<n>` (nth inbox row), `compose`,
//! `compose-to:<typed>[|<keys>]`, `draft`, `search:<query>`, `settings`, `menu`, `filter`, `folder:<name>`,
//! `group:<category>`, `reply`, `reply-full`, `context`.

use crate::app::*;
use crate::views::thread::ReplyMode;
use gpui_kit::*;
use crate::zoom::px;

impl FlintApp {
    pub fn dev_open_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cmd) = self.dev_open.clone() else { return };
        if !self.connected() {
            return;
        }
        let ready = if cmd.starts_with("mode:") {
            matches!(&self.page, PageState::Thread(t) if t.loaded)
        } else {
            matches!(&self.page, PageState::List(l) if l.loaded_once)
        };
        if !ready {
            return;
        }
        self.dev_open = None;
        cx.defer_in(window, move |this, window, cx| this.dev_apply(&cmd, window, cx));
    }

    fn dev_apply(&mut self, cmd: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, arg) = cmd.split_once(':').unwrap_or((cmd, ""));
        let first_thread = |this: &FlintApp, n: usize| match &this.page {
            PageState::List(l) => l.threads.get(n).map(|t| t.thread_ref()),
            _ => None,
        };
        match name {
            "thread" | "reply" | "reply-full" => {
                if let Some(r) = first_thread(self, arg.parse().unwrap_or(0)) {
                    self.open_thread(r, window, cx);
                    if name != "thread" {
                        let mode = if name == "reply" { ReplyMode::Open } else { ReplyMode::Full };
                        self.dev_open = Some(format!("mode:{}", mode as u8));
                    }
                }
            }
            "mode" => {
                let mode = if arg == "1" { ReplyMode::Open } else { ReplyMode::Full };
                self.dev_set_reply_mode(mode, window, cx);
            }
            // Space-separated keystrokes through the real dispatcher, e.g. "keys:cmd-= cmd-="
            "keys" => {
                let keys: Vec<String> = arg.split_whitespace().map(String::from).collect();
                cx.spawn_in(window, async move |_, cx| {
                    for k in keys {
                        let source: &'static str = Box::leak(k.clone().into_boxed_str());
                        let parsed = Keystroke::parse(source).map_err(|e| e.to_string());
                        match parsed {
                            Ok(ks) => {
                                cx.update(|window, cx| window.dispatch_keystroke(ks, cx)).ok();
                            }
                            Err(err) => log::warn!("FLINT_OPEN keys: {k}: {err}"),
                        }
                    }
                })
                .detach();
            }
            "compose" => self.open_compose(None, None, window, cx),
            // The composer with `arg` typed into To, suggestions showing once they
            // load; `compose-to:<typed>|<keys>` then presses those keys
            "compose-to" => {
                let (typed, keys) = arg.split_once('|').unwrap_or((arg, ""));
                self.open_compose(None, None, window, cx);
                if let Some(comp) = self.composer.as_mut() {
                    let to = comp.to.clone();
                    comp.to_text = typed.to_string();
                    comp.suggest.focused = true;
                    let text = typed.to_string();
                    to.update(cx, |s, cx| s.set_value(text, window, cx));
                }
                self.refresh_suggestions(cx);
                if !keys.is_empty() {
                    let keys = keys.to_string();
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(600)).await;
                        this.update_in(cx, |this, window, cx| this.dev_apply(&format!("keys:{keys}"), window, cx)).ok();
                    })
                    .detach();
                }
            }
            "draft" => self.open_folder(FolderView::Drafts, window, cx),
            "search" => {
                self.open_search(window, cx);
                if let Some(s) = &self.search {
                    let input = s.input.clone();
                    let q = arg.to_string();
                    input.update(cx, |s, cx| s.set_value(q, window, cx));
                }
                self.run_search(arg.to_string(), cx);
            }
            "settings" => self.open_settings(window, cx),
            "menu" => self.set_popover(Some(Popover::Menu), cx),
            "filter" => self.set_popover(Some(Popover::Filter), cx),
            "folder" => {
                let f = FolderView::MENU.into_iter().find(|f| f.title().eq_ignore_ascii_case(arg)).unwrap_or(FolderView::Pins);
                self.open_folder(f, window, cx);
            }
            "group" => self.open_group(flint_core::Category::parse(arg).unwrap_or_default(), window, cx),
            "context" => {
                if let Some(r) = first_thread(self, 0) {
                    let entries = vec![
                        MenuEntry::Item("Done".into(), std::rc::Rc::new(move |this, _, cx| this.done(r.clone(), cx))),
                        MenuEntry::Item("Pin".into(), std::rc::Rc::new(|_, _, _| {})),
                        MenuEntry::Item("Mark as read".into(), std::rc::Rc::new(|_, _, _| {})),
                        MenuEntry::Separator,
                        MenuEntry::Item("Move to Trash".into(), std::rc::Rc::new(|_, _, _| {})),
                        MenuEntry::Item("Move to Spam".into(), std::rc::Rc::new(|_, _, _| {})),
                    ];
                    self.show_context_menu(point(px(700.), px(330.)), entries, cx);
                }
            }
            _ => log::warn!("FLINT_OPEN: unknown screen {cmd}"),
        }
        cx.notify();
    }
}

#[cfg(feature = "screenshots")]
impl FlintApp {
    /// FLINT_SHOT=<path>: once the FLINT_OPEN screen is up, save the frame and quit
    pub fn dev_schedule_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(path) = std::env::var("FLINT_SHOT") else { return };
        if self.dev_open.is_some() || self.dev_shot_scheduled || !self.connected() {
            return;
        }
        self.dev_shot_scheduled = true;
        let delay = std::env::var("FLINT_SHOT_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(delay)).await;
            this.update_in(cx, |_, window, cx| {
                window.refresh();
                match window.render_to_image() {
                    Ok(img) => match img.save(&path) {
                        Ok(()) => log::info!("screenshot saved to {path}"),
                        Err(err) => log::error!("screenshot save failed: {err}"),
                    },
                    Err(err) => log::error!("screenshot failed: {err:#}"),
                }
                cx.quit();
            })
            .ok();
        })
        .detach();
    }
}
