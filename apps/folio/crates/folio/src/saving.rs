//! Saving edits (docs/EDITING.md §5): ⌘S in place, ⇧⌘S as a new file, and Save / Don't Save /
//! Cancel before edits would be lost. A worker writes the document to a hidden file beside the
//! target and reads it back; only then does it take the target's name, in one rename.

use crate::app::FolioApp;
use crate::theme;
use folio_core::save::{self, Blocked};
use folio_engine::markup::{SaveError, Saved};
use gpui_kit::*;
use kiln_ui::{px as zpx, Button, ButtonVariant, ModalPanel, Scrim};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// What was asked for when edits stood in the way (done once they're saved or let go)
#[derive(Clone, Debug)]
pub enum Then {
    Close,
    Open(PathBuf, Instant),
    /// Folio quits (closing the window does too)
    Quit,
}

/// A question about saving, over the window
pub enum Ask {
    /// The document has edits: Save / Don't Save / Cancel before `Then`
    Unsaved(Then),
    /// The file changed on disk since it was opened: Save As… / Save Anyway / Cancel
    Changed(Option<Then>),
}

/// A save under way
pub struct Saving {
    pub id: u64,
    /// The worker writing it (if it dies, the save failed)
    pub worker: usize,
    pub target: PathBuf,
    pub temp: PathBuf,
    /// A new file (Save As): the document is that file from now on
    pub as_new: bool,
    pub then: Option<Then>,
}

fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(|| "the document".into(), |n| n.to_string_lossy().into_owned())
}

impl FolioApp {
    /// Whether there's anything a save would write (the box being typed in counts)
    pub fn has_edits(&self, cx: &App) -> bool {
        self.markup.dirty() || self.markup.editing.as_ref().is_some_and(|e| !e.input.read(cx).value().trim().is_empty())
    }

    /// Do `then`, first asking Save / Don't Save / Cancel if there are edits
    pub fn guard(&mut self, then: Then, cx: &mut Context<Self>) {
        if self.markup.saving.is_some() {
            // A save is under way: what follows waits for it
            if let Some(s) = self.markup.saving.as_mut() {
                s.then = Some(then);
            }
            return;
        }
        if self.has_edits(cx) {
            self.commit_text(cx);
            self.markup.ask = Some(Ask::Unsaved(then));
            cx.notify();
        } else {
            self.run_then(then, cx);
        }
    }

    pub fn run_then(&mut self, then: Then, cx: &mut Context<Self>) {
        match then {
            Then::Close => self.close_document_now(cx),
            Then::Open(p, t0) => self.open_path_now(p, t0, cx),
            Then::Quit => {
                self.engine.shutdown();
                cx.quit();
            }
        }
    }

    /// File ▸ Save (⌘S): the edits into the file itself
    pub fn save(&mut self, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        let Some(v) = self.viewer.as_ref().filter(|v| v.opened) else { return };
        if self.markup.saving.is_some() {
            return;
        }
        if !self.markup.dirty() {
            if let Some(t) = then {
                self.run_then(t, cx);
            }
            return;
        }
        if !v.editable {
            self.tell("This document's permissions don't allow changes, so its edits can't be saved.", cx);
            return;
        }
        let path = v.path.clone();
        if self.markup.mark.is_some() && save::mark(&path).ok() != self.markup.mark {
            if !path.exists() {
                self.tell(format!("\u{201c}{}\u{201d} was moved or deleted. Save As\u{2026} keeps your edits in a new file.", name_of(&path)), cx);
                return self.save_as(then, window, cx);
            }
            self.markup.ask = Some(Ask::Changed(then));
            cx.notify();
            return;
        }
        self.save_over(path, then, window, cx);
    }

    /// Save into `path` (the document's own file), whatever is on disk there now
    pub fn save_over(&mut self, path: PathBuf, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        let temp = save::temp_path(&path);
        match save::check_writable(&path, &temp) {
            Ok(()) => self.start_save(path, temp, false, then, cx),
            Err(b) => {
                let name = name_of(&path);
                self.tell(
                    match b {
                        Blocked::ReadOnly => format!("\u{201c}{name}\u{201d} is read-only, so Folio can't save over it. Choose where to save a copy with your edits."),
                        Blocked::Folder => format!("Folio can't write in the folder \u{201c}{name}\u{201d} is in. Choose where to save a copy with your edits."),
                        Blocked::Missing => format!("\u{201c}{name}\u{201d} was moved or deleted. Choose where to save your edits."),
                    },
                    cx,
                );
                self.save_as(then, window, cx);
            }
        }
    }

