//! Markify's own updates: "Update ready" at the top right of the window once
//! a newer build is there, and the restart into it. When to look and what to
//! say is `crates/kiln-app-updates`; docs/updates.md at Kiln's root has the
//! whole.
//!
//! What is put back if a newer build doesn't come up ([`DATA_PATHS`]): the
//! library, what was searched and which folders are open, Spotify's name for
//! Liked Songs, the volume, and the name chosen for this Mac's speaker. Left
//! out:
//! - Spotify's sign-ins (`credentials.json`, Soloist's `data` and `paired`):
//!   one that was renewed since would be undone, and the owner signed out;
//! - Soloist's program, the Connect controller's id, the `signing-out` marker
//!   and the caches: nothing a build changes the shape of, or fetched again.

use crate::app::MarkifyApp;
use crate::mirror::Mirror;
use gpui_kit::*;
use hearth::theme::*;
use hearth::zoom::px;
use kiln_app_updates::{AppUpdates, UpdateNotice, Updater};
use markify_core::session::support_dir;
use std::path::{Path, PathBuf};

/// In Markify's data folder: see the top of this file
pub const DATA_PATHS: &[&str] = &["library.sqlite3", "recent-searches.json", "open-folders.json", "liked-songs-alias", "volume", "speaker-name", "local-files-folder"];

pub fn data_paths() -> Vec<PathBuf> {
    DATA_PATHS.iter().map(|path| support_dir().join(path)).collect()
}

/// For a build just installed: if it can't open the library, it ends here and
/// leaves that as it is, and the build before it comes back.
pub fn end_unless_library_opens() {
    if !library_opens(&crate::mirror::library_path()) {
        std::process::exit(1);
    }
}

/// Whether this build can open the library, or there is none yet
fn library_opens(library: &Path) -> bool {
    if !library.exists() {
        return true;
    }
    let opened = markify_library::Library::open(library);
    if let Err(err) = &opened {
        log::error!("this build can't open the library: {err}");
    }
    opened.is_ok()
}

/// Markify's updates, for as long as `window` is there. If the library
/// couldn't be opened (no `mirror`), Markify does without it and reads Spotify
/// directly.
pub fn start(updater: Option<Updater>, mirror: Option<&Mirror>, window: &mut Window, cx: &mut App) -> Entity<AppUpdates> {
    // (There is none either while nobody is signed in: then it is tried here)
    let library_opens = updater.is_none() || mirror.is_some() || library_opens(&crate::mirror::library_path());
    let updates = AppUpdates::new(updater, cx);
    updates.update(cx, |updates, cx| {
        if library_opens {
            updates.report_data_open(cx);
        } else {
            updates.report_data_unreadable(cx);
        }
        updates.watch_window(window, cx);
    });
    updates
}

impl MarkifyApp {
    /// Show what they find, from now on
    pub fn follow_updates(updates: &Entity<AppUpdates>, cx: &mut Context<Self>) {
        cx.observe(updates, |this, updates, cx| {
            if let Some(notice) = updates.update(cx, |updates, _| updates.take_notice()) {
                this.tell_of_update(notice, cx);
            }
            cx.notify();
        })
        .detach();
    }

    fn tell_of_update(&mut self, notice: UpdateNotice, cx: &mut Context<Self>) {
        self.show_toast(notice.text("Markify"), false, cx);
    }

    /// Over the band the window is dragged by, across from back and forward
    pub fn render_update_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.updates.read(cx).is_ready() {
            return None;
        }
        let pill = div()
            .id("update")
            .h(px(24.))
            .px(px(11.))
            .flex()
            .items_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(c(ACCENT))
            .bg(ca(ACCENT, 0.13))
            .hover(|s| s.bg(ca(ACCENT, 0.2)).text_color(c(ACCENT_HOVER)))
            .on_click(cx.listener(|this, _, _, cx| this.restart_into_update(cx)))
            .child("Update ready");
        // On solid ground: the page scrolls under it, and over an album's colour it would melt away
        let ground = div().rounded_full().bg(c(BG)).occlude().child(pill);
        // (Pressing it doesn't drag the window)
        let ground = ground.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(div().absolute().top(px(12.)).right(px(16.)).child(ground).into_any_element())
    }

    /// Quit as ever, and open again as the newer build. Not in the middle of
    /// a sign-out.
    pub fn restart_into_update(&mut self, cx: &mut Context<Self>) {
        if self.sign_out.is_some() || !self.updates.read(cx).is_ready() {
            return;
        }
        match self.updates.read(cx).restart_into_update() {
            Ok(()) => cx.quit(),
            Err(notice) => self.tell_of_update(notice, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::library_opens;

    #[test]
    fn a_library_opens_when_it_is_one_or_not_there_yet() {
        let folder = std::env::temp_dir().join(format!("markify-updates-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let library = folder.join("library.sqlite3");
        assert!(library_opens(&library) && !library.exists());
        drop(markify_library::Library::open(&library).unwrap());
        assert!(library_opens(&library));
        std::fs::write(&library, "Z".repeat(8192)).unwrap();
        assert!(!library_opens(&library));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
