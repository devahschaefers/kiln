//! "New playlist", "Edit details" and "Delete playlist": one small panel
//! over the window. ↩ does it, esc closes it, tab goes between the fields.

use crate::app::*;
use crate::interact::*;
use crate::playlist_edits::NewCover;
use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::artwork;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use kiln_ui::{ModalPanel, Scrim};
use markify_core::source::PlaylistEdit;
use markify_core::Track;
use std::path::PathBuf;
use std::rc::Rc;

/// The cover's side in "Edit details"
const COVER: f32 = 128.;
/// The dialog's width, with a cover and without
const WIDE: f32 = 500.;
const NARROW: f32 = 400.;

enum Asks {
    /// A new one, with these songs in it
    New(Vec<Track>),
    Edit(String),
    Delete { uri: String, name: String },
}

/// A text field on a ground of its own (Settings has one too)
pub struct Field {
    input: Entity<InputState>,
    caret: Entity<hearth::caret::Caret>,
    /// What it held before anything was typed (one line, whatever Spotify has)
    was: String,
    _sub: Subscription,
}

impl Field {
    pub fn new(placeholder: impl Into<SharedString>, value: &str, window: &mut Window, cx: &mut Context<MarkifyApp>) -> Field {
        let placeholder = placeholder.into();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
        let caret = hearth::caret::Caret::new(&input, cx);
        // The button follows what's typed, the frame the focus
        let sub = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        let was = input.read(cx).value().to_string();
        Field { input, caret, was, _sub: sub }
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    pub fn was(&self) -> &str {
        &self.was
    }

    /// Hold `value` from here on
    pub fn fill(&mut self, value: &str, window: &mut Window, cx: &mut App) {
        self.type_over(value, window, cx);
        self.was = value.to_string();
    }

    pub fn type_over(&self, text: &str, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
    }

    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn render(&self, id: &'static str, window: &Window, cx: &mut Context<MarkifyApp>) -> AnyElement {
        let input = self.input.clone();
        div()
            .id(id)
            .flex()
            .items_center()
            .h(px(BUTTON))
            .px(px(10.))
            .rounded(px(7.))
            .bg(c(HOVER))
            .border_1()
            .border_color(c(if self.focused(window, cx) { STACK } else { HOVER }))
            .text_size(px(14.))
            .text_color(c(INK))
            .cursor_text()
            .on_click(cx.listener(move |_, _, window, cx| input.update(cx, |s, cx| s.focus(window, cx))))
            .child(div().flex_1().min_w_0().child(Input::new(&self.input)).child(self.caret.clone()))
            .into_any_element()
    }
}

pub struct PlaylistDialog {
    asks: Asks,
    /// The name and the description
    fields: Option<[Field; 2]>,
    cover: Option<NewCover>,
    problem: Option<&'static str>,
}

impl PlaylistDialog {
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.fields.iter().flatten().any(|f| f.focused(window, cx))
    }
}

impl MarkifyApp {
    /// What the owner can do to one of their own playlists, for its menus
    pub fn manage_entries(&self, uri: &str) -> Vec<MenuEntry> {
        if uri == markify_core::local_files::LOCAL_FILES {
            return self.local_files_entries();
        }
        if !self.shown_playlist(uri).is_some_and(|p| p.owned) {
            return Vec::new();
        }
        let (edit, delete) = (uri.to_string(), uri.to_string());
        vec![
            MenuEntry::Item("Edit details".into(), None, Rc::new(move |this, w, cx| this.edit_playlist_dialog(&edit, w, cx))),
            MenuEntry::Item("Delete playlist".into(), None, Rc::new(move |this, w, cx| this.delete_playlist_dialog(&delete, w, cx))),
        ]
    }

    fn open_playlist_dialog(&mut self, asks: Asks, fields: Option<[Field; 2]>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlays(window, cx);
        match &fields {
            Some([name, _]) => name.focus(window, cx),
            None => window.focus(&self.focus, cx),
        }
        self.playlist_dialog = Some(PlaylistDialog { asks, fields, cover: None, problem: None });
        cx.notify();
    }

    /// Ask for a new playlist's name; `songs` go into it
    pub fn new_playlist_dialog(&mut self, songs: Vec<Track>, window: &mut Window, cx: &mut Context<Self>) {
        // Signed out there's no library to make one in
        if self.signed_out().is_some() {
            return;
        }
        let fields = [Field::new("Name", "", window, cx), Field::new("Description", "", window, cx)];
        self.open_playlist_dialog(Asks::New(songs), Some(fields), window, cx);
    }

    pub fn edit_playlist_dialog(&mut self, uri: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.shown_playlist(uri).filter(|p| p.owned).cloned() else { return };
        let fields = [Field::new("Name", &p.name, window, cx), Field::new("Description", &p.description, window, cx)];
        self.open_playlist_dialog(Asks::Edit(p.uri), Some(fields), window, cx);
    }

    pub fn delete_playlist_dialog(&mut self, uri: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.shown_playlist(uri).filter(|p| p.owned) else { return };
        let asks = Asks::Delete { uri: p.uri.clone(), name: p.name.clone() };
        self.open_playlist_dialog(asks, None, window, cx);
    }