    /// File ▸ Save As… (⇧⌘S): the document with its edits as a new file, which it then is
    pub fn save_as(&mut self, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        let Some(v) = self.viewer.as_ref().filter(|v| v.opened) else { return };
        if self.markup.saving.is_some() {
            return;
        }
        if !v.editable {
            self.tell("This document's permissions don't allow changes, so its edits can't be saved.", cx);
            return;
        }
        let from = v.path.clone();
        let dir = from.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = from.file_stem().map_or("Document".into(), |s| s.to_string_lossy().into_owned());
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{stem} edited.pdf")));
        cx.spawn_in(window, async move |this, cx| {
            let to = match rx.await {
                Ok(Ok(Some(to))) => to,
                Ok(Ok(None)) => return,
                r => {
                    log::warn!("no file chooser could open: {:?}", r.ok().and_then(Result::err).map(|e| e.to_string()));
                    this.update(cx, |this, cx| this.tell("No file chooser could open, so nothing was saved.", cx)).ok();
                    return;
                }
            };
            this.update(cx, |this, cx| this.save_to(to, then, cx)).ok();
        })
        .detach();
    }

    /// Save as the new file `to` (Save As's answer, or a script's)
    pub fn save_to(&mut self, to: PathBuf, then: Option<Then>, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_ref() else { return };
        let to = if to.extension().is_none() { to.with_extension("pdf") } else { to };
        let src = std::fs::canonicalize(&v.path).unwrap_or_else(|_| v.path.clone());
        if std::fs::canonicalize(&to).ok().as_ref() == Some(&src) {
            // Saving as itself is Save
            let temp = save::temp_path(&to);
            return match save::check_writable(&to, &temp) {
                Ok(()) => self.start_save(to, temp, false, then, cx),
                Err(_) => self.tell(format!("\u{201c}{}\u{201d} can't be written. Choose another place.", name_of(&to)), cx),
            };
        }
        let temp = save::temp_path(&to);
        // The folder must take a new file; an existing file there is replaced (the chooser
        // asked) once the new one is whole
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(_) => {
                let _ = std::fs::remove_file(&temp);
                self.start_save(to, temp, true, then, cx);
            }
            Err(e) => self.tell(format!("Folio can't save in that folder: {e}."), cx),
        }
    }

    fn start_save(&mut self, target: PathBuf, temp: PathBuf, as_new: bool, then: Option<Then>, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_ref() else { return };
        let src = v.path.clone();
        let pages: Vec<(u32, Vec<folio_engine::markup::Stamp>)> =
            self.markup.edits.touched().collect::<Vec<_>>().into_iter().map(|p| (p, self.markup.edits.stamps(p, v.page_pt(p as usize)))).collect();
        match self.engine.save(src, temp.clone(), pages) {
            Some((id, worker)) => {
                self.markup.saving = Some(Saving { id, worker, target, temp, as_new, then });
                cx.notify();
            }
            None => self.tell("Folio couldn't save just now: its PDF reader isn't running. Try again in a moment.", cx),
        }
    }

    /// A worker finished writing
    pub fn on_saved(&mut self, id: u64, result: Result<Saved, (SaveError, String)>, cx: &mut Context<Self>) {
        let Some(s) = self.markup.saving.take_if(|s| s.id == id) else { return };
        let name = name_of(&s.target);
        let done = result.map_err(|(e, why)| {
            log::warn!("save of {} failed: {e:?}: {why}", s.target.display());
            match e {
                SaveError::Forbidden => "This document's permissions don't allow changes, so its edits can't be saved.".to_string(),
                SaveError::Open => format!("Folio couldn't read \u{201c}{name}\u{201d} again to save it. Nothing was changed."),
                SaveError::Write => format!("Folio couldn't write \u{201c}{name}\u{201d} ({why}). Nothing was changed."),
                SaveError::Verify => format!("The saved copy of \u{201c}{name}\u{201d} didn't read back correctly, so Folio kept the original as it was."),
                SaveError::Other => format!("Folio couldn't save \u{201c}{name}\u{201d}: {why}. Nothing was changed."),
            }
        });
        let done = done.and_then(|saved| {
            save::commit(&s.temp, &s.target).map(|()| saved).map_err(|e| format!("Folio couldn't put the saved \u{201c}{name}\u{201d} in place: {e}. The original is as it was."))
        });
        match done {
            Ok(saved) => {
                log::info!("saved {} ({} bytes, {})", s.target.display(), saved.bytes, if saved.incremental { "incremental" } else { "whole" });
                self.markup.edits.mark_saved();
                // The start screen's picture of the first page shows its edits from now on
                if self.markup.edits.is_touched(0) {
                    self.thumb_saved = false;
                }
                self.markup.mark = save::mark(&s.target).ok();
                if s.as_new {
                    let target = std::fs::canonicalize(&s.target).unwrap_or(s.target.clone());
                    if let Some(v) = self.viewer.as_mut() {
                        v.path = target.clone();
                        v.title = name_of(&target).into();
                    }
                    self.engine.moved(&target);
                    self.save_place();
                    self.remember_open();
                }
                self.notice("Saved", cx);
                if let Some(t) = s.then {
                    self.run_then(t, cx);
                }
            }
            Err(msg) => {
                let _ = std::fs::remove_file(&s.temp);
                self.tell(msg, cx);
            }
        }
        cx.notify();
    }

    /// The question about saving, if one is asked
    pub fn ask_sheet_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = self.markup.ask.as_ref()?;
        let name = self.viewer.as_ref().map_or_else(String::new, |v| name_of(&v.path));
        let (title, body, buttons): (String, &str, Vec<AnyElement>) = match ask {
            Ask::Unsaved(_) => (
                format!("Save your edits to \u{201c}{name}\u{201d}?"),
                "If you don't save, your edits will be lost.",
                vec![
                    Button::new("ask-dont", "Don't Save")
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(Ask::Unsaved(then)) = this.markup.ask.take() {
                                this.run_then(then, cx);
                            }
                        }))
                        .into_any_element(),
                    div().flex_1().into_any_element(),
                    Button::new("ask-cancel", "Cancel")
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.markup.ask = None;
                            cx.notify();
                        }))
                        .into_any_element(),
                    Button::new("ask-save", "Save")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(Ask::Unsaved(then)) = this.markup.ask.take() {
                                this.save(Some(then), window, cx);
                            }
                        }))
                        .into_any_element(),
                ],
            ),
            Ask::Changed(_) => (
                format!("\u{201c}{name}\u{201d} changed on disk"),
                "Another app changed the file since Folio opened it. Saving over it replaces those changes with this document and your edits.",
                vec![
                    Button::new("ask-anyway", "Save Anyway")
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(Ask::Changed(then)) = this.markup.ask.take() {
                                if let Some(p) = this.viewer.as_ref().map(|v| v.path.clone()) {
                                    this.save_over(p, then, window, cx);
                                }
                            }
                        }))
                        .into_any_element(),
                    div().flex_1().into_any_element(),
                    Button::new("ask-cancel", "Cancel")
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.markup.ask = None;
                            cx.notify();
                        }))
                        .into_any_element(),
                    Button::new("ask-save-as", "Save As\u{2026}")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(Ask::Changed(then)) = this.markup.ask.take() {
                                this.save_as(then, window, cx);
                            }
                        }))
                        .into_any_element(),
                ],
            ),
        };
        let panel = ModalPanel::new()
            .w(zpx(420.))
            .rounded(zpx(12.))
            .p(zpx(20.))
            .flex()
            .flex_col()
            .gap(zpx(8.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_size(zpx(15.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child(title))
            .child(div().text_size(zpx(13.)).text_color(theme::ink_muted()).child(body))
            .child(div().mt(zpx(12.)).flex().items_center().gap(zpx(8.)).children(buttons));
        Some(
            Scrim::new("ask-scrim")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(zpx(96.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(panel)
                .into_any_element(),
        )
    }
}
