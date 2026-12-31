//! Settings: a page like any other, opened with ⌘,. So far one setting, the
//! name this Mac has in Spotify's device list
//! (`markify_core::soloist::speaker_name`).
//!
//! What's typed counts once it's saved (↩ or Save). Left unsaved, it's still
//! in the field when the page is opened again.

use crate::app::*;
use crate::session::{Mode, Playback};
use crate::views::playlist_dialog::Field;
use gpui_kit::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use markify_core::player::{Command, Rename, RestartNow};
use markify_core::soloist::{KeptSpeakerName, SpeakerName};

#[cfg(all(test, feature = "screenshots"))]
mod tests;

/// A setting's column, its control's share of it, and the narrowest one that
/// has the control beside the words
const COLUMN: f32 = 720.;
const CONTROL: f32 = 360.;
const BESIDE: f32 = 600.;

pub struct Settings {
    speaker_name: KeptSpeakerName,
    /// Holds the kept name, or what's being typed over it
    name_field: Field,
    /// Why the name couldn't be saved
    problem: Option<String>,
}

impl Settings {
    fn new(speaker_name: KeptSpeakerName, window: &mut Window, cx: &mut Context<MarkifyApp>) -> Settings {
        let default = speaker_name.default_name().to_string();
        let name_field = Field::new(default, speaker_name.name().as_str(), window, cx);
        Settings { speaker_name, name_field, problem: None }
    }

    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.name_field.focused(window, cx)
    }

    /// The name Save would keep, if that's another one than the one kept
    fn unsaved_name(&self, cx: &App) -> Option<SpeakerName> {
        let typed = self.name_field.text(cx);
        (typed != self.name_field.was()).then(|| self.speaker_name.name_for(&typed))
    }
}

