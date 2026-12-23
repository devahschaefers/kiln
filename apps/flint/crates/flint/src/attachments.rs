//! Received attachments in the thread view: a chip per file under the body
//! of each expanded message, opened with the default app on click (fetched
//! first if it isn't on disk yet; see `Engine::download_attachment`), with
//! Save to Downloads and Show in Finder on right click. Files that could run
//! code are shown in Finder instead of opened.
//!
//! Also the images a body shows inline (`cid:` URLs): a render answers them
//! from the download cache or goes without, and the ones it missed are
//! downloaded in the background and the body rendered again, as remote
//! images are (`crate::images`).

use crate::app::*;
use crate::theme::*;
use crate::views::widgets::spinner;
use crate::zoom::px;
use flint_core::attachments::{error_text, find_by_cid, format_size, is_executable};
use flint_core::{AccountId, Attachment, Engine, RemoteId, WireMessage};
use flint_html::Fetcher;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One attachment of one message
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AttKey {
    pub account_id: AccountId,
    pub gmail_id: RemoteId,
    pub idx: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttJob {
    /// Being downloaded (or saved)
    Busy,
    Failed(String),
}

/// What a chip's click does once the file is on disk
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Open,
    Reveal,
    SaveCopy,
}

// ---------- inline (cid:) images ----------

/// A message's parts, for answering the `cid:` URLs of its body
#[derive(Debug, Clone, PartialEq)]
pub struct MessageParts {
    pub account_id: AccountId,
    pub gmail_id: RemoteId,
    pub attachments: Vec<Attachment>,
}

impl MessageParts {
    /// Some when the message has parts a body could reference
    pub fn of(m: &WireMessage) -> Option<Arc<MessageParts>> {
        let gmail_id = m.gmail_id.clone()?;
        m.attachments.iter().any(|a| a.content_id.is_some()).then(|| {
            Arc::new(MessageParts { account_id: m.account_id.clone(), gmail_id, attachments: m.attachments.clone() })
        })
    }
}

/// A failed inline image is tried again after this long
const RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Default)]
struct InlineState {
    /// Downloads under way, by cache path
    in_flight: HashSet<PathBuf>,
    failed: HashMap<PathBuf, Instant>,
}

fn inline_state() -> &'static Mutex<InlineState> {
    static STATE: OnceLock<Mutex<InlineState>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

/// What a render answers `cid:` URLs with: the downloaded part, or nothing
/// for now (the URL is added to `misses` for [`download_inline`])
pub fn parts_fetcher(engine: Engine, parts: Arc<MessageParts>, misses: Arc<Mutex<HashSet<String>>>) -> Fetcher {
    Arc::new(move |url: &str| {
        let att = find_by_cid(&parts.attachments, url)?;
        let path = engine.attachment_path(&parts.account_id, &parts.gmail_id, att);
        if let Ok(bytes) = std::fs::read(&path) {
            return Some(bytes);
        }
        let state = inline_state().lock().unwrap_or_else(|e| e.into_inner());
        let failed = state.failed.get(&path).is_some_and(|at| at.elapsed() < RETRY_AFTER);
        // On its way already: whoever asked first renders again when it lands
        if !failed && !state.in_flight.contains(&path) {
            misses.lock().unwrap_or_else(|e| e.into_inner()).insert(url.to_string());
        }
        None
    })
}

/// Download the parts these `cid:` URLs name (blocking); true when any landed
pub fn download_inline(engine: &Engine, parts: &MessageParts, urls: &[String]) -> bool {
    let mut landed = false;
    for url in urls {
        let Some(att) = find_by_cid(&parts.attachments, url) else { continue };
        let path = engine.attachment_path(&parts.account_id, &parts.gmail_id, att);
        if !inline_state().lock().unwrap_or_else(|e| e.into_inner()).in_flight.insert(path.clone()) {
            continue;
        }
        let res = engine.download_attachment(&parts.account_id, &parts.gmail_id, att);
        let mut state = inline_state().lock().unwrap_or_else(|e| e.into_inner());
        state.in_flight.remove(&path);
        match res {
            Ok(_) => {
                state.failed.remove(&path);
                landed = true;
            }
            Err(e) => {
                log::warn!("[attachments] inline image {url}: {e:#}");
                state.failed.insert(path, Instant::now());
            }
        }
    }
    landed
}

// ---------- chips ----------

/// "Quarterly report – final…v3.pdf": the start and the end (extension
/// included) of a long name, so files that differ only at the end stay apart
pub fn middle_truncate(name: &str, max_chars: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max_chars || max_chars < 5 {
        return name.to_string();
    }
    let tail = (max_chars / 3).max(4);
    let head = max_chars - tail - 1;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    format!("{}…{}", start.trim_end(), end)
}

