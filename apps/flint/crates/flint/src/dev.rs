//! Debug-build hook for screenshots: `FLINT_OPEN=<screen>` opens a screen once
//! the first data arrives. Screens: `thread:<n>` (nth inbox row), `compose`,
//! `compose-to:<typed>[|<keys>]`, `compose-attach[:big]`,
//! `compose-drop[:hover]`, `draft`, `search:<query>`, `results:<query>`,
//! `find:<n>:<words>[|<keys>]` (find bar in the nth row), `settings`, `menu`, `filter`,
//! `folder:<name>`, `group:<category>`, `reply`, `reply-full`, `context`, and `reply-to:`,
//! `reply-all:` or `forward:<n or subject>[|<keys>]` for a row of the inbox.

use crate::app::*;
use crate::util::replying::{Recipients, ReplyKind};
use crate::views::thread::ReplyMode;
use gpui_kit::*;
use crate::zoom::px;

impl FlintApp {
    pub fn dev_open_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cmd) = self.dev_open.clone() else { return };
        if !self.connected() {
            return;
        }
        let ready = if cmd.starts_with("mode:") || cmd.starts_with("find-in:") {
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

    /// Press `keys` once what was just opened has settled
    fn dev_keys_later(&mut self, keys: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(900)).await;
            this.update_in(cx, |this, window, cx| this.dev_apply(&format!("keys:{keys}"), window, cx)).ok();
        })
        .detach();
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
            // As from the right-click menu of the nth inbox row, or the first one
            // whose subject has the text; `|<keys>` then presses those keys
            "reply-to" | "reply-all" | "forward" => {
                let (which, keys) = arg.split_once('|').unwrap_or((arg, ""));
                let row = match &self.page {
                    PageState::List(l) => l.threads.iter().position(|t| t.subject.contains(which)),
                    _ => None,
                };
                let kind = match name {
                    "reply-to" => ReplyKind::Reply,
                    "reply-all" => ReplyKind::ReplyAll,
                    _ => ReplyKind::Forward,
                };
                if let Some(r) = first_thread(self, which.parse().ok().or(row).unwrap_or(0)) {
                    self.open_thread_to_reply(r, kind, window, cx);
                    if !keys.is_empty() {
                        self.dev_keys_later(keys.to_string(), window, cx);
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
                    comp.recipients.type_to(typed, window, cx);
                }
                if !keys.is_empty() {
                    self.dev_keys_later(keys.to_string(), window, cx);
                }
            }
            // The composer with demo files attached (`:big` adds one over the limit)
            "compose-attach" => {
                self.open_compose(None, Some("Priya Raghavan <priya@example.org>".into()), window, cx);
                let mut files = demo_files();
                if arg == "big" {
                    files.push(demo_file("Lisbon trip (raw video).mov", 31 * 1024 * 1024));
                }
                self.attach_paths(files, cx);
            }
            // A draft saved with files, then reopened: its files come back from the store
            "draft-files" => {
                let account = self.accounts.first().map(|a| a.id.clone()).unwrap_or_default();
                let mb = |a: &str| flint_core::Mailbox { name: None, address: a.into() };
                let Some(input) = self.composed_input(Composition {
                    recipients: Recipients { to: vec![mb("priya@example.org")], cc: vec![mb("jake.okafor@example.net")], bcc: vec![mb("linda.rivera@example.com")] },
                    subject: "Itinerary",
                    markdown: "Draft with files",
                    quote: None,
                    link: &Default::default(),
                    account_id: &account,
                    message_id: None,
                    with_signature: false,
                }) else {
                    return;
                };
                let files: Vec<_> = demo_files().iter().filter_map(|p| flint_core::outgoing::describe(p)).collect();
                let input = flint_core::LocalMessageInput { files, ..input };
                self.bg(
                    cx,
                    move |engine| {
                        let hdr = engine.save_draft(input)?;
                        engine.store().message_by_hdr(&account, &hdr)
                    },
                    |this, result, cx| match result {
                        Ok(Some(draft)) => {
                            this.dev_open = Some("reopen".into());
                            this.dev_draft = Some(draft);
                            cx.notify();
                        }
                        other => log::warn!("draft-files: {:?}", other.err()),
                    },
                );
            }
            "reopen" => {
                if let Some(draft) = self.dev_draft.take() {
                    self.open_draft(draft.id, window, cx);
                }
            }
            // Files dragged from the file manager onto the composer, through the
            // window's real drop path; `:hover` stops before letting go
            "compose-drop" => {
                self.open_compose(None, None, window, cx);
                let hover_only = arg == "hover";
                cx.spawn_in(window, async move |_, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                    cx.update(|window, cx| {
                        let size = window.viewport_size();
                        let position = point(size.width / 2., size.height / 2.);
                        let paths = ExternalPaths(demo_files().into_iter().collect());
                        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position, paths }), cx);
                        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position }), cx);
                        if !hover_only {
                            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position }), cx);
                        }
                        window.refresh();
                    })
                    .ok();
                })
                .detach();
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
            // The find bar opened with its key and `words` typed in; `|<keys>` are
            // then pressed (the words are let settle first)
            "find" => {
                let (n, words) = arg.split_once(':').unwrap_or((arg, ""));
                if let Some(r) = first_thread(self, n.parse().unwrap_or(0)) {
                    self.open_thread(r, window, cx);
                    self.dev_open = Some(format!("find-in:{words}"));
                }
            }
            "find-in" => {
                let (words, keys) = arg.split_once('|').unwrap_or((arg, ""));
                let open = if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-f" };
                let typed = words.chars().map(|c| if c == ' ' { "space".to_string() } else { c.to_string() });
                let first = std::iter::once(open.to_string()).chain(typed).collect::<Vec<_>>().join(" ");
                self.dev_apply(&format!("keys:{first}"), window, cx);
                let keys = keys.to_string();
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(1200)).await;
                    this.update_in(cx, |this, window, cx| this.dev_apply(&format!("keys:{keys}"), window, cx)).ok();
                })
                .detach();
            }
            "results" => self.open_results(arg.to_string(), window, cx),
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

/// A file of `size` bytes (sparse: it takes no disk) in a temp folder, for the composer screens
fn demo_file(name: &str, size: u64) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("flint-demo-attach");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(name);
    if let Ok(f) = std::fs::File::create(&path) {
        let _ = f.set_len(size);
    }
    path
}

fn demo_files() -> Vec<std::path::PathBuf> {
    vec![
        demo_file("Lisbon itinerary — May 14–21 (final).pdf", 182_400),
        demo_file("IMG_2041.jpg", 3_204_112),
        demo_file("packing list.md", 2_150),
    ]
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
                kiln_ui::quit::allow();
                cx.quit();
            })
            .ok();
        })
        .detach();
    }
}
