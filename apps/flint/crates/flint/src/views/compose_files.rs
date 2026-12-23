//! Files in the composer: the Attach button (⌘⇧A) opens the file picker,
//! files dropped anywhere on the composer attach too, each shows as a chip
//! with its size and an ✕, and Send waits while the files are over the
//! account's limit (18 MB of files on Gmail, 14 MB on iCloud: their 25 and
//! 20 MB limits are on the message as sent, files base64-encoded).
//!
//! A reopened draft brings its files back; one made elsewhere (Gmail on the
//! web) has its files downloaded so they go out again with it.

use crate::app::*;
use crate::attachments::{middle_truncate, type_badge};
use crate::theme::*;
use crate::zoom::px;
use flint_core::attachments::{format_size, normalize_cid, referenced_cids};
use flint_core::{outgoing, MessageId, OutgoingFile, WireMessage};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::path::PathBuf;

/// Total bytes of `files`
pub fn total_size(files: &[OutgoingFile]) -> u64 {
    files.iter().map(|f| f.size).sum()
}

/// "25 MB" for a limit in bytes
fn limit_text(limit: u64) -> String {
    format!("{} MB", limit / (1024 * 1024))
}

impl FlintApp {
    /// The most file bytes the composer's account may send
    pub fn composer_file_limit(&self) -> u64 {
        let provider = self
            .composer
            .as_ref()
            .and_then(|c| self.account(&c.account_id))
            .map(|a| a.provider)
            .unwrap_or_default();
        outgoing::limit_for(provider)
    }

    /// Whether the composer's files fit its account's limit
    pub fn composer_files_fit(&self) -> bool {
        self.composer.as_ref().is_none_or(|c| total_size(&c.files) <= self.composer_file_limit())
    }

    /// Send waits for the files to fit, and for a reopened draft's files to
    /// be here (a send without them would drop them)
    pub fn composer_can_send_files(&self) -> bool {
        self.composer_files_fit() && self.composer.as_ref().is_none_or(|c| !c.files_loading && c.files_failed == 0)
    }

    /// Every attached file can still be read (moved, deleted, a drive gone:
    /// the message would go without it). If not, a toast names it.
    pub fn composer_files_readable(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(comp) = &self.composer else { return true };
        let gone: Vec<String> = comp.files.iter().filter(|f| std::fs::File::open(&f.path).is_err()).map(|f| f.filename.clone()).collect();
        if gone.is_empty() {
            return true;
        }
        let what = outgoing::name_files(&gone);
        let it = if gone.len() == 1 { "it" } else { "them" };
        self.show_toast(format!("Can't read {what}: remove {it} or attach {it} again"), None, cx);
        false
    }

    /// Add files from disk (the picker or a drop); folders and unreadable
    /// paths are skipped with a toast, a file already attached isn't added twice
    pub fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(comp) = self.composer.as_mut() else { return };
        let mut skipped = Vec::new();
        for path in paths {
            match outgoing::describe(&path) {
                Some(file) if comp.files.iter().any(|f| f.path == file.path) => {}
                Some(file) => comp.files.push(file),
                None => skipped.push(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            }
        }
        if let Some(first) = skipped.first() {
            let text = if skipped.len() == 1 {
                format!("Couldn't attach “{first}”: only files can be attached")
            } else {
                format!("Couldn't attach {} items: only files can be attached", skipped.len())
            };
            self.show_toast(text, None, cx);
        }
        cx.notify();
    }