impl MarkifyApp {
    /// ⌘, and "Settings…". Pressed again on the page: on to its field.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.settings.as_ref().is_some_and(|s| s.unsaved_name(cx).is_some());
        if !unsaved {
            let speaker_name = self.settings.take().map_or_else(crate::session::kept_speaker_name, |s| s.speaker_name);
            self.settings = Some(Settings::new(speaker_name, window, cx));
        }
        if self.route == Route::Settings && !self.page_covered(cx) {
            if let Some(settings) = &self.settings {
                settings.name_field.focus(window, cx);
            }
        }
        self.navigate(Route::Settings, cx);
        cx.notify();
    }

    /// ↩ in the field, unless it's still held from what opened the page
    pub fn settings_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let typing = self.settings.as_ref().is_some_and(|s| s.typing(window, cx));
        if !typing || ev.keystroke.key != "enter" || ev.keystroke.modifiers.modified() {
            return;
        }
        cx.stop_propagation();
        if !self.held_keys.repeats(ev) {
            self.save_speaker_name(window, cx);
        }
    }

    /// ↩ or Save: keep what's typed
    pub fn save_speaker_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else { return };
        if settings.unsaved_name(cx).is_some() {
            let typed = settings.name_field.text(cx);
            self.keep_speaker_name(&typed, window, cx);
        }
    }

    /// Keep `typed`, show the name it comes to, and tell the speaker, which
    /// takes it at once unless that could cut off a song
    fn keep_speaker_name(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        match settings.speaker_name.choose(typed) {
            Ok(name) => {
                settings.problem = None;
                settings.name_field.fill(name.as_str(), window, cx);
                window.focus(&self.focus, cx);
                self.send(Command::RenameSpeaker { name, even_if_playing: false });
                self.reread_setup(cx);
            }
            Err(e) => {
                log::warn!("can't save the speaker's name: {e}");
                settings.problem = Some(format!("Couldn’t save the name: {e}"));
            }
        }
        cx.notify();
    }

    /// The steps that set playback up say which name to pair
    fn reread_setup(&mut self, cx: &mut Context<Self>) {
        if !matches!((&self.mode, &self.playback), (Mode::Live, Playback::NeedsSetup { .. })) {
            return;
        }
        let read = cx.background_executor().spawn(async { crate::session::live_setup() });
        self.push_task(cx.spawn(async move |this, cx| {
            let playback = read.await;
            this.update(cx, |this, cx| {
                this.playback = playback;
                cx.notify();
            })
            .ok();
        }));
    }

    fn cancel_speaker_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        settings.problem = None;
        let kept = settings.name_field.was().to_string();
        settings.name_field.fill(&kept, window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Whether the name Spotify shows is the kept one, and if not, when it
    /// will be; and the button that doesn't wait
    fn speaker_name_status(&self) -> Option<(String, Option<&'static str>)> {
        let playing_here = self.now.playing && self.now.device.as_ref().is_some_and(|d| d.ours);
        Some(match self.now.rename.as_ref() {
            Some(Rename::UnderWay(_)) => ("Restarting this Mac’s speaker…".into(), None),
            Some(Rename::Waiting { name, restart_now: RestartNow::CutsOffASong }) if playing_here => (
                format!("A song is playing on this Mac, so “{name}” waits until Markify next opens, at the latest."),
                Some("Stop the song and rename now"),
            ),
            Some(Rename::Waiting { name, restart_now: RestartNow::CutsOffASong }) => (
                format!("A song may be about to play on this Mac, so “{name}” waits until Markify next opens, at the latest."),
                Some("Rename now, even if it stops a song"),
            ),
            Some(Rename::Waiting { name, restart_now: RestartNow::CutsNothingOff }) => {
                (format!("“{name}” waits until Markify next opens, at the latest."), Some("Rename now"))
            }
            Some(Rename::Waiting { name, restart_now: RestartNow::IsImpossible }) => {
                (format!("Spotify shows “{name}” once this Mac’s speaker works again."), None)
            }
            None if self.signed_out().is_some() => ("Used once you’re signed in.".into(), None),
            None if matches!(self.playback, Playback::NeedsSetup { .. }) => ("Used once playback is set up.".into(), None),
            None => return None,
        })
    }

    /// "Rename now": the owner says so, song or not
    pub fn rename_speaker_now(&mut self, cx: &mut Context<Self>) {
        if let Some(Rename::Waiting { name, .. }) = self.now.rename.clone() {
            self.send(Command::RenameSpeaker { name, even_if_playing: true });
            cx.notify();
        }
    }

    pub fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let title = self.page_title_row("Settings");
        let mut content = vec![title];
        if let Some(control) = self.speaker_name_control(window, cx) {
            let row = self.setting("Name in Spotify", "What Spotify’s device list calls this Mac", control);
            content.push(div().max_w(px(COLUMN)).child(section_label("Playback")).child(row).into_any_element());
        }
        self.page_frame("page-settings", content, vec![], vec![], None)
    }

    /// One setting: its words, and its control beside them, or under them on
    /// a narrow page
    fn setting(&self, label: &'static str, detail: &'static str, control: Div) -> Div {
        let beside = self.content_width() >= BESIDE;
        let words = div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(div().text_size(px(14.)).line_height(px(20.)).text_color(c(INK)).child(label))
            .child(div().text_size(px(13.)).line_height(px(19.)).text_color(c(QUIET)).child(detail));
        let row = div().py(px(10.)).flex();
        if beside {
            row.items_start().gap(px(24.)).child(words.flex_1().min_w_0().pt(px(4.))).child(control.flex_none().w(px(CONTROL)))
        } else {
            row.flex_col().gap(px(10.)).child(words).child(control.w_full().max_w(px(CONTROL)))
        }
    }

    fn speaker_name_control(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let settings = self.settings.as_ref()?;
        let line = |text: String| div().text_size(px(13.)).line_height(px(19.)).text_color(c(BODY)).child(text);
        let buttons = || div().flex().flex_wrap().items_center().gap(px(8.));
        let mut control = div().flex().flex_col().gap(px(10.)).child(settings.name_field.render("speaker-name", window, cx));
        if let Some(problem) = &settings.problem {
            control = control.child(line(problem.clone()).text_color(c(DANGER)));
        }
        let unsaved = settings.unsaved_name(cx);
        if let Some(name) = &unsaved {
            let typed = settings.name_field.text(cx);
            if typed.is_empty() {
                control = control.child(line(format!("Will be saved as the default, “{name}”.")));
            } else if typed != name.as_str() {
                control = control.child(line(format!("Will be saved as “{name}”.")));
            }
            let save = primary_button("speaker-name-save", "Save", true, Box::new(cx.listener(|this, _, window, cx| this.save_speaker_name(window, cx))));
            let cancel = outline_button("speaker-name-cancel", "Cancel", Box::new(cx.listener(|this, _, window, cx| this.cancel_speaker_name(window, cx))));
            control = control.child(buttons().child(save).child(cancel));
        }
        if let Some((status, now)) = self.speaker_name_status() {
            control = control.child(line(status));
            if let Some(now) = now {
                let rename = outline_button("speaker-rename-now", now, Box::new(cx.listener(|this, _, _, cx| this.rename_speaker_now(cx))));
                control = control.child(buttons().child(rename));
            }
        }
        let default = settings.speaker_name.default_name();
        if unsaved.is_none() && settings.name_field.was() != default.as_str() {
            let reset = text_action("speaker-name-default", "Use default", true, Box::new(cx.listener(|this, _, window, cx| this.keep_speaker_name("", window, cx))));
            let shown = line(format!("Default: “{default}”")).text_color(c(QUIET)).min_w_0();
            control = control.child(div().flex().items_center().gap(px(4.)).child(shown).child(reset.flex_none()));
        }
        Some(control)
    }

    /// Type `text` over the name (dev steps and tests)
    pub fn type_speaker_name(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = &self.settings {
            settings.name_field.type_over(text, window, cx);
        }
    }
}