/// A short type label for the chip's badge, and its colour
pub fn type_badge(name: &str, mime: &str) -> (String, u32) {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).filter(|e| !e.is_empty() && e.len() <= 5);
    let ty = mime.split('/').next().unwrap_or("");
    let color = match (ext.as_deref(), ty) {
        (Some("pdf"), _) => DANGER,
        (_, "image") => 0xb57edc,
        (Some("xls" | "xlsx" | "csv" | "numbers" | "ods"), _) => 0x43b581,
        (Some("ppt" | "pptx" | "key" | "odp"), _) => WARN,
        (Some("doc" | "docx" | "pages" | "odt" | "rtf" | "txt" | "md"), _) => ACCENT,
        (Some("ics" | "eml"), _) | (_, "message") => ACCENT,
        (_, "audio" | "video") => 0x5cc9c2,
        _ => QUIET,
    };
    let label = match ext {
        Some(e) => e.to_uppercase(),
        None if ty == "image" => "IMG".into(),
        None if ty == "message" => "EML".into(),
        None => "FILE".into(),
    };
    (label, color)
}

fn key_of(m: &WireMessage, a: &Attachment) -> Option<AttKey> {
    Some(AttKey { account_id: m.account_id.clone(), gmail_id: m.gmail_id.clone()?, idx: a.idx })
}

/// Finder on the Mac, the file manager elsewhere
fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else {
        "Show in Folder"
    }
}

impl FlintApp {
    /// Get the file (downloading it unless it is on disk), then open it,
    /// show it in Finder, or save a copy to Downloads
    fn with_attachment(&mut self, key: AttKey, att: Attachment, then: Then, cx: &mut Context<Self>) {
        if self.attachment_jobs.get(&key) == Some(&AttJob::Busy) {
            return;
        }
        // On disk already: no "Downloading…" flash
        if self.engine.cached_attachment(&key.account_id, &key.gmail_id, &att).is_none() {
            self.attachment_jobs.insert(key.clone(), AttJob::Busy);
        } else {
            self.attachment_jobs.remove(&key);
        }
        cx.notify();
        let (k, a) = (key.clone(), att.clone());
        self.bg(
            cx,
            move |engine| {
                let path = engine.download_attachment(&k.account_id, &k.gmail_id, &a)?;
                Ok::<_, anyhow::Error>(match then {
                    Then::SaveCopy => {
                        let saved = engine.save_attachment(&k.account_id, &k.gmail_id, &a).map_err(|e| format!("{e}"));
                        (path, Some(saved))
                    }
                    _ => (path, None),
                })
            },
            move |this, result, cx| {
                let name = att.display_name();
                match result {
                    Ok((path, saved)) => {
                        this.attachment_jobs.remove(&key);
                        match then {
                            Then::Open if is_executable(&name, &att.mime_type) => {
                                cx.reveal_path(&path);
                                this.show_toast(format!("“{name}” could run code, so it is shown in Finder instead of opened"), None, cx);
                            }
                            Then::Open => cx.open_with_system(&path),
                            Then::Reveal => cx.reveal_path(&path),
                            Then::SaveCopy => match saved {
                                Some(Ok(dest)) => {
                                    let shown = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
                                    let reveal: Handler = Rc::new(move |_, _, cx| cx.reveal_path(&dest));
                                    this.show_toast_with(format!("Saved “{shown}” to Downloads"), Some("Show".into()), Some(reveal), cx);
                                }
                                Some(Err(why)) => this.show_toast(format!("Couldn't save “{name}” to Downloads: {why}"), None, cx),
                                None => {}
                            },
                        }
                    }
                    Err(e) => {
                        log::warn!("[attachments] {name}: {e:#}");
                        let why = error_text(&e);
                        this.show_toast(format!("Couldn't download “{name}”. {why}"), None, cx);
                        this.attachment_jobs.insert(key, AttJob::Failed(why));
                    }
                }
            },
        );
    }

    fn attachment_menu(&mut self, key: AttKey, att: Attachment, position: Point<Pixels>, cx: &mut Context<Self>) {
        let item = |label: &str, then: Then| {
            let (key, att) = (key.clone(), att.clone());
            MenuEntry::Item(label.to_string().into(), Rc::new(move |this: &mut FlintApp, _: &mut Window, cx: &mut Context<FlintApp>| {
                this.with_attachment(key.clone(), att.clone(), then, cx)
            }) as Handler)
        };
        let open_label = if is_executable(&att.display_name(), &att.mime_type) { reveal_label() } else { "Open" };
        let entries = vec![
            item(open_label, Then::Open),
            item("Save to Downloads", Then::SaveCopy),
            MenuEntry::Separator,
            item(reveal_label(), Then::Reveal),
        ];
        self.show_context_menu(position, entries, cx);
    }

