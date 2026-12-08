//! The window's root view: the start screen or a document, the toolbar, keys, the open dialog,
//! drag and drop, hand-offs from a second launch, and the render workers' events.

use crate::engine::Engine;
use crate::hud::FramePerf;
use crate::theme::{self, alpha};
use crate::viewer::{PageDraw, Viewer, ZoomMode};
use folio_engine::{Event, OpenError};
use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::{px as zpx, Button, ButtonVariant};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const TOOLBAR_H: f32 = 44.;
const KEY_CONTEXT: &str = "Folio";
/// Logical px per wheel line
const LINE: f64 = 48.;
/// Arrow keys scroll this far
const ARROW: f64 = 64.;

actions!(
    folio,
    [
        Open,
        CloseDocument,
        ZoomIn,
        ZoomOut,
        ActualSize,
        FitWidth,
        FitPage,
        PageDown,
        PageUp,
        LineDown,
        LineUp,
        ScrollLeft,
        ScrollRight,
        NextPage,
        PrevPage,
        FirstPage,
        LastPage,
        GoToPage,
        ToggleHud,
        Dismiss,
        QuitFolio,
    ]
);

/// ⌘ on macOS, Ctrl elsewhere
const MOD: &str = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" };

fn binding<A: Action>(keys: &str, action: A, context: Option<&str>) -> KeyBinding {
    // Bound once at startup; the keymap wants 'static strings
    let keys: &'static str = Box::leak(keys.replace("secondary-", MOD).into_boxed_str());
    KeyBinding::new(keys, action, context)
}

pub fn bind_keys(cx: &mut App) {
    let k = Some(KEY_CONTEXT);
    cx.bind_keys([
        binding("secondary-o", Open, None),
        binding("secondary-w", CloseDocument, k),
        binding("secondary-q", QuitFolio, None),
        binding("secondary-=", ZoomIn, k),
        binding("secondary-+", ZoomIn, k),
        binding("secondary-shift-=", ZoomIn, k),
        binding("secondary--", ZoomOut, k),
        binding("secondary-0", ActualSize, k),
        binding("secondary-8", FitWidth, k),
        binding("secondary-9", FitPage, k),
        binding("space", PageDown, k),
        binding("shift-space", PageUp, k),
        binding("pagedown", PageDown, k),
        binding("pageup", PageUp, k),
        binding("down", LineDown, k),
        binding("up", LineUp, k),
        binding("left", ScrollLeft, k),
        binding("right", ScrollRight, k),
        binding("alt-down", NextPage, k),
        binding("alt-up", PrevPage, k),
        binding("home", FirstPage, k),
        binding("end", LastPage, k),
        binding("secondary-up", FirstPage, k),
        binding("secondary-down", LastPage, k),
        binding("secondary-g", GoToPage, k),
        binding("secondary-alt-g", GoToPage, k),
        binding("f12", ToggleHud, None),
        binding("secondary-alt-shift-p", ToggleHud, None),
        binding("escape", Dismiss, None),
    ]);
}

/// The menu bar (macOS shows it; elsewhere the keys are the same)
pub fn menus() -> Vec<Menu> {
    vec![
        kiln_ui::shell::app_menu("Folio", vec![]),
        Menu::new("File").items(vec![MenuItem::action("Open…", Open), MenuItem::separator(), MenuItem::action("Close", CloseDocument)]),
        Menu::new("View").items(vec![
            MenuItem::action("Actual Size", ActualSize),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::separator(),
            MenuItem::action("Fit Width", FitWidth),
            MenuItem::action("Fit Page", FitPage),
            MenuItem::separator(),
            MenuItem::action("Performance HUD", ToggleHud),
        ]),
        Menu::new("Go").items(vec![
            MenuItem::action("Next Page", NextPage),
            MenuItem::action("Previous Page", PrevPage),
            MenuItem::action("First Page", FirstPage),
            MenuItem::action("Last Page", LastPage),
            MenuItem::separator(),
            MenuItem::action("Go to Page…", GoToPage),
        ]),
    ]
}

/// A file to open and when the request began (the process start, or a hand-off's sender's)
pub struct OpenRequest {
    pub path: PathBuf,
    pub t0: Instant,
}

