//! Saving edits (docs/EDITING.md §5): ⌘S in place, ⇧⌘S as a new file, and Save / Don't Save /
//! Cancel before edits would be lost. A worker writes the document to a hidden file beside the
//! target and reads it back; only then does it take the target's name, in one rename.

use crate::app::FolioApp;
use crate::theme;
use folio_core::save::{self, Blocked, Concern, Now};
use folio_engine::markup::{SaveError, Saved};
use gpui_kit::*;
use kiln_ui::{px as zpx, Button, ButtonVariant, ModalPanel, Scrim};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What was asked for when edits stood in the way (done once they're saved or let go)
#[derive(Clone, Debug)]
pub enum Then {
    /// Close this tab
    Close(u64),
    /// Folio quits (closing the window does too), every tab's edits asked about
    Quit,
    /// The same, and it's opened again as the newer build that is ready (`updates.rs`)
    RestartIntoUpdate,
}

/// A question about saving, over the window
pub enum Ask {
    /// The document has edits: Save / Don't Save / Cancel before `Then`
    Unsaved(Then),
    /// The file changed on disk since it was opened (how): Save Anyway / Cancel / Save As…
    Changed(Now, Option<Then>),
    /// Saving in place would break something (another name for the file, its owner): Save
    /// Anyway / Cancel / Save As…
    Concern(Concern, Option<Then>),
    /// Save As's answer had no extension, and with `.pdf` added it names a file that's there:
    /// Replace / Cancel
    Replace(PathBuf, Option<Then>),
}

/// A save under way
pub struct Saving {
    /// The save's id; None while the version shown is still being copied out for it
    pub id: Option<u64>,
    pub since: Instant,
    pub target: PathBuf,
    pub temp: PathBuf,
    /// A new file (Save As): the document is that file from now on
    pub as_new: bool,
    pub then: Option<Then>,
    /// The edits it writes (their undo step when it started): what's marked saved when it's
    /// done, so edits made meanwhile stay unsaved
    pub generation: Option<u64>,
    /// The document's own name (what it's read from, which may no longer be there)
    pub doc_name: String,
    /// A private copy of the version shown, read instead of the document's file when that has
    /// gone or been replaced (removed when the save ends)
    pub private: Option<PathBuf>,
}

/// A save that takes longer than this is said to be under way
const SLOW: Duration = Duration::from_millis(500);

fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(|| "the document".into(), |n| n.to_string_lossy().into_owned())
}

/// Where a file is once every link is followed, even one that's not there yet
pub fn real_path(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| match (p.parent().and_then(|d| std::fs::canonicalize(d).ok()), p.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => p.to_path_buf(),
    })
}

const FORBIDDEN: &str = "This document's permissions don't allow changes, so its edits can't be saved.";

impl FolioApp {
    /// Whether there's anything a save would write (the box being typed in counts)
    pub fn has_edits(&self, cx: &App) -> bool {
        self.doc.markup.dirty() || self.doc.markup.editing.as_ref().is_some_and(|e| !e.input.read(cx).value().trim().is_empty())
            || self.doc.markup.note.as_ref().is_some_and(|n| n.changed(cx))
    }

