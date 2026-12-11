//! Files in the composer: the Attach button (⌘⇧A) opens the file picker,
//! files dropped anywhere on the composer attach too, each shows as a chip
//! with its size and an ✕, and Send waits while the files are over the
//! account's limit (25 MB on Gmail, 20 MB on iCloud).
//!
//! A reopened draft brings its files back; one made elsewhere (Gmail on the
//! web) has its files downloaded so they go out again with it.

use crate::app::*;
use crate::attachments::{middle_truncate, type_badge};
use crate::theme::*;
use crate::zoom::px;
use flint_core::attachments::format_size;
use flint_core::{outgoing, OutgoingFile, WireMessage};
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

    /// A reopened draft's files: Flint's own copies, or, for a draft that
    /// came from the server with files, those files downloaded
    pub fn load_draft_files(&mut self, draft: &WireMessage, cx: &mut Context<Self>) {
        let id = draft.id;
        let hdr = draft.message_id_hdr.clone();
        let remote: Vec<_> = match &draft.gmail_id {
            Some(g) => draft.file_attachments().map(|a| (draft.account_id.clone(), g.clone(), a.clone())).collect(),
            None => Vec::new(),
        };
        self.bg(
            cx,
            move |engine| {
                let own = engine.outgoing_files(id)?;
                if !own.is_empty() || remote.is_empty() {
                    return Ok::<_, anyhow::Error>(own);
                }
                remote
                    .iter()
                    .map(|(account, gmail_id, att)| {
                        let path = engine.download_attachment(account, gmail_id, att)?;
                        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(att.size);
                        Ok(OutgoingFile { filename: att.display_name(), mime_type: att.mime_type.clone(), size, path })
                    })
                    .collect()
            },
            move |this, result, cx| {
                let Some(comp) = this.composer.as_mut() else { return };
                // Still the same draft?
                if comp.draft.as_ref().map(|d| &d.message_id_hdr) != Some(&hdr) {
                    return;
                }
                match result {
                    Ok(files) => {
                        // Files the user attached meanwhile stay, after the draft's own
                        let added = std::mem::take(&mut comp.files);
                        comp.files = files;
                        comp.files.extend(added);
                    }
                    Err(e) => {
                        log::warn!("[compose] draft files: {e:#}");
                        this.show_toast("Couldn't load this draft's attachments", None, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    /// The composer's file chips (and the over-limit line), or nothing
    pub fn render_composer_files(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let comp = self.composer.as_ref()?;
        if comp.files.is_empty() {
            return None;
        }
        let limit = self.composer_file_limit();
        let total = total_size(&comp.files);
        let mut row = div().id("compose-files").flex().flex_wrap().gap(px(8.)).max_h(px(132.)).overflow_y_scroll().restrict_scroll_to_axis();
        for (i, f) in comp.files.iter().enumerate() {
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
                .child(row)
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
        assert_eq!(limit_text(flint_core::outgoing::GMAIL_LIMIT), "25 MB");
        assert_eq!(limit_text(flint_core::outgoing::IMAP_LIMIT), "20 MB");
    }
}