pub struct FolioApp {
    focus: FocusHandle,
    pub engine: Engine,
    pub viewer: Option<Viewer>,
    pub perf: Rc<RefCell<FramePerf>>,
    pub hud: bool,
    goto: Option<(Entity<InputState>, Subscription)>,
    /// Dragging the scrollbar's thumb: where in the thumb it was grabbed
    thumb_drag: Option<f64>,
    hover_bar: bool,
    drop_hover: bool,
    /// The scrollbar and zoom pill show until these
    bar_until: Option<Instant>,
    zoom_pill_until: Option<Instant>,
    hide_timer: Option<Task<()>>,
    /// Pumps the viewer when its plan can change with no input or worker event (a fling or zoom
    /// gesture settling, a stuck worker, a retry): see `Viewer::next_wake`
    wake: Option<(Instant, Task<()>)>,
    pub dev: crate::dev::Dev,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

/// Dark chrome when the system is dark (FOLIO_APPEARANCE=light|dark overrides it); re-installs
/// the theme when that changes. True if it changed.
fn follow_appearance(window: &Window, cx: &mut App) -> bool {
    let dark = match kiln_core::env::value("FOLIO_APPEARANCE").as_deref() {
        Some("dark") => true,
        Some("light") => false,
        _ => matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    if dark == theme::is_dark() {
        return false;
    }
    theme::set_dark(dark);
    kiln_ui::install(theme::kiln_theme(), cx);
    true
}

impl FolioApp {
    pub fn new(
        engine: Engine,
        events: UnboundedReceiver<Event>,
        handoffs: UnboundedReceiver<OpenRequest>,
        first: Option<(OpenRequest, folio_engine::DocId, Option<crate::viewer::FirstGuess>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::trace(format_args!("root view"));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        follow_appearance(window, cx);
        let subs = vec![cx.observe_window_appearance(window, |_, window, cx| {
            if follow_appearance(window, cx) {
                cx.notify();
            }
        })];
        let mut tasks = Vec::new();
        // What the workers have already said (the first file was opened while the window was
        // being made) goes into the first frame
        let mut events = events;
        let mut early = Vec::new();
        while let Ok(ev) = events.try_recv() {
            early.push(ev);
        }
        // The workers' events, a batch at a time
        tasks.push(cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                let mut batch = vec![ev];
                while let Ok(ev) = events.try_recv() {
                    batch.push(ev);
                }
                if this.update(cx, |this, cx| this.on_events(batch, cx)).is_err() {
                    break;
                }
            }
        }));
        // Files from a second launch
        tasks.push(cx.spawn_in(window, async move |this, cx| {
            let mut handoffs = handoffs;
            while let Some(req) = handoffs.next().await {
                let ok = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    if !req.path.as_os_str().is_empty() {
                        this.open_path(req.path, req.t0, window, cx);
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
        // The first file was sent to the workers before the window existed
        let viewer = first.map(|(r, doc, guess)| {
            let mut v = Viewer::new(doc, r.path, r.t0);
            v.guess = guess;
            v
        });
        let mut app = FolioApp {
            focus,
            engine,
            viewer,
            perf: Rc::new(RefCell::new(FramePerf::new())),
            hud: kiln_core::env::flag("FOLIO_HUD"),
            goto: None,
            thumb_drag: None,
            hover_bar: false,
            drop_hover: false,
            bar_until: None,
            zoom_pill_until: None,
            hide_timer: None,
            wake: None,
            dev: crate::dev::Dev::from_env(),
            _tasks: tasks,
            _subs: subs,
        };
        if app.viewer.is_none() {
            // Started without a file: every open measured is a hand-off or a later open
            app.dev.launches = 1;
        }
        if !early.is_empty() {
            app.on_events(early, cx);
        }
        app.dev_start(window, cx);
        app
    }

    fn on_events(&mut self, batch: Vec<Event>, cx: &mut Context<Self>) {
        for ev in batch {
            self.engine.on_event(&ev);
            if let Some(v) = self.viewer.as_mut() {
                v.on_event(ev, &mut self.engine);
            }
        }
        if let Some(v) = self.viewer.as_mut() {
            v.pump(&mut self.engine);
        }
        self.arm(cx);
        cx.notify();
    }

    /// Set the wake timer for the viewer's next deadline (an earlier one already set stays: it
    /// re-arms when it fires)
    fn arm(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(at) = self.viewer.as_ref().and_then(|v| v.next_wake(now)) else {
            self.wake = None;
            return;
        };
        if self.wake.as_ref().is_some_and(|(t, _)| *t > now && *t <= at) {
            return;
        }
        let wait = at - now;
        self.wake = Some((
            at,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| this.on_wake(cx)).ok();
            }),
        ));
    }

    /// A deadline passed: plan again (no redraw needed: whatever this asks for redraws when it
    /// arrives)
    fn on_wake(&mut self, cx: &mut Context<Self>) {
        self.wake = None;
        if let Some(v) = self.viewer.as_mut() {
            v.pump(&mut self.engine);
        }
        self.arm(cx);
    }

    pub fn open_path(&mut self, path: PathBuf, t0: Instant, _window: &mut Window, cx: &mut Context<Self>) {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if let Some(mut old) = self.viewer.take() {
            old.release_all();
            self.perf.borrow_mut().drops.append(&mut old.drops);
        }
        let doc = self.engine.open(&path);
        self.viewer = Some(Viewer::new(doc, path, t0));
        self.goto = None;
        cx.notify();
    }

    fn close_document(&mut self, cx: &mut Context<Self>) {
        if let Some(mut old) = self.viewer.take() {
            old.release_all();
            self.perf.borrow_mut().drops.append(&mut old.drops);
        }
        self.engine.close();
        self.goto = None;
        cx.notify();
    }

    fn prompt_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    this.update_in(cx, |this, window, cx| this.open_path(p, Instant::now(), window, cx)).ok();
                }
            }
        })
        .detach();
    }

    fn with_viewer(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Viewer)) {
        if let Some(v) = self.viewer.as_mut() {
            f(v);
            v.pump(&mut self.engine);
            cx.notify();
        }
    }

    fn show_bar(&mut self, cx: &mut Context<Self>) {
        self.bar_until = Some(Instant::now() + Duration::from_millis(1200));
        self.schedule_hide(cx);
    }

    pub(crate) fn show_zoom(&mut self, cx: &mut Context<Self>) {
        self.zoom_pill_until = Some(Instant::now() + Duration::from_millis(900));
        self.schedule_hide(cx);
        self.arm(cx);
    }

    /// Redraw once the transient chrome (scrollbar, zoom pill) is due to go
    fn schedule_hide(&mut self, cx: &mut Context<Self>) {
        let until = [self.bar_until, self.zoom_pill_until].into_iter().flatten().max();
        let Some(until) = until else { return };
        let wait = until.saturating_duration_since(Instant::now()) + Duration::from_millis(20);
        self.hide_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
    }

    // --- input ----------------------------------------------------------------------------------

    fn on_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_mut() else { return };
        let origin_y = f64::from(f32::from(zpx(TOOLBAR_H)));
        let (fx, fy) = (f64::from(f32::from(ev.position.x)), f64::from(f32::from(ev.position.y)) - origin_y);
        let mut zoomed = false;
        if ev.modifiers.platform || ev.modifiers.control {
            // Zoom around the pointer: a wheel notch is 10 %, a trackpad's pixels finer
            let dy = match ev.delta {
                ScrollDelta::Lines(d) => d.y as f64 * 0.10,
                ScrollDelta::Pixels(d) => f64::from(f32::from(d.y)) * 0.004,
            };
            v.zoom_by((1. + dy.clamp(-0.5, 0.5)).max(0.2), fx, fy);
            zoomed = true;
        } else {
            match ev.delta {
                ScrollDelta::Lines(d) => {
                    let (mut dx, mut dy) = (-(d.x as f64) * LINE, -(d.y as f64) * LINE);
                    if ev.modifiers.shift && dx == 0. {
                        (dx, dy) = (dy, 0.);
                    }
                    if dx != 0. {
                        v.scroll_by(dx, 0.);
                    }
                    if dy != 0. {
                        v.glide_by(dy);
                    }
                }
                ScrollDelta::Pixels(d) => {
                    let (dx, dy) = (-f64::from(f32::from(d.x)), -f64::from(f32::from(d.y)));
                    if ev.touch_phase == TouchPhase::Started {
                        v.stop_motion();
                    }
                    v.scroll_by(dx, dy);
                    if ev.touch_phase == TouchPhase::Ended && cfg!(not(target_os = "macos")) {
                        v.release();
                    }
                }
            }
        }
        v.pump(&mut self.engine);
        let _ = window;
        if zoomed {
            self.show_zoom(cx);
        } else {
            self.show_bar(cx);
        }
        cx.notify();
    }

    fn on_pinch(&mut self, ev: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_mut() else { return };
        let origin_y = f64::from(f32::from(zpx(TOOLBAR_H)));
        let (fx, fy) = (f64::from(f32::from(ev.position.x)), f64::from(f32::from(ev.position.y)) - origin_y);
        v.zoom_by((1. + ev.delta as f64).clamp(0.5, 2.), fx, fy);
        if ev.phase == TouchPhase::Ended {
            v.zoom_ended();
        }
        v.pump(&mut self.engine);
        self.show_zoom(cx);
        cx.notify();
    }

    fn page_down(&mut self, down: bool, cx: &mut Context<Self>) {
        self.with_viewer(cx, |v| {
            let step = (v.view_h - 48.).max(v.view_h * 0.8);
            v.glide_by(if down { step } else { -step });
        });
        self.show_bar(cx);
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_ref().filter(|v| v.opened) else { return };
        let current = v.current_page() + 1;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(current.to_string()));
        let sub = cx.subscribe_in(&input, window, |this: &mut FolioApp, state, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => {
                let text = state.read(cx).value().to_string();
                if let Ok(n) = text.trim().replace(',', "").parse::<usize>() {
                    if let Some(v) = this.viewer.as_mut() {
                        let page = n.clamp(1, v.pages.max(1)) - 1;
                        v.go_to_page(page, true);
                        v.pump(&mut this.engine);
                    }
                }
                this.goto = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
            InputEvent::Blur => {
                this.goto = None;
                cx.notify();
            }
            _ => {}
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        self.goto = Some((input, sub));
        cx.notify();
    }

    // --- render ---------------------------------------------------------------------------------

    fn toolbar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let traffic = if cfg!(target_os = "macos") { 78. } else { 12. };
        let icon_button = |id: &'static str, icon: &'static str| {
            Button::bare(id).variant(ButtonVariant::Ghost).icon(icon).icon_size(16.).w(zpx(30.)).h(zpx(28.)).p_0().justify_center().rounded(zpx(7.))
        };
        let bar = div().flex_none().h(zpx(TOOLBAR_H)).w_full().relative().flex().items_center();
        // The start screen's bar is part of the desk: just somewhere to drag the window by
        if self.viewer.is_none() {
            return bar.bg(theme::desk()).child(kiln_ui::shell::drag_band().absolute().inset_0());
        }
        let mut bar = bar
            .bg(theme::toolbar_bg())
            .border_b_1()
            .border_color(theme::hairline())
            .child(kiln_ui::shell::drag_band().absolute().inset_0())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .pl(zpx(traffic))
                    .child(
                        icon_button("open", "icons/folio/open.svg")
                            .tooltip(kiln_ui::tooltip(if cfg!(target_os = "macos") { "Open  ⌘O" } else { "Open  Ctrl O" }))
                            .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx))),
                    ),
            );
        let Some(v) = self.viewer.as_ref() else { return bar };
        // The title, centred on the window
        bar = bar.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w(zpx(420.))
                        .truncate()
                        .text_size(zpx(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::ink())
                        .child(v.title.clone()),
                ),
        );
        if !v.opened {
            return bar;
        }
        let page_text = fmt_n(v.current_page() + 1);
        let of = format!("of {}", fmt_n(v.pages));
        let page_field = if let Some((input, _)) = &self.goto {
            div()
                .w(zpx(64.))
                .h(zpx(24.))
                .px(zpx(6.))
                .flex()
                .items_center()
                .rounded(zpx(6.))
                .bg(theme::field_bg())
                .border_1()
                .border_color(theme::accent())
                .text_size(zpx(13.))
                .child(gpui_kit::base::Input::new(input))
                .into_any_element()
        } else {
            // Looks like the field it becomes on a click
            div()
                .id("page-field")
                .min_w(zpx(44.))
                .h(zpx(24.))
                .px(zpx(8.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(zpx(6.))
                .bg(alpha(theme::field_bg(), if theme::is_dark() { 1. } else { 0.7 }))
                .border_1()
                .border_color(theme::hairline())
                .cursor_text()
                .hover(|s| s.border_color(alpha(theme::accent(), 0.5)))
                .text_size(zpx(13.))
                .text_color(theme::ink())
                .child(page_text)
                .tooltip(kiln_ui::tooltip(if cfg!(target_os = "macos") { "Go to page  ⌘G" } else { "Go to page  Ctrl G" }))
                .on_click(cx.listener(|this, _, window, cx| this.open_goto(window, cx)))
                .into_any_element()
        };
        let zoom = format!("{:.0}%", v.zoom_percent());
        let mode = v.mode;
        let toggle = |id: &'static str, icon: &'static str, on: bool| {
            icon_button(id, icon).when(on, |b| b.bg(theme::alpha(theme::accent(), 0.12)).icon_color(theme::accent()))
        };
        bar.child(
            div()
                .absolute()
                .right(zpx(10.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .gap(zpx(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(zpx(2.))
                        .mr(zpx(10.))
                        .child(page_field)
                        .child(div().text_size(zpx(13.)).text_color(theme::ink_subtle()).child(of)),
                )
                .child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mr(zpx(6.)))
                .child(icon_button("zoom-out", "icons/minus.svg").on_click(cx.listener(|this, _, _, cx| {
                    this.with_viewer(cx, |v| v.zoom_step(false));
                    this.show_zoom(cx);
                })))
                .child(
                    div()
                        .id("zoom-label")
                        .w(zpx(48.))
                        .flex()
                        .justify_center()
                        .text_size(zpx(12.))
                        .text_color(theme::ink_muted())
                        .cursor_pointer()
                        .rounded(zpx(6.))
                        .hover(|s| s.bg(theme::hover_bg()))
                        .tooltip(kiln_ui::tooltip(if cfg!(target_os = "macos") { "Actual size  ⌘0" } else { "Actual size  Ctrl 0" }))
                        .child(zoom)
                        .on_click(cx.listener(|this, _, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::Free)))),
                )
                .child(icon_button("zoom-in", "icons/plus.svg").on_click(cx.listener(|this, _, _, cx| {
                    this.with_viewer(cx, |v| v.zoom_step(true));
                    this.show_zoom(cx);
                })))
                .child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mx(zpx(6.)))
                .child(
                    toggle("fit-width", "icons/folio/fit-width.svg", mode == ZoomMode::FitWidth)
                        .tooltip(kiln_ui::tooltip("Fit width  Ctrl 8"))
                        .on_click(cx.listener(|this, _, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitWidth)))),
                )
                .child(
                    toggle("fit-page", "icons/folio/fit-page.svg", mode == ZoomMode::FitPage)
                        .tooltip(kiln_ui::tooltip("Fit page  Ctrl 9"))
                        .on_click(cx.listener(|this, _, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitPage)))),
                ),
        )
    }

    fn start_screen(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let error = self.engine.error.clone();
        let hover = self.drop_hover;
        let sheet = |dx: f32, dy: f32, op: f32| {
            div()
                .absolute()
                .left(zpx(dx))
                .top(zpx(dy))
                .w(zpx(88.))
                .h(zpx(114.))
                .rounded(zpx(4.))
                .bg(theme::paper())
                .opacity(op)
                .shadow(theme::page_shadows().to_vec())
        };
        let lines = div()
            .absolute()
            .left(zpx(34.))
            .top(zpx(30.))
            .flex()
            .flex_col()
            .gap(zpx(7.))
            .children([46., 58., 40., 54., 30.].map(|w| div().w(zpx(w)).h(zpx(3.)).rounded(zpx(2.)).bg(theme::alpha(theme::ink(), 0.10))));
        let art = div()
            .relative()
            .w(zpx(120.))
            .h(zpx(130.))
            .child(sheet(10., 10., 0.7))
            .child(sheet(22., 4., 1.).child(div()))
            .child(lines);
        let mut col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(zpx(14.))
            .child(art)
            .child(div().text_size(zpx(19.)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).child("Open a PDF"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .text_size(zpx(13.))
                    .text_color(theme::ink_muted())
                    .child("Drop a file anywhere in this window, or press")
                    .child(keycap(if cfg!(target_os = "macos") { "⌘O" } else { "Ctrl O" })),
            )
            .child(
                Button::new("choose", "Choose a File…")
                    .variant(ButtonVariant::Primary)
                    .mt(zpx(8.))
                    .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx))),
            );
        if let Some(e) = error {
            col = col.child(div().mt(zpx(10.)).max_w(zpx(420.)).text_center().text_size(zpx(12.)).text_color(theme::hsl(4., 62., 46.)).child(e));
        }
        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::desk())
            .child(col)
            .when(hover, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset(zpx(14.))
                        .rounded(zpx(14.))
                        .border_2()
                        .border_dashed()
                        .border_color(alpha(theme::accent(), 0.6))
                        .bg(alpha(theme::accent(), 0.05)),
                )
            })
            .into_any_element()
    }

    fn failure(&mut self, v: &Viewer, cx: &mut Context<Self>) -> AnyElement {
        let (e, _) = v.error.clone().unwrap_or((OpenError::Other, String::new()));
        let detail = match e {
            OpenError::NotFound => "The file isn't there any more. It may have been moved or renamed.",
            OpenError::NotPdf => "It doesn't look like a PDF, or it's damaged beyond reading.",
            OpenError::Password => "It's protected with a password. Folio can't open protected PDFs yet.",
            OpenError::Security => "It uses a security scheme Folio can't read.",
            OpenError::Other => "Something went wrong reading it.",
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::desk())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(zpx(10.))
                    .max_w(zpx(440.))
                    .child(
                        div()
                            .text_size(zpx(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::ink())
                            .text_center()
                            .child(format!("Folio can't open “{}”", v.title)),
                    )
                    .child(div().text_size(zpx(13.)).text_color(theme::ink_muted()).text_center().child(detail))
                    .child(
                        div()
                            .max_w(zpx(440.))
                            .truncate()
                            .text_size(zpx(11.5))
                            .text_color(theme::ink_subtle())
                            .child(v.path.display().to_string()),
                    )
                    .child(
                        Button::new("other", "Open Another…")
                            .variant(ButtonVariant::Secondary)
                            .mt(zpx(8.))
                            .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn document(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now = Instant::now();
        if self.perf.borrow().frames.frames_total < 3 {
            crate::trace(format_args!("render() of the document view"));
        }
        let vs = window.viewport_size();
        let scale = window.scale_factor() as f64;
        let toolbar = f64::from(f32::from(zpx(TOOLBAR_H)));
        let entity = cx.entity().downgrade();
        let perf = self.perf.clone();
        let hud = self.hud;
        let Some(v) = self.viewer.as_mut() else { return div().into_any_element() };
        v.set_viewport(f64::from(f32::from(vs.width)), f64::from(f32::from(vs.height)) - toolbar, scale);
        let moving = v.step(now);
        self.dev_frame(now, cx);
        let Some(v) = self.viewer.as_mut() else { return div().into_any_element() };
        v.pump(&mut self.engine);
        v.note_settled();
        let animating = moving || v.animating() || self.dev.animating();
        if animating {
            window.request_animation_frame();
        }
        let draws = v.draw_list();
        // Pages still waiting for their first picture (a slow page, like a big map): say so
        // after a moment instead of showing a bare sheet
        let waited = v.times.opened_ms.is_some_and(|o| v.t0.elapsed().as_secs_f64() * 1000. > o + 250.);
        let pending: Vec<Bounds<Pixels>> =
            if waited { draws.iter().filter(|d| d.base.is_none() && d.tiles.is_empty() && !d.broken).map(|d| d.rect).collect() } else { Vec::new() };
        // A page with nothing to show once the document has shown something (a preview arrives
        // within a few ms of a page coming near, so this counts what scrolling outran)
        let blank = if v.times.first_preview_ms.is_some() { v.blank_pages() } else { 0 };
        let first_sharp = v.opened && v.times.first_sharp_ms.is_none() && v.first_page_sharp();
        if first_sharp {
            // The frame after this one is when this one is on screen (see first_sharp_shown)
            window.request_animation_frame();
        }
        let drops = std::mem::take(&mut v.drops);
        perf.borrow_mut().drops.extend(drops);
        self.arm(cx);
        let Some(v) = self.viewer.as_mut() else { return div().into_any_element() };
        perf.borrow_mut().animating = animating;
        let opened = v.opened;
        let failed = v.error.is_some() && !v.opened;
        let waiting = !opened && v.t0.elapsed() > Duration::from_millis(300);
        let (cw, ch) = v.content_size();
        let (sy, view_h, max_y, sx) = (v.sy, v.view_h, v.max_y(), v.sx);
        let _ = cw;
        let current = v.current_page();
        let pages = v.pages;
        let zoom_pct = v.zoom_percent();

        if failed {
            let v = self.viewer.take().unwrap();
            let el = self.failure(&v, cx);
            self.viewer = Some(v);
            return el;
        }

        let canvas = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                paint_pages(bounds, &draws, window);
                let mut p = perf.borrow_mut();
                let drops = std::mem::take(&mut p.drops);
                p.released += drops.len() as u64;
                for img in drops {
                    let _ = window.drop_image(img);
                }
                p.painted(blank);
                drop(p);
                if first_sharp {
                    let entity = entity.clone();
                    window.on_next_frame(move |_, cx| {
                        entity.update(cx, |this, cx| this.first_sharp_shown(cx)).ok();
                    });
                }
                let _ = cx;
            },
        )
        .size_full();

        let mut area = div()
            .id("pages")
            .flex_1()
            .relative()
            .overflow_hidden()
            .bg(theme::desk())
            .on_scroll(cx.listener(Self::on_scroll))
            .on_pinch(cx.listener(Self::on_pinch))
            .child(canvas);

        // The scrollbar: shows while scrolling, on hover, while dragged
        let show_bar = opened
            && max_y > 0.
            && (self.thumb_drag.is_some() || self.hover_bar || self.bar_until.is_some_and(|t| t > now));
        if opened && max_y > 0. {
            let track = view_h - 8.;
            let thumb = (track * view_h / ch).clamp(36., track);
            let top = 4. + (sy / max_y) * (track - thumb);
            let wide = self.hover_bar || self.thumb_drag.is_some();
            area = area.child(
                div()
                    .id("scrollbar")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(zpx(14.))
                    .on_hover(cx.listener(|this, h: &bool, _, cx| {
                        this.hover_bar = *h;
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let y = f64::from(f32::from(ev.position.y)) - toolbar;
                            let grab = if y >= top && y <= top + thumb { y - top } else { thumb / 2. };
                            this.thumb_drag = Some(grab);
                            this.drag_thumb(y, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .when(show_bar, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(zpx(3.))
                                .top(px(top as f32))
                                .h(px(thumb as f32))
                                .w(zpx(if wide { 8. } else { 6. }))
                                .rounded_full()
                                .bg(alpha(theme::ink(), if wide { 0.42 } else { 0.28 })),
                        )
                    }),
            );
            if self.thumb_drag.is_some() {
                area = area.child(
                    div()
                        .absolute()
                        .right(zpx(22.))
                        .top(px((top + thumb / 2. - 13.) as f32))
                        .h(zpx(26.))
                        .px(zpx(10.))
                        .flex()
                        .items_center()
                        .rounded(zpx(13.))
                        .bg(theme::pill_bg())
                        .text_color(theme::pill_fg())
                        .text_size(zpx(12.))
                        .child(format!("Page {} of {}", fmt_n(current + 1), fmt_n(pages))),
                );
            }
        }
        // The zoom (or a notice) for a moment after it changes
        if let Some(until) = self.zoom_pill_until.filter(|t| *t > now) {
            let text = format!("{zoom_pct:.0}%");
            let _ = until;
            area = area.child(
                div().absolute().bottom(zpx(22.)).left_0().right_0().flex().justify_center().child(
                    div()
                        .h(zpx(30.))
                        .px(zpx(14.))
                        .flex()
                        .items_center()
                        .rounded(zpx(15.))
                        .bg(theme::pill_bg())
                        .text_color(theme::pill_fg())
                        .text_size(zpx(13.))
                        .child(text),
                ),
            );
        }
        for (i, r) in pending.into_iter().enumerate() {
            area = area.child(
                div()
                    .absolute()
                    .left(r.origin.x)
                    .top(r.origin.y)
                    .w(r.size.width)
                    .h(r.size.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(kiln_ui::Breathe::new(("rendering", i), div().text_size(zpx(13.)).text_color(hsla(0., 0., 0.45, 1.)).child("Rendering…"))),
            );
        }
        if waiting {
            area = area.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(kiln_ui::Breathe::new("opening", div().text_size(zpx(13.)).text_color(theme::ink_subtle()).child("Opening…"))),
            );
        }
        if hud {
            if let Some(v) = self.viewer.as_ref() {
                area = area.child(crate::hud::panel(v, &self.engine, &self.perf.borrow(), now));
            }
        }
        let _ = sx;
        area.into_any_element()
    }

    fn drag_thumb(&mut self, y: f64, cx: &mut Context<Self>) {
        let Some(grab) = self.thumb_drag else { return };
        let Some(v) = self.viewer.as_mut() else { return };
        let (_, ch) = v.content_size();
        let track = v.view_h - 8.;
        let thumb = (track * v.view_h / ch).clamp(36., track);
        let frac = ((y - 4. - grab) / (track - thumb).max(1.)).clamp(0., 1.);
        let target = frac * v.max_y();
        v.jump_to(target);
        v.pump(&mut self.engine);
        self.show_bar(cx);
        cx.notify();
    }

    fn first_sharp_shown(&mut self, _cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_mut() else { return };
        if v.times.first_sharp_ms.is_none() {
            let ms = v.t0.elapsed().as_secs_f64() * 1000.;
            crate::trace(format_args!("first sharp frame presented"));
            v.times.first_sharp_ms = Some(ms);
            log::info!(
                "open {}: opened {:.1} ms, first preview {:.1} ms, first page sharp on screen {:.1} ms",
                v.title,
                v.times.opened_ms.unwrap_or(-1.),
                v.times.first_preview_ms.unwrap_or(-1.),
                ms
            );
            self.dev.on_first_sharp(v);
        }
    }
}

/// A key, drawn as a keycap
pub fn keycap(text: &'static str) -> Div {
    div()
        .flex_none()
        .h(zpx(20.))
        .px(zpx(6.))
        .flex()
        .items_center()
        .rounded(zpx(5.))
        .border_1()
        .border_color(theme::hairline())
        .border_b_2()
        .bg(theme::toolbar_bg())
        .text_size(zpx(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::ink_muted())
        .child(text)
}

/// 5364 -> "5,364"
pub fn fmt_n(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn paint_pages(bounds: Bounds<Pixels>, draws: &[PageDraw], window: &mut Window) {
    let shadows = theme::page_shadows();
    let o = bounds.origin;
    let at = |b: Bounds<Pixels>| Bounds { origin: point(b.origin.x + o.x, b.origin.y + o.y), size: b.size };
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for d in draws {
            let r = at(d.rect);
            window.paint_drop_shadows(r, Corners::default(), &shadows);
            window.paint_quad(fill(r, theme::paper()));
            if let Some(img) = &d.base {
                let _ = window.paint_image(r, r, Corners::default(), img.clone(), 0, false);
            }
            for (b, img) in &d.tiles {
                let b = at(*b);
                let _ = window.paint_image(r, b, Corners::default(), img.clone(), 0, false);
            }
            if d.broken {
                let c = Bounds { origin: point(r.origin.x + r.size.width / 2. - px(12.), r.origin.y + r.size.height / 2. - px(1.)), size: size(px(24.), px(2.)) };
                window.paint_quad(fill(c, alpha(theme::ink(), 0.2)));
            }
        }
    });
}

impl Render for FolioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.perf.borrow_mut().render_started();
        let content = match &self.viewer {
            None => self.start_screen(cx),
            Some(_) => self.document(window, cx),
        };
        let toolbar = self.toolbar(cx);
        let root = kiln_ui::shell::root_frame(div(), cx)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Open, window, cx| this.prompt_open(window, cx)))
            .on_action(cx.listener(|this, _: &CloseDocument, _, cx| this.close_document(cx)))
            .on_action(cx.listener(|this, _: &QuitFolio, _, cx| {
                this.engine.shutdown();
                cx.quit()
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
                this.with_viewer(cx, |v| v.zoom_step(true));
                this.show_zoom(cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
                this.with_viewer(cx, |v| v.zoom_step(false));
                this.show_zoom(cx);
            }))
            .on_action(cx.listener(|this, _: &ActualSize, _, cx| {
                this.with_viewer(cx, |v| v.set_mode(ZoomMode::Free));
                this.show_zoom(cx);
            }))
            .on_action(cx.listener(|this, _: &FitWidth, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitWidth))))
            .on_action(cx.listener(|this, _: &FitPage, _, cx| this.with_viewer(cx, |v| v.set_mode(ZoomMode::FitPage))))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page_down(true, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page_down(false, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.with_viewer(cx, |v| v.glide_by(ARROW))))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.with_viewer(cx, |v| v.glide_by(-ARROW))))
            .on_action(cx.listener(|this, _: &ScrollLeft, _, cx| {
                this.with_viewer(cx, |v| {
                    if v.content_size().0 > v.view_w + 1. {
                        v.scroll_by(-ARROW, 0.)
                    } else {
                        let p = v.current_page();
                        v.go_to_page(p.saturating_sub(1), true)
                    }
                })
            }))
            .on_action(cx.listener(|this, _: &ScrollRight, _, cx| {
                this.with_viewer(cx, |v| {
                    if v.content_size().0 > v.view_w + 1. {
                        v.scroll_by(ARROW, 0.)
                    } else {
                        let p = v.current_page();
                        v.go_to_page(p + 1, true)
                    }
                })
            }))
            .on_action(cx.listener(|this, _: &NextPage, _, cx| {
                this.with_viewer(cx, |v| {
                    let p = v.current_page();
                    v.go_to_page(p + 1, true)
                })
            }))
            .on_action(cx.listener(|this, _: &PrevPage, _, cx| {
                this.with_viewer(cx, |v| {
                    let p = v.current_page();
                    v.go_to_page(p.saturating_sub(1), true)
                })
            }))
            .on_action(cx.listener(|this, _: &FirstPage, _, cx| this.with_viewer(cx, |v| v.go_to_page(0, true))))
            .on_action(cx.listener(|this, _: &LastPage, _, cx| this.with_viewer(cx, |v| v.go_to_page(usize::MAX, true))))
            .on_action(cx.listener(|this, _: &GoToPage, window, cx| this.open_goto(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleHud, _, cx| {
                this.hud = !this.hud;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.goto.take().is_some() {
                    this.focus.focus(window, cx);
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.thumb_drag.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.thumb_drag = None;
                        cx.notify();
                        return;
                    }
                    let y = f64::from(f32::from(ev.position.y)) - f64::from(f32::from(zpx(TOOLBAR_H)));
                    this.drag_thumb(y, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.thumb_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_drag_move::<ExternalPaths>(cx.listener(|this, _, _, cx| {
                if !this.drop_hover {
                    this.drop_hover = true;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_hover = false;
                let pdf = paths.paths().iter().find(|p| is_pdf(p)).or(paths.paths().first()).cloned();
                if let Some(p) = pdf {
                    this.open_path(p, Instant::now(), window, cx);
                }
            }))
            .child(toolbar)
            .child(div().flex_1().flex().flex_col().min_h_0().child(content));
        root
    }
}

fn is_pdf(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

impl Focusable for FolioApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_get_thousands_separators() {
        assert_eq!(super::fmt_n(5), "5");
        assert_eq!(super::fmt_n(5364), "5,364");
        assert_eq!(super::fmt_n(1234567), "1,234,567");
    }

    #[test]
    fn base_zoom_is_a_point_per_96th_inch_off_mac() {
        if !cfg!(target_os = "macos") {
            assert!((crate::viewer::BASE_ZOOM - 4. / 3.).abs() < 1e-12);
        }
    }
}