    /// What the title says after the document's name: a save that takes a while, else edits not
    /// saved yet
    pub fn save_state(&self, cx: &App) -> Option<&'static str> {
        if self.doc.markup.saving.as_ref().is_some_and(|s| s.since.elapsed() >= SLOW) {
            return Some("Saving\u{2026}");
        }
        self.has_edits(cx).then_some("Edited")
    }

    /// Whether any tab has something quitting would lose (edits, or a save under way)
    pub fn unsettled(&self, cx: &App) -> bool {
        self.has_edits(cx) || self.docs().any(|d| d.unsettled())
    }

    /// Do `then`, first asking Save / Don't Save / Cancel about each document with edits
    pub fn guard(&mut self, then: Then, cx: &mut Context<Self>) {
        self.let_go.clear();
        self.carry_on(then, cx);
    }

    /// Go on with `then`: a question on the way to it has been answered
    fn carry_on(&mut self, then: Then, cx: &mut Context<Self>) {
        // The front one first: it's what the reader is looking at
        let asked: Vec<u64> = match then {
            Then::Close(id) => vec![id],
            Then::Quit | Then::RestartIntoUpdate => std::iter::once(self.doc.id).chain(self.docs().map(|d| d.id).filter(|id| *id != self.doc.id)).collect(),
        };
        for id in asked {
            let front = id == self.doc.id;
            let Some(d) = self.docs().find(|d| d.id == id) else { continue };
            let gone = self.let_go.iter().any(|(i, g)| *i == id && *g == d.markup.edits.generation());
            let edits = if front { self.has_edits(cx) } else { d.markup.dirty() };
            if d.markup.saving.is_some() {
                // A save is under way: what follows waits for it
                self.show_tab(id, cx);
                if let Some(s) = self.doc.markup.saving.as_mut() {
                    s.then = Some(then);
                }
                return;
            }
            if edits && !gone {
                self.show_tab(id, cx);
                self.commit_text(cx);
                self.commit_note(cx);
                self.doc.markup.ask = Some(Ask::Unsaved(then));
                cx.notify();
                return;
            }
        }
        self.run_then(then, cx);
    }

    /// What waited for a save goes on
    pub fn run_after(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.later.menus) {
            self.refresh_menus(cx);
        }
        if let Some(then) = self.after.take() {
            self.carry_on(then, cx);
        }
    }

    fn run_then(&mut self, then: Then, cx: &mut Context<Self>) {
        match then {
            Then::Close(id) => self.close_tab_now(id, cx),
            Then::Quit | Then::RestartIntoUpdate => {
                // (Only now is there nothing left that could keep Folio from quitting)
                if matches!(then, Then::RestartIntoUpdate) && !self.hand_over_to_updater(cx) {
                    return;
                }
                // Asked and answered: the system's own quit (macOS) lets this one through
                kiln_ui::quit::allow();
                self.engine.shutdown();
                cx.quit();
            }
        }
    }

    /// File ▸ Save (⌘S): the edits into the file itself
    pub fn save(&mut self, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        self.commit_note(cx);
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return };
        if self.doc.markup.saving.is_some() {
            return;
        }
        if !self.doc.markup.dirty() {
            if let Some(t) = then {
                self.carry_on(t, cx);
            }
            return;
        }
        if !v.editable {
            self.tell(FORBIDDEN, cx);
            return;
        }
        let path = v.path.clone();
        match self.doc.markup.source.as_ref().map_or(Now::Same, |s| s.now(&path)) {
            Now::Same => self.save_in_place(then, window, cx),
            Now::Gone => {
                self.tell(format!("\u{201c}{}\u{201d} was moved or deleted. Save As\u{2026} keeps your edits in a new file.", name_of(&path)), cx);
                self.save_as(then, window, cx);
            }
            now => {
                self.doc.markup.ask = Some(Ask::Changed(now, then));
                cx.notify();
            }
        }
    }

    /// Save over the document's own file, first asking if that would break something
    fn save_in_place(&mut self, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.doc.viewer.as_ref().map(|v| v.path.clone()) else { return };
        // (A file that can't be written is said to be so first: save_over)
        let writable = save::check_writable(&path, &save::temp_path(&path)).is_ok();
        match save::concern(&path).filter(|_| writable) {
            Some(c) => {
                self.doc.markup.ask = Some(Ask::Concern(c, then));
                cx.notify();
            }
            None => self.save_over(path, then, window, cx),
        }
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
                        Blocked::Protected => format!("\u{201c}{name}\u{201d} is protected from being replaced, so Folio can't save over it. Choose where to save a copy with your edits."),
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
        self.commit_note(cx);
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return };
        if self.doc.markup.saving.is_some() {
            return;
        }
        if !v.editable {
            self.tell(FORBIDDEN, cx);
            return;
        }
        let from = v.path.clone();
        let dir = from.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = from.file_stem().map_or("Document".into(), |s| s.to_string_lossy().into_owned());
        // (GPUI's chooser takes no file types, so it can't add ".pdf" or ask about the file
        // that would name: save_to does both)
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{stem} edited.pdf")));
        let tab = self.doc.id;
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
            this.update(cx, |this, cx| this.in_doc(tab, |this| this.save_to(to, then, cx))).ok();
        })
        .detach();
    }

    /// Save as the new file `to` (Save As's answer, or a script's)
    pub fn save_to(&mut self, to: PathBuf, then: Option<Then>, cx: &mut Context<Self>) {
        if to.extension().is_none() {
            // The chooser asked about the name typed, not this one: ask about it here
            let to = to.with_extension("pdf");
            if std::fs::symlink_metadata(&to).is_ok() {
                self.doc.markup.ask = Some(Ask::Replace(to, then));
                cx.notify();
                return;
            }
            return self.save_to_now(to, then, cx);
        }
        self.save_to_now(to, then, cx);
    }

    /// Save as `to`, replacing what's there (asked about already)
    fn save_to_now(&mut self, to: PathBuf, then: Option<Then>, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_ref() else { return };
        let src = std::fs::canonicalize(&v.path).unwrap_or_else(|_| v.path.clone());
        if std::fs::canonicalize(&to).ok().as_ref() == Some(&src) {
            // Saving as itself is Save, into the file itself: a link chosen that leads to it
            // stays a link
            let temp = save::temp_path(&src);
            return match save::check_writable(&src, &temp) {
                Ok(()) => self.start_save(src, temp, false, then, cx),
                Err(_) => self.tell(format!("\u{201c}{}\u{201d} can't be written. Choose another place.", name_of(&to)), cx),
            };
        }
        // Two tabs can't be the same file
        let real = real_path(&to);
        if self.tab_where(|d| d.id != self.doc.id && d.has_file(&real)).is_some() {
            self.tell(format!("\u{201c}{}\u{201d} is open in another tab. Close it first, or choose another name.", name_of(&to)), cx);
            return;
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
        if self.doc.markup.saving.is_some() {
            // (Asked for in a file chooser that was open when this save began)
            self.doc.markup.save_next.push_back((target, then));
            return;
        }
        let Some(v) = self.doc.viewer.as_ref() else { return };
        let path = v.path.clone();
        if self.doc.markup.edits.touched().any(|page| !self.doc.markup.edits.editable(page)) {
            self.tell("A changed page contains edits Folio cannot read. Nothing was saved.", cx);
            return;
        }
        let generation = self.doc.markup.edits.generation();
        let pages: Vec<(u32, folio_engine::markup::PageMarks)> =
            self.doc.markup.edits.touched().collect::<Vec<_>>().into_iter().map(|p| (p, self.doc.markup.edits.marks(p, v.page_pt(p as usize)))).collect();
        // What a save that never finished left beside the file goes now (in the background:
        // a big folder takes a moment to list)
        let t = target.clone();
        std::thread::spawn(move || save::sweep(&t));
        let doc_name = name_of(&path);
        // The version shown is read: the document's file while it's still that, else the copy
        // the handle held since it was opened reads (a file written in place has only the
        // version on disk: the question before the save said so)
        // Replay every touched page against the same annotation indices, including after
        // undo. The current target handle is still used for external-change detection.
        let base = self.doc.markup.annotation_base.as_ref();
        let copy = match base.or(self.doc.markup.source.as_ref()) {
            Some(s) if base.is_some() || matches!(s.now(&path), Now::Replaced | Now::Gone) => match s.try_clone() {
                Ok(c) => Some(c),
                Err(e) => {
                    self.tell(format!("Folio couldn't read \u{201c}{doc_name}\u{201d} again to save it ({e}). Nothing was changed."), cx);
                    return;
                }
            },
            _ => None,
        };
        self.doc.markup.saving = Some(Saving { id: None, since: Instant::now(), target, temp, as_new, then, generation, doc_name, private: None });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW + Duration::from_millis(10)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        let Some(copy) = copy else {
            return self.send_save(Ok(path), pages, cx);
        };
        let job = cx.background_executor().spawn(async move { copy.copy_out() });
        let tab = self.doc.id;
        cx.spawn(async move |this, cx| {
            let r = job.await;
            let private = r.as_ref().ok().cloned();
            let sent = this.update(cx, |this, cx| {
                this.in_doc(tab, |this| {
                    if let Some(s) = this.doc.markup.saving.as_mut() {
                        s.private = r.as_ref().ok().cloned();
                    }
                    this.send_save(r, pages, cx);
                })
            });
            // (Closed meanwhile: nothing reads the copy)
            if let (Ok(None) | Err(_), Some(p)) = (sent, private) {
                let _ = std::fs::remove_file(p);
            }
        })
        .detach();
    }

    /// Hand the save started to a worker: `src` is what it reads
    fn send_save(&mut self, src: std::io::Result<PathBuf>, pages: Vec<(u32, folio_engine::markup::PageMarks)>, cx: &mut Context<Self>) {
        let Some(s) = self.doc.markup.saving.as_ref() else { return };
        let (temp, doc_name) = (s.temp.clone(), s.doc_name.clone());
        let failed = match src {
            Err(e) => format!("Folio couldn't read \u{201c}{doc_name}\u{201d} again to save it ({e}). Nothing was changed."),
            Ok(src) => match self.engine.save(src, temp, self.doc.password.clone(), pages) {
                Some(id) => {
                    if let Some(s) = self.doc.markup.saving.as_mut() {
                        s.id = Some(id);
                    }
                    cx.spawn(async move |this, cx| loop {
                        cx.background_executor().timer(SLOW).await;
                        let on = this.update(cx, |this, cx| {
                            let on = this.engine.save_tick(id);
                            if this.saves_answered(cx) {
                                this.run_after(cx);
                                cx.notify();
                            }
                            on
                        });
                        if !matches!(on, Ok(true)) {
                            return;
                        }
                    })
                    .detach();
                    cx.notify();
                    return;
                }
                None => "Folio couldn't save just now: its PDF reader isn't running. Try again in a moment.".into(),
            },
        };
        if let Some(s) = self.doc.markup.saving.take() {
            if let Some(p) = s.private {
                let _ = std::fs::remove_file(p);
            }
        }
        self.tell(failed, cx);
        self.next_save(cx);
        cx.notify();
    }

    /// Start the save that waited for the last one
    fn next_save(&mut self, cx: &mut Context<Self>) {
        let Some((to, then)) = self.doc.markup.save_next.pop_front() else { return };
        // What waited for the last save waits for this one too
        let then = then.or(self.after.take());
        let here = self.doc.viewer.as_ref().is_some_and(|v| real_path(&v.path) == real_path(&to));
        if here && !self.doc.markup.dirty() {
            // (All of it was just saved there)
            self.after = then;
            return self.next_save(cx);
        }
        self.save_to_now(to, then, cx);
    }

    /// Take the answers to the saves that are over, each to its tab; whether there were any
    pub fn saves_answered(&mut self, cx: &mut Context<Self>) -> bool {
        let mut any = false;
        while let Some((id, result)) = self.engine.answer() {
            any = true;
            if let Some(tab) = self.tab_where(|d| d.markup.saving.as_ref().is_some_and(|s| s.id == Some(id))) {
                self.in_doc(tab, |this| this.on_saved(id, result, cx));
            }
        }
        any
    }

    /// A worker finished writing
    pub fn on_saved(&mut self, id: u64, result: Result<Saved, (SaveError, String)>, cx: &mut Context<Self>) {
        let Some(s) = self.doc.markup.saving.take_if(|s| s.id == Some(id)) else { return };
        if let Some(p) = s.private.as_ref() {
            let _ = std::fs::remove_file(p);
        }
        let name = name_of(&s.target);
        let done = result.map_err(|(e, why)| {
            log::warn!("save of {} failed: {e:?}: {why}", s.target.display());
            match e {
                SaveError::Forbidden => FORBIDDEN.to_string(),
                SaveError::Protected => format!("Folio can't save these edits and keep \u{201c}{}\u{201d} protected with its password, so it saved nothing.", s.doc_name),
                SaveError::Signed => format!("\u{201c}{}\u{201d} is digitally signed and damaged. Saving these edits would break its signature, so Folio saved nothing.", s.doc_name),
                // What's read is the document (maybe no longer where it was), not the target
                SaveError::Open => format!("Folio couldn't read \u{201c}{}\u{201d} again to save it. Nothing was changed.", s.doc_name),
                SaveError::Write => format!("Folio couldn't write \u{201c}{name}\u{201d} ({why}). Nothing was changed."),
                SaveError::Verify => format!("The saved copy of \u{201c}{name}\u{201d} didn't read back correctly, so Folio kept the original as it was."),
                SaveError::Other => format!("Folio couldn't save \u{201c}{name}\u{201d}: {why}. Nothing was changed."),
            }
        });
        // Asked again, now it's about to be replaced: two tabs can't be the same file
        let real = real_path(&s.target);
        let taken = s.as_new && self.tab_where(|d| d.id != self.doc.id && d.has_file(&real)).is_some();
        let done = done.and_then(|saved| if taken { Err(format!("\u{201c}{name}\u{201d} was opened in another tab meanwhile, so Folio didn't replace it. Close it first, or choose another name.")) } else { Ok(saved) });
        let done = done.and_then(|saved| {
            save::commit(&s.temp, &s.target, saved.bytes).map(|()| saved).map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    // (A lock or ACL put on it since the save was checked)
                    format!("\u{201c}{name}\u{201d} is protected from being replaced, so Folio couldn't save over it. Use Save As\u{2026} to keep your edits in a new file. The original is as it was.")
                } else {
                    format!("Folio couldn't put the saved \u{201c}{name}\u{201d} in place: {e}. The original is as it was.")
                }
            })
        });
        match done {
            Ok(saved) => {
                log::info!("saved {} ({} bytes, {})", s.target.display(), saved.bytes, if saved.incremental { "incremental" } else { "whole" });
                // What was written, not what's there now: edits made while it was written
                // (an undo included) are still to save
                self.doc.markup.edits.mark_saved_at(s.generation);
                // The start screen's picture of the first page shows its edits from now on
                if self.doc.markup.edits.is_touched(0) {
                    self.doc.thumb_saved = false;
                }
                // The document is what was just written (the version shown, with the edits)
                if self.doc.markup.annotation_base.is_none() && self.doc.markup.edits.needs_annotation_base() {
                    self.doc.markup.annotation_base = self.doc.markup.source.take();
                }
                self.doc.markup.source = save::Source::open(&s.target).ok();
                if s.as_new {
                    let target = std::fs::canonicalize(&s.target).unwrap_or(s.target.clone());
                    if let Some(v) = self.doc.viewer.as_mut() {
                        v.path = target.clone();
                        v.title = name_of(&target).into();
                    }
                    self.save_place();
                    self.remember_open();
                }
                if let Some((doc, path)) = self.doc.viewer.as_ref().map(|v| (v.doc, v.path.clone())) {
                    self.engine.moved(doc, &path);
                }
                self.drop_private();
                // (The Window menu's names; not from here: another tab may be standing in)
                self.later.menus = true;
                self.notice("Saved", cx);
                // (Edits made while it was written ask again before they'd be lost)
                self.after = s.then.or(self.after.take());
            }
            Err(msg) => {
                let _ = std::fs::remove_file(&s.temp);
                self.tell(msg, cx);
            }
        }
        self.next_save(cx);
        cx.notify();
    }

    /// The saving question's answers (its buttons', and scripts' `answer:` step): cancel, save,
    /// dontsave, anyway, saveas, replace
    pub fn answer(&mut self, which: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.doc.markup.ask.take() else { return };
        match (ask, which) {
            (_, "cancel") => {}
            (Ask::Unsaved(then), "save") => self.save(Some(then), window, cx),
            (Ask::Unsaved(then), "dontsave") => {
                self.let_go.push((self.doc.id, self.doc.markup.edits.generation()));
                self.carry_on(then, cx);
            }
            // Whatever is there now is replaced by the version shown, with the edits
            (Ask::Changed(_, then), "anyway") => self.save_in_place(then, window, cx),
            (Ask::Concern(_, then), "anyway") => {
                if let Some(p) = self.doc.viewer.as_ref().map(|v| v.path.clone()) {
                    self.save_over(p, then, window, cx);
                }
            }
            (Ask::Changed(_, then) | Ask::Concern(_, then), "saveas") => self.save_as(then, window, cx),
            (Ask::Replace(to, then), "replace") => self.save_to_now(to, then, cx),
            (ask, _) => self.doc.markup.ask = Some(ask),
        }
        cx.notify();
    }

    /// The question asked, for scripts
    pub fn ask_name(&self) -> &'static str {
        match &self.doc.markup.ask {
            Some(Ask::Unsaved(_)) => "unsaved",
            Some(Ask::Changed(Now::ChangedInPlace, _)) => "changed-in-place",
            Some(Ask::Changed(..)) => "changed",
            Some(Ask::Concern(Concern::Links(_), _)) => "links",
            Some(Ask::Concern(Concern::Owner, _)) => "owner",
            Some(Ask::Replace(..)) => "replace",
            None => "",
        }
    }

    /// The question about saving, if one is asked
    pub fn ask_sheet_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = self.doc.markup.ask.as_ref()?;
        let name = self.doc.viewer.as_ref().map_or_else(String::new, |v| name_of(&v.path));
        let button = |id: &'static str, label: &'static str, primary: bool, which: &'static str, cx: &mut Context<Self>| {
            Button::new(id, label)
                .variant(if primary { ButtonVariant::Primary } else { ButtonVariant::Secondary })
                .on_click(cx.listener(move |this, _, window, cx| this.answer(which, window, cx)))
                .into_any_element()
        };
        let gap = || div().flex_1().into_any_element();
        // Save Anyway / Cancel / Save As…: the questions before saving in place
        let in_place = |cx: &mut Context<Self>| {
            vec![
                button("ask-anyway", "Save Anyway", false, "anyway", cx),
                gap(),
                button("ask-cancel", "Cancel", false, "cancel", cx),
                button("ask-save-as", "Save As\u{2026}", true, "saveas", cx),
            ]
        };
        let (title, body, buttons): (String, String, Vec<AnyElement>) = match ask {
            Ask::Unsaved(_) => (
                format!("Save your edits to \u{201c}{name}\u{201d}?"),
                "If you don't save, your edits will be lost.".into(),
                vec![
                    button("ask-dont", "Don't Save", false, "dontsave", cx),
                    gap(),
                    button("ask-cancel", "Cancel", false, "cancel", cx),
                    button("ask-save", "Save", true, "save", cx),
                ],
            ),
            Ask::Changed(Now::ChangedInPlace, _) => (
                format!("\u{201c}{name}\u{201d} changed on disk"),
                "Another app changed the file since Folio opened it, so the version shown here is no longer on disk. Save Anyway adds your edits to the file as it is now; if its pages changed, they may not land where you put them. Save As\u{2026} writes the same into a new file and leaves this one as the other app left it.".into(),
                in_place(cx),
            ),
            Ask::Changed(..) => (
                format!("\u{201c}{name}\u{201d} changed on disk"),
                "Another app saved a new version of the file since Folio opened it. Save Anyway replaces that version with the one shown here and your edits. Save As\u{2026} keeps both.".into(),
                in_place(cx),
            ),
            Ask::Concern(Concern::Links(n), _) => (
                format!("\u{201c}{name}\u{201d} has other names"),
                format!(
                    "The file is hard-linked: it has {} other name{}. Saving puts a new file in its place, so {} keep the old version, without your edits. Save As\u{2026} writes a separate copy instead.",
                    n - 1,
                    if *n == 2 { "" } else { "s" },
                    if *n == 2 { "that name would" } else { "those names would" }
                ),
                in_place(cx),
            ),
            Ask::Concern(Concern::Owner, _) => (
                format!("\u{201c}{name}\u{201d} belongs to someone else"),
                "Saving puts a new file in its place, and the new file will be yours, not its owner's. Save As\u{2026} writes a copy of your own instead.".into(),
                in_place(cx),
            ),
            Ask::Replace(to, _) => (
                format!("\u{201c}{}\u{201d} already exists", name_of(to)),
                "Folio adds \u{201c}.pdf\u{201d} to the name you chose, and a file of that name is already there. Replacing it overwrites what's in it.".into(),
                vec![gap(), button("ask-cancel", "Cancel", false, "cancel", cx), button("ask-replace", "Replace", true, "replace", cx)],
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
