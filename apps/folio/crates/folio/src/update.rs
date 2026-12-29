//! Folio's updates: a quiet "Update ready" in the title bar once a newer build has been
//! downloaded and checked, and a restart into it with the same documents open. When to look and
//! what to say is `crates/kiln-app-updates`; finding, downloading and exchanging builds is
//! `crates/kiln-update` (docs/updates.md at Kiln's root).

use crate::app::FolioApp;
use crate::handoff::{hex, unhex};
use crate::theme::{self, alpha};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_app_updates::{AppUpdates, UpdateNotice, Updater};
use kiln_ui::{px as zpx, Button, ButtonVariant};
use std::path::{Path, PathBuf};

/// The pill, and its short form where the title needs the room (points)
pub const PILL_W: f32 = 94.;
pub const PILL_SHORT_W: f32 = 24.;

/// What is put back if a newer build doesn't come up. Left out: the lock and the socket, which are
/// the running Folio's; `documents-to-reopen`, which outlives a build that doesn't start; and the
/// sealed secrets (Linux with no keyring), as an older ChatGPT sign-in put back would undo one
/// renewed since.
pub const DATA_PATHS: &[&str] = &["folio.sqlite", "window"];

/// Those in Folio's data folder, or the store this run was given (`FOLIO_STORE`)
pub fn data_paths() -> Vec<PathBuf> {
    vec![crate::app::store_path(), crate::place::window_file()]
}

impl FolioApp {
    /// Show what the updater finds, from now on
    pub fn follow_updates(&mut self, updater: Option<Updater>, window: &mut Window, cx: &mut Context<Self>) {
        let updates = AppUpdates::new(updater, cx);
        updates.update(cx, |updates, cx| updates.watch_window(window, cx));
        cx.observe(&updates, |this, updates, cx| {
            if updates.read(cx).is_up() {
                forget_documents();
            }
            if let Some(notice) = updates.update(cx, |updates, _| updates.take_notice()) {
                this.tell_of_update(notice, cx);
            }
            cx.notify();
        })
        .detach();
        self.updates = Some(updates);
    }

    fn tell_of_update(&mut self, notice: UpdateNotice, cx: &mut Context<Self>) {
        self.tell(notice.text("Folio"), cx);
    }

    /// The pill: quit as ever, asking about unsaved edits, and open again as the newer build
    pub fn restart_into_update(&mut self, cx: &mut Context<Self>) {
        if self.update_is_ready(cx) {
            self.guard(crate::saving::Then::RestartIntoUpdate, cx);
        }
    }

    fn update_is_ready(&self, cx: &App) -> bool {
        self.updates.as_ref().is_some_and(|updates| updates.read(cx).is_ready())
    }

    /// Folio is about to quit for an update: leave it to the updater, with the documents to
    /// open again. False if it can't be, and Folio stays.
    pub fn hand_over_to_updater(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(updates) = self.updates.clone() else { return false };
        let open: Vec<PathBuf> = self.docs().filter_map(|doc| doc.path().map(Path::to_path_buf)).collect();
        // (Of the tabs, not all may have a file: the front one's place among those that do)
        let front = self.docs().take(self.at).filter(|doc| doc.path().is_some()).count();
        if let Err(err) = remember_documents(&open, front) {
            log::warn!("updates: the open documents can't be written down, so they won't be opened again: {err}");
        }
        let Err(notice) = updates.read(cx).restart_into_update() else { return true };
        forget_documents();
        self.tell_of_update(notice, cx);
        false
    }