    pub fn close_playlist_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.playlist_dialog.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Tab: the other field
    pub fn next_dialog_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some([name, description]) = self.playlist_dialog.as_ref().and_then(|d| d.fields.as_ref()) else { return };
        let to = if name.focused(window, cx) { description } else { name };
        to.input.clone().update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        cx.notify();
    }

    /// ↩ in the dialog, unless it's still held from what opened it
    pub fn playlist_dialog_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.playlist_dialog.is_none() || ev.keystroke.key != "enter" || ev.keystroke.modifiers.modified() {
            return;
        }
        cx.stop_propagation();
        if !self.held_keys.repeats(ev) {
            self.accept_playlist_dialog(window, cx);
        }
    }

    /// ↩ or the dialog's button
    pub fn accept_playlist_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let texts = |fields: &Option<[Field; 2]>| fields.as_ref().map(|f| f.each_ref().map(|f| f.text(cx)));
        let Some(dialog) = &self.playlist_dialog else { return };
        if texts(&dialog.fields).is_some_and(|[name, _]| name.is_empty()) {
            return;
        }
        let Some(PlaylistDialog { asks, fields, cover, .. }) = self.playlist_dialog.take() else { return };
        window.focus(&self.focus, cx);
        cx.notify();
        match (asks, fields) {
            (Asks::New(songs), Some([name, description])) => {
                let (name, description) = (name.text(cx), description.text(cx));
                self.create_playlist(name, description, songs, cx)
            }
            (Asks::Edit(uri), Some(fields)) => {
                // A field left alone changes nothing: it may not show all
                // of what Spotify has (a description in several lines)
                let [name, description] = fields.map(|f| Some(f.text(cx)).filter(|t| *t != f.was.trim()));
                self.edit_playlist(&uri, PlaylistEdit { name, description }, cx);
                if let Some(cover) = cover {
                    self.set_playlist_cover(&uri, cover, cx);
                }
            }
            (Asks::Delete { uri, .. }, _) => self.delete_playlist(&uri, cx),
            _ => {}
        }
    }

    /// Choose a picture for the cover, with the system's file dialog
    fn choose_cover(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose".into()) });
        self.push_task(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| this.read_cover(path, cx)).ok();
        }));
    }

    /// The picture at `path` into the open dialog
    pub fn read_cover(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(PlaylistDialog { asks: Asks::Edit(uri), .. }) = &self.playlist_dialog else { return };
        let uri = uri.clone();
        let read = cx.background_executor().spawn(async move { NewCover::read(&path) });
        self.push_task(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                match read {
                    Ok(cover) => {
                        this.hold_cover(&cover);
                        if let Some(d) = this.playlist_dialog.as_mut().filter(|d| matches!(&d.asks, Asks::Edit(u) if *u == uri)) {
                            (d.cover, d.problem) = (Some(cover), None);
                        }
                    }
                    Err(e) => {
                        log::warn!("cover: {e:#}");
                        if let Some(d) = &mut this.playlist_dialog {
                            d.problem = Some("Couldn't read that picture");
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The dialog, at a zoom that keeps it inside the window (as ⌘K's is)
    pub fn render_playlist_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let zoom = hearth::zoom::toward(hearth::zoom::chosen(), f32::from(self.viewport.width) / (WIDE + 2. * 24.));
        hearth::zoom::scoped(zoom, || self.render_playlist_dialog_at(window, cx))
    }

    fn render_playlist_dialog_at(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.playlist_dialog.as_ref()?;
        let (title, verb) = match &dialog.asks {
            Asks::New(_) => ("New playlist".to_string(), "Create"),
            Asks::Edit(_) => ("Edit details".to_string(), "Save"),
            Asks::Delete { name, .. } => (format!("Delete “{name}”?"), "Delete"),
        };
        let deletes = matches!(dialog.asks, Asks::Delete { .. });
        let ready = dialog.fields.as_ref().is_none_or(|[name, _]| !name.text(cx).is_empty());
        let fields = dialog.fields.as_ref().map(|[name, description]| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(name.render("playlist-name", window, cx))
                .child(description.render("playlist-description", window, cx))
        });
        let problem = dialog.problem;
        let art = match &dialog.asks {
            Asks::Edit(uri) => Some(match &dialog.cover {
                Some(cover) => cover.art.clone(),
                None => self.shown_playlist(uri).map(|p| p.art.clone()).unwrap_or_default(),
            }),
            _ => None,
        };
        let cover = art.map(|art| {
            let (image, color) = self.cover(&art, COVER, cx);
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id("playlist-cover")
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.8))
                        .on_click(cx.listener(|this, _, _, cx| this.choose_cover(cx)))
                        .child(artwork(image, color, COVER)),
                )
                .child(text_action("playlist-cover-change", "Change cover", false, Box::new(cx.listener(|this, _, _, cx| this.choose_cover(cx)))))
        });
        let accept = primary_button("playlist-accept", verb, ready, Box::new(cx.listener(|this, _, window, cx| this.accept_playlist_dialog(window, cx))));
        let panel = ModalPanel::new()
            .w(px(if cover.is_some() { WIDE } else { NARROW }))
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).line_clamp(2).child(title))
            .when(fields.is_some(), |d| d.child(div().flex().gap(px(20.)).children(cover).children(fields)))
            .children(problem.map(|p| div().text_size(px(13.)).text_color(c(DANGER)).child(p)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(outline_button("playlist-cancel", "Cancel", Box::new(cx.listener(|this, _, window, cx| this.close_playlist_dialog(window, cx)))))
                    .child(if deletes { accept.bg(c(DANGER)).hover(|s| s.bg(c(DANGER)).opacity(0.9)) } else { accept }),
            );
        Some(
            Scrim::new("playlist-backdrop")
                .flex()
                .justify_center()
                .pt(px(160.))
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_playlist_dialog(window, cx)))
                .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(panel))
                .into_any_element(),
        )
    }
}