    /// The chips for a message's files, or None when it has none
    pub fn attachment_chips(&mut self, i: usize, m: &WireMessage, cx: &mut Context<Self>) -> Option<AnyElement> {
        let files: Vec<&Attachment> = m.file_attachments().collect();
        if files.is_empty() {
            return None;
        }
        let mut row = div().flex().flex_wrap().gap(px(8.)).mt(px(14.));
        for a in files {
            let Some(key) = key_of(m, a) else { continue };
            let job = self.attachment_jobs.get(&key).cloned();
            let name = a.display_name();
            let (badge, color) = type_badge(&name, &a.mime_type);
            let status: AnyElement = match &job {
                Some(AttJob::Busy) => div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(spinner().size(px(9.)))
                    .child("Downloading…")
                    .into_any_element(),
                Some(AttJob::Failed(_)) => div().text_color(c(DANGER)).child("Couldn't download · retry").into_any_element(),
                None => div().child(format_size(a.size)).into_any_element(),
            };
            let (click_key, click_att) = (key.clone(), a.clone());
            let (menu_key, menu_att) = (key.clone(), a.clone());
            row = row.child(
                div()
                    .id(SharedString::from(format!("att-{i}-{}", a.idx)))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .max_w(px(280.))
                    .min_w_0()
                    .pl(px(7.))
                    .pr(px(12.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(LINE_STRONG))
                    .bg(c(ROW))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(HOVER)).border_color(c(EDGE)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // A draft's block opens the composer on click; a chip in it doesn't
                        cx.stop_propagation();
                        this.with_attachment(click_key.clone(), click_att.clone(), Then::Open, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.attachment_menu(menu_key.clone(), menu_att.clone(), ev.position, cx)
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .min_w(px(30.))
                            .h(px(26.))
                            .px(px(4.))
                            .rounded(px(5.))
                            .bg(ca(color, 0.16))
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(color))
                            .child(badge),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .line_height(px(17.))
                                    .text_color(c(STRONG))
                                    .child(middle_truncate(&name, 34)),
                            )
                            .child(div().text_size(px(11.5)).line_height(px(15.)).text_color(c(META)).child(status)),
                    )
                    .when(job == Some(AttJob::Busy), |d| d.opacity(0.85)),
            );
        }
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's prelude brings a `test` macro of its own
    use super::{middle_truncate, type_badge, MessageParts};
    use crate::theme::{DANGER, QUIET};
    use flint_core::{Attachment, WireMessage};

    #[test]
    fn long_names_keep_their_start_and_end() {
        assert_eq!(middle_truncate("short.pdf", 34), "short.pdf");
        let long = "Quarterly planning document for the northwind team v3.pdf";
        let cut = middle_truncate(long, 34);
        assert_eq!(cut.chars().count(), 34);
        assert!(cut.starts_with("Quarterly planning") && cut.ends_with("v3.pdf") && cut.contains('…'), "{cut}");
    }

    #[test]
    fn badges_name_the_type() {
        assert_eq!(type_badge("a.PDF", "application/pdf"), ("PDF".into(), DANGER));
        assert_eq!(type_badge("image.png", "image/png").0, "PNG");
        assert_eq!(type_badge("noext", "image/heic").0, "IMG");
        assert_eq!(type_badge("noext", "application/octet-stream"), ("FILE".into(), QUIET));
        assert_eq!(type_badge("a.verylongext", "application/x").0, "FILE");
        assert_eq!(type_badge("budget.xlsx", "application/vnd").1, 0x43b581);
    }

    #[test]
    fn only_messages_with_content_ids_get_a_parts_source() {
        let mut m = WireMessage {
            id: flint_core::MessageId::new(1),
            account_id: "a".into(),
            gmail_id: Some("g".into()),
            thread_id: None,
            thread_key: "t".into(),
            message_id_hdr: None,
            in_reply_to: None,
            references: vec![],
            from: Default::default(),
            to: vec![],
            cc: vec![],
            bcc: vec![],
            reply_to: None,
            subject: String::new(),
            date_ms: 0,
            snippet: String::new(),
            body_text: String::new(),
            body_html: None,
            folder: flint_core::Folder::Inbox,
            seen: true,
            flagged: false,
            answered: false,
            category: flint_core::Category::People,
            important: false,
            state: flint_core::MessageState::Synced,
            send_after_ms: None,
            send_error: None,
            attachments: vec![Attachment { filename: "a.pdf".into(), ..Default::default() }],
            downloaded: flint_core::Downloaded::ALL,
        };
        assert!(MessageParts::of(&m).is_none());
        m.attachments.push(Attachment { content_id: Some("x".into()), inline: true, ..Default::default() });
        assert_eq!(MessageParts::of(&m).unwrap().attachments.len(), 2);
        m.gmail_id = None;
        assert!(MessageParts::of(&m).is_none());
    }
}
