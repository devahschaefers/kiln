//! The step language of `<APP>_OPEN`: comma-separated steps, each `name` or
//! `name:arg`, run in order.
//!
//! The runner ([`crate::runner`]) handles these itself, the same in every app:
//!
//! - `wait:<ms>`: pause (500 ms when `<ms>` isn't a number).
//! - `quit`: quit the app (the steps after it don't run).
//! - `scrollbench[:<pt per frame>]`: scroll the app's page down and back,
//!   timing each frame (see [`crate::frame_stats::scroll_bench`]; 40 pt by default).
//! - `mouse:<x>x<y>` / `click:<x>x<y>`: move the pointer to, or click at, that
//!   point of the window (in points), through GPUI's real mouse dispatch.
//! - `pointer:<x>/<y>`: the pointer rests there (in points) and the window redraws.
//! - `keys:<keystrokes>`: space-separated keystrokes (`cmd-= down enter`)
//!   through the real key dispatcher.
//! - `zoom:<factor>`: set the interface zoom (`kiln_ui::zoom::set_zoom`, snapped
//!   to a ⌘ +/− step; 100% when `<factor>` isn't a number) and redraw.
//!
//! Every other step goes to the app ([`crate::DevApp::dev_step`]) as a [`Step`].

/// The steps of an `<APP>_OPEN` value: split on commas, trimmed, empty ones dropped
pub fn split(steps: &str) -> Vec<String> {
    steps.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// One app step: `name` or `name:arg` (split at the first colon)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step<'a> {
    /// The whole step, as written
    pub text: &'a str,
    pub name: &'a str,
    /// What follows the first colon ("" without one)
    pub arg: &'a str,
}

impl<'a> Step<'a> {
    pub fn parse(text: &'a str) -> Self {
        let (name, arg) = text.split_once(':').unwrap_or((text, ""));
        Step { text, name, arg }
    }

    /// The argument as an index or count, 0 when it isn't one (`album:<n>`)
    pub fn n(&self) -> usize {
        self.arg.parse().unwrap_or(0)
    }
}

/// What one step does
#[derive(Clone, Debug, PartialEq)]
pub enum Action<'a> {
    /// `wait:<ms>`
    Wait(u64),
    /// `scrollbench[:<pt per frame>]`
    ScrollBench(f32),
    /// `quit`
    Quit,
    /// `mouse:<x>x<y>` (`click: false`) or `click:<x>x<y>`; `at` is `None`
    /// when `arg` isn't `<x>x<y>` (the runner logs it and moves on)
    Mouse { at: Option<(f32, f32)>, click: bool, arg: &'a str },
    /// `pointer:<x>/<y>` (a missing or bad number is 0)
    Pointer(f32, f32),
    /// `keys:<keystrokes>`, split on whitespace (each parsed when dispatched)
    Keys(Vec<&'a str>),
    /// `zoom:<factor>`: the interface zoom, snapped to a step (a bad number is 1)
    Zoom(f32),
    /// Anything else: the app's
    App(Step<'a>),
}

/// The default pace of `scrollbench`: a brisk trackpad flick at 60 Hz
pub const SCROLL_BENCH_STEP: f32 = 40.;

/// What `text` (one trimmed step) asks for
pub fn action(text: &str) -> Action<'_> {
    if let Some(ms) = text.strip_prefix("wait:") {
        return Action::Wait(ms.parse().unwrap_or(500));
    }
    if let Some(arg) = text.strip_prefix("scrollbench") {
        return Action::ScrollBench(arg.trim_start_matches(':').parse().unwrap_or(SCROLL_BENCH_STEP));
    }
    if text == "quit" {
        return Action::Quit;
    }
    let step = Step::parse(text);
    match step.name {
        "mouse" | "click" => {
            let at = step.arg.split_once('x').and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
            Action::Mouse { at, click: step.name == "click", arg: step.arg }
        }
        "pointer" => {
            let (x, y) = step.arg.split_once('/').unwrap_or(("0", "0"));
            Action::Pointer(x.parse().unwrap_or(0.), y.parse().unwrap_or(0.))
        }
        "keys" => Action::Keys(step.arg.split_whitespace().collect()),
        "zoom" => Action::Zoom(step.arg.parse().unwrap_or(1.0)),
        _ => Action::App(step),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_split_on_commas_trimmed_without_empties() {
        assert_eq!(split(" album:0, play ,,pause,"), ["album:0", "play", "pause"]);
        assert_eq!(split("keys:cmd-= cmd-=,album:0"), ["keys:cmd-= cmd-=", "album:0"]);
        assert!(split(" , ").is_empty());
    }

    #[test]
    fn a_step_splits_at_its_first_colon() {
        assert_eq!(Step::parse("album:3"), Step { text: "album:3", name: "album", arg: "3" });
        assert_eq!(Step::parse("home").arg, "");
        let s = Step::parse("toast:Saved: yes");
        assert_eq!((s.name, s.arg), ("toast", "Saved: yes"));
        assert_eq!(Step::parse("album:3").n(), 3);
        assert_eq!(Step::parse("select:2-5").n(), 0);
    }

    #[test]
    fn the_runners_own_steps() {
        assert_eq!(action("wait:600"), Action::Wait(600));
        assert_eq!(action("wait:soon"), Action::Wait(500));
        assert_eq!(action("quit"), Action::Quit);
        assert_eq!(action("scrollbench"), Action::ScrollBench(40.));
        assert_eq!(action("scrollbench:12.5"), Action::ScrollBench(12.5));
        assert_eq!(action("scrollbench:fast"), Action::ScrollBench(40.));
        assert_eq!(action("mouse:1000x481"), Action::Mouse { at: Some((1000., 481.)), click: false, arg: "1000x481" });
        assert_eq!(action("click: 806 x 782"), Action::Mouse { at: Some((806., 782.)), click: true, arg: " 806 x 782" });
        assert_eq!(action("mouse:12,4"), Action::Mouse { at: None, click: false, arg: "12,4" });
        assert_eq!(action("pointer:10/20.5"), Action::Pointer(10., 20.5));
        assert_eq!(action("pointer:10"), Action::Pointer(0., 0.));
        assert_eq!(action("keys:cmd-= cmd-=  down"), Action::Keys(vec!["cmd-=", "cmd-=", "down"]));
        assert_eq!(action("zoom:1.5"), Action::Zoom(1.5));
        assert_eq!(action("zoom:2"), Action::Zoom(2.));
        assert_eq!(action("zoom:big"), Action::Zoom(1.));
        assert_eq!(action("zoom"), Action::Zoom(1.), "not an app step");
    }

    #[test]
    fn everything_else_is_the_apps() {
        for s in ["album:0", "menu:0", "search:tide", "palette", "library:albums", "recents:seed", "wait", "quit:now", "mousey:1x2"] {
            assert_eq!(action(s), Action::App(Step::parse(s)), "{s}");
        }
    }
}