    /// "Update ready", or a round button of the same meaning if `short`; nothing when there is
    /// no update
    pub fn update_pill(&self, short: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.update_is_ready(cx) {
            self.update_pill_bounds.set(None);
            return None;
        }
        let painted = self.update_pill_bounds.clone();
        let label = "Update ready";
        let pill = if short { Button::bare("update").icon("icons/folio/update.svg").icon_size(15.).icon_color(theme::accent()) } else { Button::new("update", label) };
        Some(
            pill.variant(ButtonVariant::Ghost)
                .relative()
                .flex_none()
                .w(zpx(if short { PILL_SHORT_W } else { PILL_W }))
                .h(zpx(if short { PILL_SHORT_W } else { 22. }))
                .p_0()
                .justify_center()
                .rounded_full()
                .text_size(zpx(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::accent())
                .bg(theme::selected_bg())
                .hover(|s| s.bg(alpha(theme::accent(), 0.24)))
                .active(|s| s.bg(alpha(theme::accent(), 0.32)))
                .tab_index(0)
                .focus_visible(|s| s.shadow(theme::focus_ring().to_vec()))
                .when(short, |b| b.tooltip(kiln_ui::tooltip(label)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| this.restart_into_update(cx)))
                .child(canvas(move |bounds, _, _| painted.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
                .into_any_element(),
        )
    }

    /// The state as a JSON line (dev steps)
    pub fn update_line(&self, cx: &App) -> String {
        let (up, ready) = self.updates.as_ref().map_or((false, false), |updates| (updates.read(cx).is_up(), updates.read(cx).is_ready()));
        let pill = self.update_pill_bounds.get().map_or("null".into(), |b| {
            format!("[{:.1},{:.1},{:.1},{:.1}]", f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))
        });
        let build = crate::build_info().build.map_or("null".to_string(), |build| build.to_string());
        format!("{{\"kind\":\"update\",\"build\":{build},\"up\":{up},\"ready\":{ready},\"pill\":{pill}}}")
    }
}

// --- the documents to open again ----------------------------------------------------------------

fn documents_file() -> PathBuf {
    crate::DIRS.data_dir().join("documents-to-reopen")
}

/// Documents by their tabs, and which was in front. Kept until a Folio is up, so that they are
/// opened again by the old build too, if the new one doesn't start.
fn remember_documents(paths: &[PathBuf], front: usize) -> std::io::Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    kiln_core::fs::write_atomic(&documents_file(), encode(paths, front).as_bytes())
}

/// What the last Folio had open when it quit for an update (nothing, nearly always)
pub fn documents_to_reopen() -> Option<(Vec<PathBuf>, usize)> {
    decode(&std::fs::read_to_string(documents_file()).ok()?)
}

fn forget_documents() {
    let _ = std::fs::remove_file(documents_file());
}

/// The front one's place, then a line for each path, its bytes in hex (a name needn't be UTF-8,
/// nor on one line)
fn encode(paths: &[PathBuf], front: usize) -> String {
    use std::os::unix::ffi::OsStrExt;
    let lines: String = paths.iter().map(|path| hex(path.as_os_str().as_bytes()) + "\n").collect();
    format!("{front}\n{lines}")
}

fn decode(text: &str) -> Option<(Vec<PathBuf>, usize)> {
    use std::os::unix::ffi::OsStringExt;
    let mut lines = text.lines();
    let front: usize = lines.next()?.parse().ok()?;
    let paths = lines.map(|line| Some(std::ffi::OsString::from_vec(unhex(line)?).into())).collect::<Option<Vec<PathBuf>>>()?;
    (front < paths.len()).then_some((paths, front))
}

#[cfg(test)]
mod tests {
    use super::{data_paths, decode, encode, DATA_PATHS};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    #[test]
    fn the_build_names_the_data_folio_uses() {
        if std::env::var_os("FOLIO_STORE").is_none() {
            let named: Vec<_> = DATA_PATHS.iter().map(|path| crate::DIRS.data_dir().join(path)).collect();
            assert_eq!(data_paths(), named);
        }
    }

    #[test]
    fn documents_read_back_and_nonsense_is_ignored() {
        let paths = vec![PathBuf::from("/a b/ü.pdf"), "/x\n.pdf".into(), PathBuf::from(OsStr::from_bytes(b"/caf\xe9.pdf"))];
        assert_eq!(decode(&encode(&paths, 2)), Some((paths, 2)));
        for nonsense in ["", "0\n", "1\n2f61\n", "x\n2f61\n", "0\nzz\n"] {
            assert_eq!(decode(nonsense), None, "{nonsense:?}");
        }
    }
}