    pub fn remove_composer_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(comp) = self.composer.as_mut() {
            if ix < comp.files.len() {
                comp.files.remove(ix);
            }
        }
        cx.notify();
    }

    /// The system file picker; what is chosen is attached
    pub fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_none() {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                this.update(cx, |this, cx| this.attach_paths(paths, cx)).ok();
            }
        })
        .detach();
    }

    pub fn on_attach_files(&mut self, _: &AttachFiles, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_none() {
            cx.propagate();
            return;
        }
        self.pick_files(window, cx);
    }

    /// A reopened draft's files: Flint's own copies (read at once, so a
    /// quick close can't save the draft without them), or, for a draft made
    /// elsewhere with files, those files downloaded. Send and closing wait
    /// for them (see `composer_save_draft`).
    pub fn load_draft_files(&mut self, draft: &WireMessage, cx: &mut Context<Self>) {
        let own = match self.engine.outgoing_files(draft.id) {
            Ok(own) => own,
            Err(e) => {
                log::warn!("[compose] draft files: {e:#}");
                None
            }
        };
        if let Some(own) = own {
            self.put_opened_files(own);
        } else if draft.gmail_id.is_some() && !draft.attachments.is_empty() {
            self.load_files_of(draft.id, draft.attachments.len(), cx);
        }
    }

    /// Bring over the files of message `id` (`count` of them, as far as is
    /// known), downloading what isn't here yet
    pub fn load_files_of(&mut self, id: MessageId, count: usize, cx: &mut Context<Self>) {
        let Some(comp) = self.composer.as_mut() else { return };
        comp.files_from = Some(id);
        comp.files_loading = true;
        comp.files_failed = 0;
        self.bg(
            cx,
            move |engine| engine.message_files(id),
            move |this, result, cx| {
                if let Err(e) = &result {
                    log::warn!("[compose] files of message {id}: {e:#}");
                }
                // Closed meanwhile, or another load of the same files came first
                let Some(comp) = this.composer.as_mut().filter(|c| c.files_loading && c.files_from == Some(id)) else { return };
                comp.files_loading = false;
                match result {
                    Ok(files) => this.put_opened_files(files),
                    Err(_) => comp.files_failed = count.max(1),
                }
                cx.notify();
            },
        );
    }

    /// The files a draft or a forward opens with, before any the user has
    /// attached meanwhile. An image the quoted original doesn't show in place
    /// goes along as an ordinary file rather than being lost.
    fn put_opened_files(&mut self, mut files: Vec<OutgoingFile>) {
        let Some(comp) = self.composer.as_mut() else { return };
        let shown = comp.quote.get().map(|q| referenced_cids(&q.html)).unwrap_or_default();
        for f in &mut files {
            f.content_id = f.content_id.take().filter(|c| shown.contains(&normalize_cid(c)));
        }
        comp.files_as_opened = files.clone();
        comp.files.splice(0..0, files);
    }

    /// Try the files again after a failed download
    fn retry_files(&mut self, cx: &mut Context<Self>) {
        let Some((id, count)) = self.composer.as_ref().and_then(|c| Some((c.files_from?, c.files_failed))) else { return };
        self.load_files_of(id, count, cx);
        cx.notify();
    }

    /// Go on without the files that couldn't be downloaded
    fn leave_files_out(&mut self, cx: &mut Context<Self>) {
        if let Some(comp) = self.composer.as_mut() {
            comp.files_failed = 0;
        }
        cx.notify();
    }

    /// The composer's file chips (and the over-limit line), or nothing
    pub fn render_composer_files(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let comp = self.composer.as_ref()?;
        // Images shown in the quoted text aren't listed as files
        let listed = comp.files.iter().enumerate().filter(|(_, f)| f.content_id.is_none());
        let any = listed.clone().next().is_some();
        if !any && !comp.files_loading && comp.files_failed == 0 {
            return None;
        }
        let limit = self.composer_file_limit();
        let total = total_size(&comp.files);
        let mut row = div().id("compose-files").flex().flex_wrap().gap(px(8.)).max_h(px(132.)).overflow_y_scroll().restrict_scroll_to_axis();
        for (i, f) in listed {
            let (badge, color) = type_badge(&f.filename, &f.mime_type);
            row = row.child(
                div()
                    .id(("compose-file", i))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .max_w(px(280.))
                    .min_w_0()
                    .pl(px(7.))
                    .pr(px(6.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(LINE_STRONG))
                    .bg(c(ROW))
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
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .line_height(px(17.))
                                    .text_color(c(STRONG))
                                    .child(middle_truncate(&f.filename, 30)),
                            )
                            .child(div().text_size(px(11.5)).line_height(px(15.)).text_color(c(META)).child(format_size(f.size))),
                    )
                    .child(
                        div()
                            .id(("compose-file-remove", i))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(c(QUIET))
                            .hover(|s| s.bg(c(HOVER_STRONG)).text_color(c(INK)))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_composer_file(i, cx)))
                            .child("✕"),
                    ),
            );
        }
        let over = total > limit;
        Some(
            div()
                .flex_shrink_0()
                .border_t_1()
                .border_color(c(LINE_STRONG))
                .px(px(16.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(any, |d| d.child(row))
                .when(comp.files_loading, |d| {
                    d.child(div().text_size(px(12.5)).text_color(c(META)).child("Downloading the attachments…"))
                })
                .when(comp.files_failed > 0, |d| {
                    let n = comp.files_failed;
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(12.5))
                            .child(div().text_color(c(DANGER)).child(if n == 1 {
                                "Couldn't download the attachment; saving leaves it out".to_string()
                            } else {
                                format!("Couldn't download the {n} attachments; saving leaves them out")
                            }))
                            .child(
                                div()
                                    .id("compose-files-retry")
                                    .cursor_pointer()
                                    .text_color(c(ACCENT))
                                    .hover(|s| s.underline())
                                    .on_click(cx.listener(|this, _, _, cx| this.retry_files(cx)))
                                    .child("Try again"),
                            )
                            .child(
                                div()
                                    .id("compose-files-skip")
                                    .cursor_pointer()
                                    .text_color(c(MUTED))
                                    .hover(|s| s.underline())
                                    .on_click(cx.listener(|this, _, _, cx| this.leave_files_out(cx)))
                                    .child(if n == 1 { "Leave it out" } else { "Leave them out" }),
                            ),
                    )
                })
                .when(over, |d| {
                    d.child(div().text_size(px(12.5)).text_color(c(DANGER)).child(format!(
                        "{} attached; this account sends up to {}",
                        format_size(total),
                        limit_text(limit)
                    )))
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{limit_text, total_size};
    use flint_core::OutgoingFile;

    #[test]
    fn sizes_add_up_and_limits_read_in_megabytes() {
        let f = |size| OutgoingFile { size, ..Default::default() };
        assert_eq!(total_size(&[f(3), f(4)]), 7);
        assert_eq!(total_size(&[]), 0);
        assert_eq!(limit_text(flint_core::outgoing::limit_for(flint_core::Provider::Gmail)), "18 MB");
        assert_eq!(limit_text(flint_core::outgoing::limit_for(flint_core::Provider::Imap)), "14 MB");
    }
}
