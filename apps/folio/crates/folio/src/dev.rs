//! Dev steps and benchmarks. `FOLIO_OPEN` is a comma-separated list of steps run in order once
//! the window is up:
//!
//! - `open:<file>`          open a file (the first `open:` also opens at launch, like an argument)
//! - `wait:<ms>`            pause
//! - `sharp`                wait until the document is open and every visible page is sharp
//! - `page:<n>`             go to page n (1-based)
//! - `at:<fraction>`        jump to that far through the document (0.5 = the middle)
//! - `zoom:<percent>`       zoom around the middle of the view
//! - `fit:width|page`       fit mode
//! - `hud`                  toggle the perf HUD
//! - `fling:<px/s>[:<s>]`   scroll at that speed (default 4 s), one step per frame, then stop
//!   and time how long until every visible page is sharp
//! - `pinch:<factor>[:<ms>]` zoom by `factor` around the middle over that long (default 400 ms),
//!   in per-frame steps like a trackpad pinch, then time the sharp tiles
//! - `freeze` / `thaw`      stop / continue every render worker (SIGSTOP / SIGCONT), to see
//!   the watchdog at work
//! - `stats`                write the engine's state (`kind: "stats"`): respawns, requests in
//!   flight, whether everything visible is sharp
//! - `close`                close the document's tab (after the last, the start screen and its
//!   recents); `closetab` as ⌘W, which closes the window when it's the last
//! - `openmany:<file>|<file>…` open several files at once, as from the chooser
//! - `tab:next|prev|<n>`    go to a tab, as its keys and the Window menu do; `tabmove:<n>:<m>`
//!   move the nth to the mth place; `tabmenu` the overflow's list of every tab; `tabs` write
//!   them; `tabtime:<n>` go there and measure it (`kind: "switch"`: its first frame, pages blank
//!   in it, all sharp); (`kind: "tabs"`: each one's name, edits, page, find, chat, and what it costs)
//! - `password:<text>`      give a protected document that password, and wait for the answer (never
//!   logged); `passwordgo:<text>` doesn't wait; `unlockstat` write whether it's asked for
//!   (`kind: "unlock"`)
//! - `panel:thumbs|outline|bookmarks|none`  show a side panel, or none (`panel:thumbs!`: at
//!   once, without sliding)
//! - `slide:<panel>|none`   slide a panel in (or the open one out) and measure it
//!   (`kind: "slide"`: frames, dropped, blank, and how long after it stopped the pages were sharp)
//! - `night`                toggle night mode
//! - `bars`                 show the side panel's scrollbar, as on hover
//! - `bookmark`             bookmark the current page (or remove its bookmark)
//! - `jump:<n>`             go to page n remembering where the reader was (as a link does)
//! - `follow`               follow the first link to a page among the pages in view (waits up
//!   to 3 s for their links)
//! - `hoverlink[:<n>]`      as if the pointer rested on the nth link in view (its hint shows)
//! - `back` / `forward`     through the places jumped from
//! - `where`                write where the reader is (`kind: "where"`: page, zoom, panel)
//! - `find[:<text>]`        open the find bar (and type that)
//! - `findnext` / `findprev` / `findcase` / `findword` / `closefind`   as the bar's keys and toggles
//! - `findstat`             write find's state now (`kind: "find"`: matches so far, how much of
//!   the document the index has read)
//! - `findwait[:<s>]`       wait until every page has been searched, then write it
//! - `filemenu`             the toolbar's Open button; `filemenustat` writes its menu
//!   (`kind: "filemenu"`: open, the recent documents' names); `recent:<i>` opens the i-th;
//!   `savecopy` as File ▸ Save a Copy…
//! - `message`              write what the reader is being told now (`kind: "message"`)
//! - `indexpause`           ask for no more pages for find's index (pictures of find part way)
//! - `seltext:<page>:<from>[:<to>]`  drag from the start of the text `from` on that page to the
//!   end of `to` (or of `from`), through the same code as a real drag
//! - `drag:<x0>:<y0>:<x1>:<y1>`  a drag on the pages (canvas px)
//! - `click:<x>:<y>[:<n>]`  n clicks in a row there (2: a word, 3: a line)
//! - `draghold:<x>:<y>:<ms>[:<x1>:<y1>]`  press there, drag to (x1, y1) (default: just past the
//!   canvas's bottom) and hold for ms before letting go
//! - `shiftclick:<x>:<y>`   a shift-click there
//! - `extend:<left|right|up|down>[:<n>]`   shift-arrows
//! - `selectall` / `copy`   as ⌘A / ⌘C; `copy` waits for the text and writes `kind: "copy"`
//!   (and the text to `FOLIO_COPY_OUT` if set)
//! - `menu:<page>:<text>`   right-click on that text (the context menu)
//! - `settings[:ai]`        open Settings (with Ask AI unfolded); `closesettings`
//! - `aikey:<key>`          connect with this key through Settings (as typed and Connect
//!   pressed), waiting for the outcome; `disconnect`; `model:<id>`
//! - `signin[:continue|another|allow]`  Sign in with ChatGPT, as its button (Continue with
//!   ChatGPT; "Use a different account"; "Allow Plan Use…"); `signinwait[:<s>]` wait for it to
//!   end, then write the sign-in's state (`kind: "signin"`); `signincancel`; `signout` (waits,
//!   then writes it); `signinstate` write it now; `gotit` dismiss "You're using your ChatGPT
//!   plan"; `provider:plan|key` who pays; `planmodel:<slug>`; `keysettings` open Settings at
//!   "Use an API key instead"
//! - `ask`                  ask about the selection (as ⌘↩); `askq:<question>` type a question
//!   in the panel and send it (no commas: they split steps); `askfocus` put the keyboard in the
//!   Ask field (as a click; then `xtype` a question and `xkey:Return`, as a reader does);
//!   `askstop` (writes when, `kind: "askstop"`), `asknew`, `askclose`; `askscroll:<f>` scroll the
//!   thread that far down (0..1); `askwidth:<pt>` the panel's width; `askview` write where the
//!   thread is scrolled (`kind: "askview"`: y, max, follow)
//! - `askwait[:<s>]`        wait for the answer to finish, then write the thread's state
//!   (`kind: "ask"`); `askstream[:<s>]` wait for its first words; `askstate` write it now;
//!   `retrystate` write Try Again as last painted (`kind: "retry"`: label, window px);
//!   `answerbox` write where the last answer was painted (`kind: "answerbox"`, window points);
//!   `displaybox` where each display formula was (`kind: "displaybox"`)
//! - `chats`                the Ask panel's list of chats (as its history button); `chatsq:<text>`
//!   look through them for that; `chat:<i>` open the ith listed (as a click); `chatsstate` write
//!   the list (`kind: "chats"`: the query, each chat's id, first question, document, turns and
//!   snippet; the chat open in the panel)
//! - `askcopy`              copy the last answer (as its Copy button; to `FOLIO_COPY_OUT`)
//! - `cite[:<n>]`           follow the nth citation in the last answer
//! - `pill`                 write whether the Ask pill shows (`kind: "pill"`)
//! - `xtype:<text>`         type the text with real key events (xdotool, XTEST) into whatever
//!   has the keyboard; `xkey:<keys>` press keys the same way (xdotool names, spaces between:
//!   `ctrl+f`, `Return`, `space`)
//! - `fields`               write each text field's contents and where the reader is
//!   (`kind: "fields"`: ask, find, goto, key length, page)
//! - `paged[:off]`          one page at a time (or the continuous column); `spread:single|two|cover`;
//!   `rotate[:left]` a quarter turn; `turn[:<n>]` n pages (or spreads) on; `present` presentation
//!   on or off; `viewmenu` open the View menu
//! - Marking up (docs/EDITING.md): `markup` the toggle (as ⇧⌘A); `tool:select|text|sign|
//!   highlight|underline|strike|pen|rect|oval|line|arrow|note` (as the strip or the tool's key);
//!   `mclick:<page>:<fx>:<fy>` a click on the pages with Markup on, at that fraction of the
//!   page (page from 1); `mdrag:<page>:<fx0>:<fy0>:<fx1>:<fy1>` a drag there;
//!   `textbox:<page>:<fx>:<fy>:<text>` a text box typed there (`|` is a new line);
//!   `mtype:<text>` the box being typed in holds that; `endtext`; `mselect:<page>:<i>` select
//!   the page's ith edit; `style:<size>[:<colour index>]` the popover's choices; `undo`, `redo`,
//!   `delete`; `liftwait` wait for the file's own edits on the pages in view. With Markup on,
//!   `seltext` goes through Markup's press first (so a mark tool marks the words dragged across)
//! - Markup's M2 tools: `mark:highlight|underline|strike` the selection's mark bar's buttons;
//!   `ink:<page>:<fx>:<fy>:<fx>:<fy>…` a pen stroke through those points (the Pen chosen);
//!   shapes are `tool:rect` then `mdrag`; `note:<page>:<fx>:<fy>:<text>` a note placed there
//!   and typed in; `notetype:<text>` the open note holds that; `endnote` close it;
//!   `restyle:color:<i>|width:<pt>|fill|kind:<mark>` the selected item's popover (colour i of
//!   its palette: marks' and notes' five, else the pen's); `stripmenu:mark|draw|none` the
//!   Highlight or Draw group's button (its menu)
//! - Signatures: `signsheet[:draw|type|image]` New Signature…; `sigtyped:<name>`,
//!   `sigdrawn`, `sigimage:<file>` make one (as the sheet's Add Signature: kept and armed);
//!   `sigstrokes` / `signame:<name>` / `sigload:<file>` fill the sheet in without adding it;
//!   `signmenu` the picker; `sigpick:<i>` arm the ith saved one; `place:<page>:<fx>:<fy>` put the
//!   armed one there
//! - Saving: `save` (⌘S), `saveas:<file>` (Save As…'s answer), `savewait[:<s>]` wait for it;
//!   `savestop`, `savego`, `savekill` hang the workers that save, let them go on, or kill them;
//!   `waitfor:<file>` wait until a script has made that file (30 s at most);
//!   `close` and `quitask` ask about unsaved edits as ⌘W and ⌘Q do; `quitsys` is the system
//!   asking Folio to quit (macOS's Dock Quit, a logout); `answer:save|dontsave|cancel|anyway|
//!   saveas|replace` the question's buttons; `edits` write Markup's state (`kind: "edits"`)
//! - Updates (`script/check-update`): `updatecheck` asks the registry now and waits; `updatestat`
//!   writes the state (`kind: "update"`: this build, whether it's up, whether one is ready, the
//!   pill's box in window points); `updatego` presses the pill
//! - `quit`                 quit
//!
//! With `FOLIO_BENCH_OUT=<file>`, each measurement appends one JSON line there: the first sharp
//! page of each open (`kind: "open"`), each fling (`kind: "fling"`) and pinch (`kind: "pinch"`).

use crate::app::FolioApp;
use crate::viewer::{Viewer, ZoomMode, BASE_ZOOM};
use gpui_kit::*;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub fn steps() -> Vec<String> {
    kiln_core::env::value("FOLIO_OPEN")
        .map(|s| s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

pub fn requested() -> bool {
    !steps().is_empty()
}

/// The file of the first `open:` step, opened at launch
pub fn first_file() -> Option<PathBuf> {
    steps().into_iter().find_map(|s| s.strip_prefix("open:").map(PathBuf::from))
}

pub fn bench_line(json: String) {
    log::info!("bench {json}");
    let Some(out) = kiln_core::env::path("FOLIO_BENCH_OUT") else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&out) {
        let _ = writeln!(f, "{json}");
    }
}

/// A scripted fling in progress
pub struct Fling {
    pub speed: f64,
    pub until: Instant,
    pub last: Instant,
    pub dropped0: u64,
    pub frames0: u64,
    pub blank0: u64,
    pub gaps: Vec<f32>,
    pub pages0: usize,
}

/// A scripted pinch in progress
pub struct Pinch {
    pub factor: f64,
    pub start_zoom: f64,
    pub started: Instant,
    pub dur: Duration,
    pub blank0: u64,
    pub dropped0: u64,
}

#[derive(Default)]
pub struct Dev {
    pub fling: Option<Fling>,
    pub pinch: Option<Pinch>,
    /// The first sharp page of the current open was shown
    pub first_sharp: bool,
    /// Opens measured so far; the first is the launch's own (if it opened a file)
    pub launches: u32,
    launch_open: bool,
}

impl Dev {
    pub fn from_env() -> Dev {
        Dev::default()
    }

    pub fn animating(&self) -> bool {
        self.fling.is_some() || self.pinch.is_some()
    }

    pub fn on_first_sharp(&mut self, v: &Viewer) {
        self.first_sharp = true;
        let launch_open = self.launches == 0;
        self.launches += 1;
        self.launch_open = launch_open;
        let t = &v.times;
        bench_line(format!(
            "{{\"kind\":\"open\",\"window_ms\":{:.1},\"file\":{:?},\"pages\":{},\"opened_ms\":{:.1},\"first_preview_ms\":{:.1},\"first_sharp_ms\":{:.1}}}",
            // For a launch: when its window existed; for a hand-off the window was already there
            if self.launch_open { crate::WINDOW_MS.get().copied().unwrap_or(-1.) } else { 0. },
            v.title.to_string(),
            v.pages,
            t.opened_ms.unwrap_or(-1.),
            t.first_preview_ms.unwrap_or(-1.),
            t.first_sharp_ms.unwrap_or(-1.)
        ));
    }
}

impl FolioApp {
    /// Advance a scripted fling or pinch by one frame
    pub fn dev_frame(&mut self, now: Instant, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_mut() else { return };
        if let Some(f) = self.dev.fling.as_mut() {
            let dt = (now - f.last).as_secs_f64().min(0.1);
            f.last = now;
            v.scroll_by(0., f.speed * dt);
            if now >= f.until || v.sy >= v.max_y() - 0.5 {
                v.stop_motion();
            }
        }
        if let Some(p) = self.dev.pinch.as_ref() {
            let t = ((now - p.started).as_secs_f64() / p.dur.as_secs_f64()).min(1.);
            let target = p.start_zoom * p.factor.powf(t);
            let factor = target / v.layout.zoom;
            v.zoom_by(factor, v.view_w / 2., v.view_h / 2.);
            // As the pinch handler does
            self.show_zoom(cx);
        }
    }

    pub fn dev_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let steps = steps();
        if steps.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut first_open = true;
            for step in steps {
                let (name, arg) = step.split_once(':').unwrap_or((step.as_str(), ""));
                // Never a password, nor a key, set (`aikey`) or typed (`xtype:sk-…`)
                let secret = matches!(name, "aikey" | "password" | "passwordgo") || arg.starts_with("sk-");
                log::info!("dev step {}", if secret { format!("{name}:…") } else { step.clone() });
                let ok = match name {
                    "open" => {
                        if first_open {
                            first_open = false;
                            Ok(())
                        } else {
                            let p = PathBuf::from(arg);
                            this.update(cx, |this, cx| {
                                this.dev.first_sharp = false;
                                this.open_path(p, Instant::now(), cx)
                            })
                        }
                    }
                    "wait" => {
                        let ms = arg.parse().unwrap_or(500);
                        cx.background_executor().timer(Duration::from_millis(ms)).await;
                        Ok(())
                    }
                    "sharp" => {
                        wait_sharp(&this, cx, Duration::from_secs(20)).await;
                        Ok(())
                    }
                    "page" => {
                        let n: usize = arg.parse().unwrap_or(1);
                        this.update(cx, |this, cx| {
                            if let Some(v) = this.doc.viewer.as_mut() {
                                v.go_to_page(n.saturating_sub(1), false);
                                v.pump(&mut this.engine);
                            }
                            cx.notify();
                        })
                    }
                    "at" => {
                        let f: f64 = arg.parse().unwrap_or(0.5);
                        this.update(cx, |this, cx| {
                            if let Some(v) = this.doc.viewer.as_mut() {
                                let y = v.max_y() * f;
                                v.jump_to(y);
                                v.pump(&mut this.engine);
                            }
                            cx.notify();
                        })
                    }
                    "zoom" => {
                        let pct: f64 = arg.parse().unwrap_or(100.);
                        this.update(cx, |this, cx| {
                            if let Some(v) = this.doc.viewer.as_mut() {
                                let (w, h) = (v.view_w / 2., v.view_h / 2.);
                                v.zoom_to(pct / 100. * BASE_ZOOM, w, h, ZoomMode::Free);
                                // A jump, like a key press: no gesture to wait out
                                v.zoom_ended();
                                v.pump(&mut this.engine);
                            }
                            cx.notify();
                        })
                    }
                    "fit" => {
                        this.update(cx, |this, cx| {
                            if let Some(v) = this.doc.viewer.as_mut() {
                                v.set_mode(if arg == "page" { ZoomMode::FitPage } else { ZoomMode::FitWidth });
                                v.pump(&mut this.engine);
                            }
                            cx.notify();
                        })
                        .ok();
                        // The zoom eases there: on once it has
                        for _ in 0..60 {
                            cx.background_executor().timer(Duration::from_millis(16)).await;
                            if !this.update(cx, |this, _| this.doc.viewer.as_ref().is_some_and(|v| v.animating())).unwrap_or(false) {
                                break;
                            }
                        }
                        Ok(())
                    }
                    "hud" => this.update(cx, |this, cx| {
                        this.hud = !this.hud;
                        cx.notify();
                    }),
                    "fling" => {
                        fling(&this, cx, arg).await;
                        Ok(())
                    }
                    "pinch" => {
                        pinch(&this, cx, arg).await;
                        Ok(())
                    }
                    "freeze" | "thaw" => this.update(cx, |this, _| {
                        let sig = if name == "freeze" { libc::SIGSTOP } else { libc::SIGCONT };
                        for pid in this.engine.pids() {
                            // SAFETY: a signal to our own worker process
                            unsafe { libc::kill(pid as libc::pid_t, sig) };
                        }
                    }),
                    "waitfor" => {
                        let start = Instant::now();
                        while start.elapsed() < Duration::from_secs(30) && !std::path::Path::new(arg).exists() {
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        Ok(())
                    }
                    "savestop" | "savego" | "savekill" => this.update(cx, |this, _| {
                        let signal = match name {
                            "savestop" => libc::SIGSTOP,
                            "savego" => libc::SIGCONT,
                            _ => libc::SIGKILL,
                        };
                        for pid in this.engine.saver_pids() {
                            // SAFETY: a signal to our own worker process
                            unsafe { libc::kill(pid as libc::pid_t, signal) };
                        }
                    }),
                    "stats" => this.update(cx, |this, _| {
                        let v = this.doc.viewer.as_ref();
                        bench_line(format!(
                            "{{\"kind\":\"stats\",\"respawns\":{},\"in_flight\":{},\"sharp\":{},\"zoom_pct\":{:.0}}}",
                            this.engine.respawns,
                            v.map_or(0, |v| v.inflight()),
                            v.is_some_and(|v| v.all_sharp()),
                            v.map_or(0., |v| v.zoom_percent())
                        ));
                    }),
                    "close" => this.update(cx, |this, cx| this.close_tab(this.doc.id, cx)),
                    "closetab" => this.update(cx, |this, cx| this.close_front(cx)),
                    "tab" => this.update(cx, |this, cx| match arg {
                        "next" => this.step_tab(1, cx),
                        "prev" => this.step_tab(-1, cx),
                        n => this.nth_tab(n.parse::<usize>().unwrap_or(1).saturating_sub(1), cx),
                    }),
                    "tabtime" => {
                        tab_time(&this, cx, arg.parse::<usize>().unwrap_or(1).saturating_sub(1)).await;
                        Ok(())
                    }
                    "tabmove" => this.update(cx, |this, cx| {
                        let (from, to) = arg.split_once(':').unwrap_or((arg, "1"));
                        let n = |s: &str| s.parse::<usize>().unwrap_or(1).saturating_sub(1);
                        this.move_tab(n(from), n(to), cx);
                    }),
                    "tabmenu" => this.update_in(cx, |this, window, cx| this.toggle_tab_menu(window, cx)),
                    "tabs" => this.update(cx, |this, cx| bench_line(this.tabs_line(cx))),
                    "openmany" => this.update(cx, |this, cx| {
                        this.dev.first_sharp = false;
                        this.open_paths(arg.split('|').map(PathBuf::from).collect(), Instant::now(), cx)
                    }),
                    "password" | "passwordgo" => {
                        // Once it's asked for
                        for _ in 0..1000 {
                            if this.update(cx, |this, _| this.doc.unlock.is_some()).unwrap_or(true) {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(10)).await;
                        }
                        let typed = this.update_in(cx, |this, window, cx| {
                            let input = this.doc.unlock.as_ref().map(|u| u.input.clone());
                            if let Some(i) = &input {
                                i.update(cx, |s, cx| s.set_value(arg.to_string(), window, cx));
                                this.try_password(cx);
                            }
                            input.is_some()
                        });
                        // Until it's opened, or refused
                        let tries = if name == "password" { 400 } else { 0 };
                        for _ in 0..tries {
                            cx.background_executor().timer(Duration::from_millis(10)).await;
                            if !this.update(cx, |this, _| this.doc.unlock.as_ref().is_some_and(|u| u.busy())).unwrap_or(false) {
                                break;
                            }
                        }
                        typed.map(|_| ())
                    }
                    "unlockstat" => this.update(cx, |this, cx| bench_line(this.unlock_line(cx))),
                    "panel" => this.update(cx, |this, cx| {
                        let (name, now) = arg.strip_suffix('!').map_or((arg, false), |n| (n, true));
                        match crate::panels::Panel::parse(name) {
                            Some(p) => {
                                if !(this.doc.sidebar.open && this.doc.sidebar.panel == p) {
                                    this.doc.sidebar.show(Some(p), !now);
                                }
                            }
                            None => this.doc.sidebar.set_open(false, !now),
                        }
                        cx.notify();
                    }),
                    // The toolbar's sidebar button, as a click does it
                    "sidebarbutton" => this.update(cx, |this, cx| this.show_panel(None, true, cx)),
                    "slide" => {
                        slide(&this, cx, arg).await;
                        Ok(())
                    }
                    "motion" => {
                        motion(&this, cx, arg).await;
                        Ok(())
                    }
                    "night" => this.update(cx, |this, cx| this.toggle_night(cx)),
                    // The side panel's scrollbar showing, as on hover (renders have no pointer)
                    "bars" => this.update(cx, |this, cx| {
                        this.doc.sidebar.hover = true;
                        cx.notify();
                    }),
                    "bookmark" => this.update(cx, |this, cx| this.toggle_bookmark(None, cx)),
                    "jump" => {
                        let n: usize = arg.parse().unwrap_or(1);
                        this.update(cx, |this, cx| this.with_viewer(cx, |v| v.go_to_page_remembering(n.saturating_sub(1))))
                    }
                    "follow" => {
                        let start = Instant::now();
                        loop {
                            let done = this
                                .update(cx, |this, cx| {
                                    let link = this.doc.viewer.as_ref().and_then(|v| v.visible_links().0);
                                    match link {
                                        Some(l) => {
                                            this.follow_link(l, cx);
                                            true
                                        }
                                        None => false,
                                    }
                                })
                                .unwrap_or(true);
                            if done || start.elapsed() > Duration::from_secs(3) {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        Ok(())
                    }
                    "hoverlink" => {
                        let n: usize = arg.parse().unwrap_or(0);
                        let start = Instant::now();
                        loop {
                            let done = this
                                .update(cx, |this, cx| {
                                    let hit = this.doc.viewer.as_ref().and_then(|v| v.nth_visible_link(n));
                                    let found = hit.is_some();
                                    this.hover_link = hit.map(|(p, l, _)| (p, l));
                                    cx.notify();
                                    found
                                })
                                .unwrap_or(true);
                            if done || start.elapsed() > Duration::from_secs(3) {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        Ok(())
                    }
                    "back" | "forward" => this.update(cx, |this, cx| {
                        this.with_viewer(cx, |v| {
                            v.go_back(name == "back");
                        })
                    }),
                    "where" => this.update(cx, |this, cx| {
                        // The side panel as shown (0 when hidden; narrower than panel_w when the
                        // window can't fit it)
                        let side_w = this.doc.sidebar.width(Instant::now(), cx);
                        let v = this.doc.viewer.as_ref();
                        bench_line(format!(
                            "{{\"kind\":\"where\",\"file\":{:?},\"page\":{},\"zoom_pct\":{:.0},\"panel\":{:?},\"bookmarks\":{},\"night\":{},\"links_in_view\":{},\"outline\":{},\"panel_w\":{},\"side_w\":{:.0},\"ask_w\":{},\"view\":{:?},\"visible\":[{},{}]}}",
                            v.map_or(String::new(), |v| v.title.to_string()),
                            v.map_or(0, |v| v.current_page() + 1),
                            v.map_or(0., |v| v.zoom_percent()),
                            this.doc.sidebar.remembered().unwrap_or_default(),
                            this.doc.bookmarks.len(),
                            this.night,
                            v.map_or(0, |v| v.visible_links().1),
                            v.and_then(|v| v.outline.as_ref()).map_or(0, |o| o.len()),
                            this.doc.sidebar.panel_w,
                            side_w,
                            this.doc.ask.w,
                            v.map_or(String::new(), |v| v.view_name()),
                            v.map_or(0, |v| v.visible_pages().start + 1),
                            v.map_or(0, |v| v.visible_pages().end),
                        ));
                    }),
                    "find" => this.update_in(cx, |this, window, cx| {
                        this.open_find(window, cx);
                        if !arg.is_empty() {
                            this.set_find_text(arg, window, cx);
                        }
                    }),
                    "findnext" | "findprev" => this.update(cx, |this, cx| this.find_step(name == "findnext", cx)),
                    "findcase" => this.update(cx, |this, cx| {
                        let on = this.doc.find.as_ref().is_some_and(|f| !f.case);
                        this.set_find_option(Some(on), None, cx)
                    }),
                    "findword" => this.update(cx, |this, cx| {
                        let on = this.doc.find.as_ref().is_some_and(|f| !f.word);
                        this.set_find_option(None, Some(on), cx)
                    }),
                    "closefind" => this.update_in(cx, |this, window, cx| this.close_find(window, cx)),
                    "findstat" => this.update(cx, |this, _| find_line(this)),
                    // What the reader is being told now (`kind: "message"`, text null if nothing)
                    "message" => this.update(cx, |this, _| {
                        let text = this.message.as_ref().map(|m| m.text.to_string());
                        bench_line(format!("{{\"kind\":\"message\",\"document\":{},\"text\":{}}}", this.doc.viewer.is_some(), text.map_or("null".into(), |t| format!("{t:?}"))));
                    }),
                    // Stop the index asking for more pages (the chunks out still finish)
                    "indexpause" => this.update(cx, |this, _| {
                        if let Some(v) = this.doc.viewer.as_mut() {
                            v.index.paused = true;
                        }
                    }),
                    "findwait" => {
                        let limit = Duration::from_secs(arg.parse().unwrap_or(30));
                        let start = Instant::now();
                        while start.elapsed() < limit {
                            let done = this.update(cx, |this, _| this.doc.find.as_ref().is_none_or(|f| f.done_ms.is_some())).unwrap_or(true);
                            if done {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(10)).await;
                        }
                        this.update(cx, |this, _| find_line(this))
                    }
                    "seltext" => {
                        let mut parts = arg.splitn(3, ':');
                        let page = parts.next().and_then(|p| p.parse::<usize>().ok()).unwrap_or(1).saturating_sub(1);
                        let from = parts.next().unwrap_or("").to_string();
                        let to = parts.next().map(str::to_string);
                        if wait_text(&this, cx, page).await {
                            this.update_in(cx, |this, window, cx| {
                                let a = text_point(this, page, &from, false);
                                let b = text_point(this, page, to.as_deref().unwrap_or(&from), true);
                                match (a, b) {
                                    (Some(a), Some(b)) => {
                                        if this.markup_press(a.0, a.1, window, cx) {
                                            this.markup_release(window, cx);
                                            return;
                                        }
                                        this.text_press(a.0, a.1, 1, false, cx);
                                        this.text_drag((a.0 + b.0) / 2., (a.1 + b.1) / 2., cx);
                                        this.text_drag(b.0, b.1, cx);
                                        this.text_release(cx);
                                    }
                                    _ => log::warn!("dev: {from:?} / {to:?} not on page {}", page + 1),
                                }
                            })
                        } else {
                            Ok(())
                        }
                    }
                    "drag" => {
                        let n: Vec<f64> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        if n.len() == 4 {
                            this.update(cx, |this, cx| {
                                this.text_press(n[0], n[1], 1, false, cx);
                                this.text_drag((n[0] + n[2]) / 2., (n[1] + n[3]) / 2., cx);
                                this.text_drag(n[2], n[3], cx);
                                this.text_release(cx);
                            })
                        } else {
                            Ok(())
                        }
                    }
                    // Press, drag to a point (default: just past the canvas's bottom edge) and
                    // hold there before letting go, as a reader selecting past the view does
                    "draghold" => {
                        let n: Vec<f64> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        let (x0, y0, ms) = (n.first().copied().unwrap_or(200.), n.get(1).copied().unwrap_or(200.), n.get(2).copied().unwrap_or(1000.));
                        this.update(cx, |this, cx| {
                            let h = this.doc.viewer.as_ref().map_or(600., |v| v.view_h);
                            let (x1, y1) = (n.get(3).copied().unwrap_or(x0), n.get(4).copied().unwrap_or(h + 30.));
                            this.text_press(x0, y0, 1, false, cx);
                            this.text_drag((x0 + x1) / 2., (y0 + y1) / 2., cx);
                            this.text_drag(x1, y1, cx);
                        })
                        .ok();
                        cx.background_executor().timer(Duration::from_millis(ms as u64)).await;
                        this.update(cx, |this, cx| this.text_release(cx))
                    }
                    "shiftclick" => {
                        let n: Vec<f64> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        this.update(cx, |this, cx| {
                            this.text_press(n[0], n[1], 1, true, cx);
                            this.text_release(cx);
                        })
                    }
                    "click" => {
                        let n: Vec<f64> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        let clicks = n.get(2).map_or(1, |c| *c as usize);
                        this.update(cx, |this, cx| {
                            this.text_press(n[0], n[1], clicks, false, cx);
                            this.text_release(cx);
                        })
                    }
                    "extend" => {
                        let (dir, n) = arg.split_once(':').map_or((arg, 1), |(d, n)| (d, n.parse().unwrap_or(1)));
                        let dir = match dir {
                            "left" => folio_core::select::Step::Left,
                            "up" => folio_core::select::Step::Up,
                            "down" => folio_core::select::Step::Down,
                            _ => folio_core::select::Step::Right,
                        };
                        this.update(cx, |this, cx| {
                            for _ in 0..n {
                                this.extend_selection(dir, cx);
                            }
                        })
                    }
                    "selectall" => this.update(cx, |this, cx| this.select_all(cx)),
                    "copy" => {
                        let start = Instant::now();
                        this.update(cx, |this, cx| {
                            this.doc.text.copied = None;
                            this.copy_selection(cx)
                        })
                        .ok();
                        while start.elapsed() < Duration::from_secs(30) {
                            let done = this.update(cx, |this, _| !this.copy_pending()).unwrap_or(true);
                            if done {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(10)).await;
                        }
                        this.update(cx, |this, _| {
                            let text = this.doc.text.copied.clone().unwrap_or_default();
                            bench_line(format!(
                                "{{\"kind\":\"copy\",\"chars\":{},\"lines\":{},\"ms\":{:.1}}}",
                                text.chars().count(),
                                text.lines().count(),
                                start.elapsed().as_secs_f64() * 1000.
                            ));
                            if let Some(out) = kiln_core::env::path("FOLIO_COPY_OUT") {
                                let _ = std::fs::write(out, text);
                            }
                        })
                    }
                    "menu" => {
                        let (page, word) = arg.split_once(':').unwrap_or(("1", arg));
                        let page = page.parse::<usize>().unwrap_or(1).saturating_sub(1);
                        if wait_text(&this, cx, page).await {
                            let word = word.to_string();
                            this.update(cx, |this, cx| {
                                if let (Some(a), Some(b)) = (text_point(this, page, &word, false), text_point(this, page, &word, true)) {
                                    let (x, y) = ((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
                                    let (ox, oy) = this.pages_origin();
                                    this.open_menu(point(px(x as f32 + ox), px(y as f32 + oy)), x, y, cx);
                                }
                            })
                        } else {
                            Ok(())
                        }
                    }
                    "paged" => this.update(cx, |this, cx| this.set_paged(arg != "off", cx)),
                    "spread" => this.update(cx, |this, cx| this.set_spread(folio_core::layout::Spread::parse(arg).unwrap_or_default(), cx)),
                    "rotate" => this.update(cx, |this, cx| this.rotate(if arg == "left" { -1 } else { 1 }, cx)),
                    "turn" => this.update(cx, |this, cx| this.step_page(arg.parse().unwrap_or(1), cx)),
                    "present" => this.update_in(cx, |this, window, cx| {
                        if arg == "chrome" {
                            // Its controls stay (a picture of them)
                            if let Some(p) = this.present.as_mut() {
                                p.chrome_until = Instant::now() + Duration::from_secs(120);
                            }
                            cx.notify();
                        } else {
                            this.toggle_present(window, cx)
                        }
                    }),
                    // The pointer on the scrollbar at a fraction of its height (the scrubber)
                    "scrub" => this.update(cx, |this, cx| {
                        let h = this.doc.viewer.as_ref().map_or(0., |v| v.view_h);
                        this.hover_bar = true;
                        this.scrub_y = Some(arg.parse::<f64>().unwrap_or(0.5) * h);
                        this.show_bar(cx);
                        cx.notify();
                    }),
                    // The scrollbar and the page indicator stay (a picture of them)
                    "holdbar" => this.update(cx, |this, cx| {
                        this.bar_until = Some(Instant::now() + Duration::from_secs(120));
                        cx.notify();
                    }),
                    // As if a file were dragged over the window (a picture of the highlight)
                    "drophover" => this.update(cx, |this, cx| {
                        this.drop_hover = arg != "off";
                        cx.notify();
                    }),
                    // The toolbar's Open button, as if clicked (the menu, or the chooser with no
                    // recent documents); `filemenustat` writes it (`kind: "filemenu"`)
                    "filemenu" => this.update_in(cx, |this, window, cx| this.toggle_file_menu(40., window, cx)),
                    "filemenustat" => this.update(cx, |this, _| {
                        bench_line(format!(
                            "{{\"kind\":\"filemenu\",\"open\":{},\"recents\":{:?}}}",
                            this.file_menu.is_some(),
                            this.recent_names()
                        ));
                    }),
                    "recent" => this.update(cx, |this, cx| this.open_recent(arg.parse().unwrap_or(0), cx)),
                    "savecopy" => this.update_in(cx, |this, window, cx| this.save_copy(window, cx)),
                    "viewmenu" => this.update(cx, |this, cx| {
                        this.view_menu = Some(point(px(640.), kiln_ui::px(crate::app::TOOLBAR_H + 4.)));
                        cx.notify();
                    }),
                    "settings" => this.update_in(cx, |this, window, cx| this.open_settings(arg == "ai", window, cx)),
                    "closesettings" => this.update_in(cx, |this, window, cx| this.close_settings(window, cx)),
                    "aikey" => {
                        let key = arg.to_string();
                        this.update_in(cx, |this, window, cx| {
                            this.open_settings(true, window, cx);
                            this.settings_type_key(&key, window, cx);
                            this.ai_connect(window, cx);
                        })
                        .ok();
                        // What Settings says while it works, each message once, in order
                        let mut said: Vec<&'static str> = Vec::new();
                        let start = Instant::now();
                        while start.elapsed() < Duration::from_secs(15) {
                            let busy = this.update(cx, |this, _| this.ai.settings.as_ref().and_then(|s| s.busy)).ok().flatten();
                            let Some(busy) = busy else { break };
                            if said.last() != Some(&busy) {
                                said.push(busy);
                            }
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        this.update(cx, |this, _| {
                            let msg = this.ai.settings.as_ref().and_then(|s| s.msg.clone());
                            let store = this.ai.store.as_ref().map_or(String::new(), |s| s.name.clone());
                            bench_line(format!(
                                "{{\"kind\":\"aikey\",\"connected\":{},\"message\":{},\"busy\":{said:?},\"store\":{store:?}}}",
                                this.ai.connected,
                                msg.map_or("null".into(), |(m, bad)| format!("{{\"text\":{m:?},\"problem\":{bad}}}"))
                            ));
                        })
                    }
                    "disconnect" => {
                        this.update(cx, |this, cx| this.ai_disconnect(cx)).ok();
                        cx.background_executor().timer(Duration::from_millis(300)).await;
                        Ok(())
                    }
                    "model" => this.update(cx, |this, cx| this.set_model(arg, cx)),
                    "signin" => this.update(cx, |this, cx| {
                        bench_line(format!("{{\"kind\":\"signinstart\",\"t\":{:.3}}}", unix_now()));
                        let how = match arg {
                            "another" => crate::signin::How::Another,
                            "allow" => crate::signin::How::AllowPlan,
                            _ => crate::signin::How::Continue,
                        };
                        this.ai_sign_in(how, cx)
                    }),
                    // Copy Page as Image; waits for it, then writes `kind: "copyimage"` with what the
                    // reader was told
                    "copyimage" => {
                        this.update(cx, |this, cx| this.copy_page_image(cx)).ok();
                        let start = Instant::now();
                        while start.elapsed() < Duration::from_secs(10) {
                            if this.update(cx, |this, _| this.copied_image.is_some()).unwrap_or(true) {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(10)).await;
                        }
                        this.update(cx, |this, _| bench_line(format!("{{\"kind\":\"copyimage\",\"said\":{:?}}}", this.copied_image.clone().unwrap_or_default())))
                    }
                    "signincancel" => this.update(cx, |this, cx| {
                        bench_line(format!("{{\"kind\":\"signincancel\",\"t\":{:.3}}}", unix_now()));
                        this.ai_sign_in_cancel(cx)
                    }),
                    "signinwait" | "signout" => {
                        if name == "signout" {
                            this.update(cx, |this, cx| this.ai_sign_out(cx)).ok();
                        }
                        let limit = Duration::from_secs(arg.parse().unwrap_or(30));
                        let start = Instant::now();
                        while start.elapsed() < limit {
                            let busy = this.update(cx, |this, _| this.ai.chatgpt.signing_in.is_some() || this.ai.chatgpt.busy.is_some()).unwrap_or(false);
                            if !busy {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(5)).await;
                        }
                        bench_line(format!("{{\"kind\":\"signinwaited\",\"t\":{:.3}}}", unix_now()));
                        this.update(cx, |this, _| bench_line(this.ai_state_line()))
                    }
                    "signinstate" => this.update(cx, |this, _| bench_line(this.ai_state_line())),
                    "gotit" => this.update(cx, |this, cx| this.ai_welcome_done(cx)),
                    "provider" => this.update(cx, |this, cx| {
                        this.ai_set_provider(if arg == "key" { crate::signin::Provider::Key } else { crate::signin::Provider::Plan }, cx)
                    }),
                    "planmodel" => this.update(cx, |this, cx| this.set_plan_model(arg, cx)),
                    // the model switcher opened where a click on it would open it
                    "modelmenu" => this.update_in(cx, |this, window, cx| this.toggle_model_menu(window, cx)),
                    "keysettings" => this.update_in(cx, |this, window, cx| this.open_settings_key(window, cx)),
                    "ask" => this.update_in(cx, |this, window, cx| this.ask_about_selection(window, cx)),
                    "asktext" => {
                        let q = arg.to_string();
                        this.update_in(cx, |this, window, cx| this.ask_type(&q, window, cx))
                    }
                    "askq" => {
                        let q = arg.to_string();
                        this.update_in(cx, |this, window, cx| {
                            this.ask_type(&q, window, cx);
                            this.ask_send(window, cx);
                        })
                    }
                    "askstop" => this.update(cx, |this, cx| {
                        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0., |d| d.as_secs_f64());
                        this.ask_stop(cx);
                        bench_line(format!("{{\"kind\":\"askstop\",\"t\":{t:.3}}}"));
                    }),
                    // As a click in the Ask field would
                    "askfocus" => this.update_in(cx, |this, window, cx| {
                        if let Some((i, _)) = &this.doc.ask.input {
                            i.update(cx, |s, cx| s.focus(window, cx));
                        }
                    }),
                    // Scroll the thread that far down (0 the top, 1 the end), as the wheel would
                    "askscroll" => {
                        let f: f32 = arg.parse().unwrap_or(1.);
                        this.update(cx, |this, cx| {
                            let s = &this.doc.ask.scroll;
                            let max = s.max_offset().y;
                            s.set_offset(gpui_kit::point(gpui_kit::px(0.), -max * f.clamp(0., 1.)));
                            this.doc.ask.follow = f >= 1.;
                            this.redraw_thread(cx);
                            cx.notify();
                        })
                    }
                    // The Ask panel this wide (pt), as its edge dragged there
                    "askwidth" => {
                        let w: f32 = arg.parse().unwrap_or(380.);
                        this.update(cx, |this, cx| {
                            this.doc.ask.w = w;
                            cx.notify();
                        })
                    }
                    "asknew" => this.update_in(cx, |this, window, cx| this.ask_new_thread(window, cx)),
                    "chats" => this.update_in(cx, |this, window, cx| this.open_history(window, cx)),
                    "chatsq" => {
                        let q = arg.to_string();
                        this.update_in(cx, |this, window, cx| {
                            if let Some(h) = &this.doc.ask.history {
                                h.input.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                            }
                            // (Setting it isn't a change the field reports, as typing is)
                            this.history_changed(cx);
                        })
                    }
                    "chat" => {
                        let i: usize = arg.parse().unwrap_or(0);
                        this.update_in(cx, |this, window, cx| this.open_chat(i, window, cx))
                    }
                    "chatsstate" => this.update(cx, |this, _| bench_line(this.chats_state_line())),
                    "askclose" => this.update_in(cx, |this, window, cx| this.close_ask(window, cx)),
                    "askstate" => this.update(cx, |this, _| bench_line(this.ask_state_line())),
                    // Where the thread is scrolled, as last laid out: how far down, how far it
                    // can go, and whether it follows the newest words
                    "askview" => this.update(cx, |this, _| {
                        let p = &this.doc.ask;
                        let (y, max) = (-f32::from(p.scroll.offset().y), f32::from(p.scroll.max_offset().y));
                        bench_line(format!("{{\"kind\":\"askview\",\"y\":{y:.1},\"max\":{max:.1},\"follow\":{}}}", p.follow));
                    }),
                    // The last answer's box, in window points (check-copy drags over it for real)
                    "answerbox" => this.update(cx, |this, _| {
                        let b = this.ai.answer_painted.borrow().as_ref().map(|(b, _)| *b);
                        bench_line(match b {
                            Some(b) => format!(
                                "{{\"kind\":\"answerbox\",\"x\":{:.1},\"y\":{:.1},\"w\":{:.1},\"h\":{:.1}}}",
                                f32::from(b.origin.x),
                                f32::from(b.origin.y),
                                f32::from(b.size.width),
                                f32::from(b.size.height)
                            ),
                            None => "{\"kind\":\"answerbox\",\"x\":null}".into(),
                        })
                    }),
                    // Where each display formula was last painted (window points)
                    "displaybox" => this.update(cx, |_, _| {
                        let boxes: Vec<String> = crate::texmath::displays_painted()
                            .iter()
                            .map(|(b, tex)| format!("{{\"x\":{:.1},\"y\":{:.1},\"w\":{:.1},\"h\":{:.1},\"tex\":{:?}}}", f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height), tex))
                            .collect();
                        bench_line(format!("{{\"kind\":\"displaybox\",\"boxes\":[{}]}}", boxes.join(",")));
                    }),
                    "retrystate" => this.update(cx, |this, _| {
                        let seen = this.ai.retry_painted.borrow().clone();
                        bench_line(match seen {
                            Some((b, label)) => format!(
                                "{{\"kind\":\"retry\",\"label\":{:?},\"x\":{:.1},\"y\":{:.1},\"w\":{:.1},\"h\":{:.1}}}",
                                label.as_ref(),
                                f32::from(b.origin.x),
                                f32::from(b.origin.y),
                                f32::from(b.size.width),
                                f32::from(b.size.height)
                            ),
                            None => "{\"kind\":\"retry\",\"label\":null}".into(),
                        })
                    }),
                    "mathstat" => {
                        let m = crate::texmath::stats();
                        bench_line(format!(
                            "{{\"kind\":\"math\",\"drawn\":{},\"failed\":{},\"drawing\":{},\"painted\":{},\"unpainted\":{:?},\"source\":{}}}",
                            m.drawn, m.failed, m.drawing, m.painted, m.unpainted, m.source
                        ));
                        Ok(())
                    }
                    "mathboxes" => {
                        // Where each inline formula was painted, in device pixels (check-baseline)
                        let boxes = crate::texmath::boxes()
                            .into_iter()
                            .map(|(tex, b)| format!("{{\"tex\":{tex:?},\"left\":{},\"top\":{},\"width\":{},\"height\":{},\"baseline\":{}}}", b.left, b.top, b.width, b.height, b.baseline))
                            .collect::<Vec<_>>();
                        bench_line(format!("{{\"kind\":\"mathboxes\",\"boxes\":[{}]}}", boxes.join(",")));
                        Ok(())
                    }
                    "askwait" | "askstream" => {
                        let limit = Duration::from_secs(arg.parse().unwrap_or(30));
                        let start = Instant::now();
                        let first = name == "askstream";
                        while start.elapsed() < limit {
                            let done = this
                                .update(cx, |this, _| {
                                    let t = this.doc.ask.turns.last();
                                    if first {
                                        t.is_some_and(|t| !t.turn.answer.is_empty()) || !this.doc.ask.running()
                                    } else {
                                        !this.doc.ask.running()
                                    }
                                })
                                .unwrap_or(true);
                            if done {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(10)).await;
                        }
                        this.update(cx, |this, _| bench_line(this.ask_state_line()))
                    }
                    "askcopy" => this.update(cx, |this, cx| {
                        let n = this.doc.ask.turns.len();
                        if n > 0 {
                            this.ask_copy(n - 1, cx);
                        }
                        let text = this.doc.text.copied.clone().unwrap_or_default();
                        bench_line(format!("{{\"kind\":\"copy\",\"chars\":{}}}", text.chars().count()));
                        if let Some(out) = kiln_core::env::path("FOLIO_COPY_OUT") {
                            let _ = std::fs::write(out, text);
                        }
                    }),
                    "cite" => this.update(cx, |this, cx| {
                        let n = arg.parse().unwrap_or(0);
                        match this.first_citation(n) {
                            Some(url) => this.ask_follow(&url, cx),
                            None => log::warn!("dev: no citation {n}"),
                        }
                    }),
                    "pill" => this.update(cx, |this, cx| {
                        let shows = this.ask_pill(cx).is_some();
                        let form = this.pill_place().filter(|_| shows).map_or("null".into(), |(_, _, k)| format!("\"{k:?}\""));
                        bench_line(format!("{{\"kind\":\"pill\",\"visible\":{shows},\"form\":{form}}}"));
                    }),
                    // Real key events: xdotool sends them through the X server (XTEST) to the
                    // focused window, as a keyboard would, so key bindings and text input are
                    // tested the way a reader types
                    "xtype" | "xkey" => {
                        let mut args: Vec<String> = vec![if name == "xtype" { "type" } else { "key" }.into(), "--delay".into(), "25".into()];
                        if name == "xtype" {
                            args.push("--".into());
                            args.push(arg.to_string());
                        } else {
                            args.extend(arg.split_whitespace().map(str::to_string));
                        }
                        let status = cx.background_executor().spawn(async move { std::process::Command::new("xdotool").args(&args).status() }).await;
                        if !status.as_ref().is_ok_and(|s| s.success()) {
                            log::warn!("dev: xdotool failed ({status:?})");
                        }
                        // Let the events arrive and be handled
                        cx.background_executor().timer(Duration::from_millis(250)).await;
                        Ok(())
                    }
                    // Keys dispatched to the window as if typed (no X server in between)
                    "key" => cx.update(|window, cx| {
                        for k in arg.split_whitespace() {
                            // (parse wants a 'static string, as the keymap's are)
                            let k: &'static str = Box::leak(k.to_string().into_boxed_str());
                            match gpui_kit::Keystroke::parse(k) {
                                Ok(ks) => {
                                    window.dispatch_keystroke(ks, cx);
                                }
                                Err(e) => log::warn!("dev: bad key {k}: {e:?}"),
                            }
                        }
                    }),
                    "fields" => this.update(cx, |this, cx| bench_line(this.fields_line(cx))),
                    "markup" => this.update_in(cx, |this, window, cx| this.toggle_markup(window, cx)),
                    "tool" => this.update(cx, |this, cx| {
                        use crate::marking::DrawKind;
                        use crate::markup::Tool;
                        use folio_core::marks::{MarkKind, ShapeKind};
                        let tool = match arg {
                            "text" => Tool::Text,
                            "sign" => Tool::Sign,
                            "highlight" => Tool::Mark(MarkKind::Highlight),
                            "underline" => Tool::Mark(MarkKind::Underline),
                            "strike" => Tool::Mark(MarkKind::Strike),
                            "pen" => Tool::Draw(DrawKind::Pen),
                            "rect" => Tool::Draw(DrawKind::Shape(ShapeKind::Rect)),
                            "oval" => Tool::Draw(DrawKind::Shape(ShapeKind::Oval)),
                            "line" => Tool::Draw(DrawKind::Shape(ShapeKind::Line)),
                            "arrow" => Tool::Draw(DrawKind::Shape(ShapeKind::Arrow)),
                            "note" => Tool::Note,
                            _ => Tool::Select,
                        };
                        this.doc.markup.menu = None;
                        this.set_tool(tool, cx);
                    }),
                    "mark" => this.update(cx, |this, cx| {
                        if let Some(k) = folio_core::marks::MarkKind::parse(arg) {
                            this.mark_selection(k, None, cx);
                        }
                    }),
                    "ink" => {
                        let n: Vec<f64> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        this.update_in(cx, |this, window, cx| {
                            let page = n[0] as usize - 1;
                            let pts: Vec<(f64, f64)> = n[1..].chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect();
                            this.doc.markup.menu = None;
                            this.set_tool(crate::markup::Tool::Draw(crate::marking::DrawKind::Pen), cx);
                            this.dev_stroke(page, &pts, window, cx);
                        })
                    }
                    "note" => {
                        let mut parts = arg.splitn(4, ':');
                        let page: usize = parts.next().and_then(|p| p.parse().ok()).unwrap_or(1);
                        let fx: f64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0.2);
                        let fy: f64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0.2);
                        let text = parts.next().unwrap_or("").replace('|', "\n");
                        this.update_in(cx, |this, window, cx| {
                            this.doc.markup.menu = None;
                            this.set_tool(crate::markup::Tool::Note, cx);
                            this.dev_markup_click(page - 1, fx, fy, window, cx);
                            this.dev_note_type(&text, window, cx);
                            this.end_note(window, cx);
                        })
                    }
                    "notetype" => this.update_in(cx, |this, window, cx| this.dev_note_type(&arg.replace('|', "\n"), window, cx)),
                    "endnote" => this.update_in(cx, |this, window, cx| this.end_note(window, cx)),
                    "restyle" => this.update(cx, |this, cx| this.dev_restyle(arg, cx)),
                    "stripmenu" => this.update(cx, |this, cx| match arg {
                        "mark" => this.mark_button(cx),
                        "draw" => this.draw_button(cx),
                        _ => {
                            this.doc.markup.menu = None;
                            cx.notify();
                        }
                    }),
                    "mclick" | "place" => {
                        let n: Vec<f64> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        if name == "place" {
                            this.update(cx, |this, _| this.doc.markup.tool = crate::markup::Tool::Sign).ok();
                        }
                        this.update_in(cx, |this, window, cx| {
                            this.dev_markup_click(n[0] as usize - 1, n[1], n[2], window, cx);
                        })
                    }
                    "mdrag" => {
                        let n: Vec<f64> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        this.update_in(cx, |this, window, cx| this.dev_markup_drag(n[0] as usize - 1, (n[1], n[2]), (n[3], n[4]), window, cx))
                    }
                    "textbox" => {
                        let mut parts = arg.splitn(4, ':');
                        let page: usize = parts.next().and_then(|p| p.parse().ok()).unwrap_or(1);
                        let fx: f64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0.2);
                        let fy: f64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0.2);
                        let text = parts.next().unwrap_or("").replace('|', "\n");
                        this.update_in(cx, |this, window, cx| {
                            this.doc.markup.tool = crate::markup::Tool::Text;
                            this.dev_markup_click(page - 1, fx, fy, window, cx);
                            this.dev_type(&text, window, cx);
                            this.end_text(window, cx);
                        })
                    }
                    "mtype" => this.update_in(cx, |this, window, cx| this.dev_type(&arg.replace('|', "\n"), window, cx)),
                    "endtext" => this.update_in(cx, |this, window, cx| this.end_text(window, cx)),
                    "mselect" => {
                        let n: Vec<usize> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        this.update(cx, |this, cx| {
                            let nm = this.doc.markup.edits.items(n[0] as u32 - 1).get(n.get(1).copied().unwrap_or(0)).map(|i| i.nm.clone());
                            this.doc.markup.selected = nm;
                            cx.notify();
                        })
                    }
                    "style" => {
                        let n: Vec<f32> = arg.split(':').filter_map(|v| v.parse().ok()).collect();
                        this.update(cx, |this, cx| {
                            let color = n.get(1).and_then(|&i| folio_core::markup::COLORS.get(i as usize).copied());
                            this.markup_style(n.first().copied(), color, cx)
                        })
                    }
                    "undo" | "redo" => this.update_in(cx, |this, window, cx| this.markup_undo(name == "redo", window, cx)),
                    "delete" => this.update_in(cx, |this, window, cx| this.markup_delete(window, cx)),
                    "liftwait" => {
                        let start = Instant::now();
                        while start.elapsed() < Duration::from_secs(10) {
                            let done = this
                                .update(cx, |this, _| {
                                    this.lift_visible();
                                    this.doc.viewer.as_ref().is_some_and(|v| v.opened && v.visible_pages().all(|p| this.doc.markup.edits.is_lifted(p as u32)))
                                })
                                .unwrap_or(true);
                            if done {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        Ok(())
                    }
                    "signsheet" => this.update_in(cx, |this, window, cx| {
                        this.new_signature(window, cx);
                        if let Some(s) = this.doc.markup.sheet.as_mut() {
                            s.tab = match arg {
                                "type" => crate::sign::Tab::Type,
                                "image" => crate::sign::Tab::Image,
                                _ => crate::sign::Tab::Draw,
                            };
                        }
                        cx.notify();
                    }),
                    "sigtyped" | "sigdrawn" | "sigimage" => {
                        this.update_in(cx, |this, window, cx| {
                            if this.doc.markup.sheet.is_none() {
                                this.new_signature(window, cx);
                            }
                            match name {
                                "sigtyped" => {
                                    if let Some(s) = this.doc.markup.sheet.as_mut() {
                                        s.tab = crate::sign::Tab::Type;
                                        let n = s.name.clone();
                                        n.update(cx, |n, cx| n.set_value(arg.to_string(), window, cx));
                                    }
                                }
                                "sigdrawn" => {
                                    if let Some(s) = this.doc.markup.sheet.as_mut() {
                                        s.tab = crate::sign::Tab::Draw;
                                        s.strokes = crate::sign::sample_strokes();
                                    }
                                }
                                _ => this.load_signature_image(PathBuf::from(arg), cx),
                            }
                            cx.notify();
                        })
                        .ok();
                        // A picture is read off the window's thread
                        let start = Instant::now();
                        while start.elapsed() < Duration::from_secs(10) {
                            let loading = this.update(cx, |this, _| this.doc.markup.sheet.as_ref().is_some_and(|s| s.loading)).unwrap_or(false);
                            if !loading {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        // (A picture Folio can't use leaves the sheet open, saying why)
                        if this.update(cx, |this, cx| this.doc.markup.sheet.as_ref().is_some_and(|s| s.art(cx).is_some())).unwrap_or(false) {
                            this.update_in(cx, |this, window, cx| this.add_signature(window, cx))
                        } else {
                            Ok(())
                        }
                    }
                    // The sheet filled in but not added (screenshots)
                    "sigstrokes" => this.update(cx, |this, cx| {
                        if let Some(s) = this.doc.markup.sheet.as_mut() {
                            s.tab = crate::sign::Tab::Draw;
                            s.strokes = crate::sign::sample_strokes();
                        }
                        cx.notify();
                    }),
                    "signame" => this.update_in(cx, |this, window, cx| {
                        if let Some(s) = this.doc.markup.sheet.as_mut() {
                            s.tab = crate::sign::Tab::Type;
                            let n = s.name.clone();
                            n.update(cx, |n, cx| n.set_value(arg.to_string(), window, cx));
                        }
                        cx.notify();
                    }),
                    "sigload" => this.update_in(cx, |this, window, cx| {
                        if this.doc.markup.sheet.is_none() {
                            this.new_signature(window, cx);
                        }
                        this.load_signature_image(PathBuf::from(arg), cx);
                    }),
                    "signmenu" => this.update_in(cx, |this, window, cx| this.toggle_sign_menu(window, cx)),
                    "sigpick" => this.update(cx, |this, cx| {
                        let i: usize = arg.parse().unwrap_or(0);
                        if let Some(s) = this.doc.markup.signatures.get(i) {
                            let (id, art) = (s.id, s.art.clone());
                            this.arm_signature(Some(id), art, cx);
                        }
                    }),
                    "save" => this.update_in(cx, |this, window, cx| this.save(None, window, cx)),
                    "saveas" => this.update(cx, |this, cx| this.save_to(PathBuf::from(arg), None, cx)),
                    "savewait" => {
                        let limit = Duration::from_secs_f64(arg.parse().unwrap_or(20.));
                        let start = Instant::now();
                        while start.elapsed() < limit {
                            if !this.update(cx, |this, _| this.doc.markup.saving.is_some()).unwrap_or(false) {
                                break;
                            }
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        Ok(())
                    }
                    "quitask" => this.update(cx, |this, cx| this.guard(crate::saving::Then::Quit, cx)),
                    // The system asking Folio to quit (macOS's Dock Quit or a logout come this
                    // way): whether it may go now (`kind: "quitsys"`); if so it does
                    "quitsys" => {
                        let now = crate::quit::system_asks();
                        bench_line(format!("{{\"kind\":\"quitsys\",\"now\":{now}}}"));
                        if now {
                            cx.update(|_, cx| cx.quit()).ok();
                        }
                        Ok(())
                    }
                    "answer" => this.update_in(cx, |this, window, cx| this.answer(arg, window, cx)),
                    "edits" => this.update(cx, |this, cx| bench_line(this.edits_line(cx))),
                    "updatecheck" => match this.update(cx, |this, cx| this.updates.as_ref().map(|updates| updates.read(cx).check_now(cx))) {
                        Ok(check) => {
                            if let Some(check) = check {
                                check.await;
                            }
                            Ok(())
                        }
                        Err(e) => Err(e),
                    },
                    "updatestat" => this.update(cx, |this, cx| bench_line(this.update_line(cx))),
                    "updatego" => this.update(cx, |this, cx| this.restart_into_update(cx)),
                    "quit" => {
                        this.update(cx, |this, _| this.save_place()).ok();
                        crate::quit::allow();
                        cx.update(|_, cx| cx.quit()).ok();
                        Ok(())
                    }
                    _ => {
                        log::warn!("unknown dev step {step}");
                        Ok(())
                    }
                };
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

async fn wait_sharp(this: &WeakEntity<FolioApp>, cx: &mut AsyncWindowContext, limit: Duration) -> Option<f64> {
    let start = Instant::now();
    loop {
        let done = this
            // Only looks: frames come from the app itself, as they would without this step
            .update(cx, |this, _| {
                this.doc.viewer.as_ref().is_some_and(|v| (v.opened && v.all_sharp() && !v.animating()) || v.error.is_some())
            })
            .unwrap_or(true);
        if done {
            return Some(start.elapsed().as_secs_f64() * 1000.);
        }
        if start.elapsed() > limit {
            log::warn!("dev: not sharp after {limit:?}");
            return None;
        }
        cx.background_executor().timer(Duration::from_millis(4)).await;
    }
}

/// Go to the `i`th tab (from 0) and measure it: when its first frame was drawn and how many
/// pages in it had nothing to show, and when every page was sharp
async fn tab_time(this: &WeakEntity<FolioApp>, cx: &mut AsyncWindowContext, i: usize) {
    let t = Instant::now();
    let Ok((frames, blanks)) = this.update(cx, |this, cx| {
        let p = this.perf.borrow();
        let at = (p.frames.frames_total, p.blank_frames);
        drop(p);
        this.nth_tab(i, cx);
        at
    }) else {
        return;
    };
    let switched = t.elapsed().as_secs_f64() * 1000.;
    let mut shown = -1.;
    while t.elapsed() < Duration::from_secs(5) {
        if this.update(cx, |this, _| this.perf.borrow().frames.frames_total > frames).unwrap_or(true) {
            shown = t.elapsed().as_secs_f64() * 1000.;
            break;
        }
        cx.background_executor().timer(Duration::from_millis(1)).await;
    }
    let first_blank = this.update(cx, |this, _| this.perf.borrow().blank_frames - blanks).unwrap_or(0);
    wait_sharp(this, cx, Duration::from_secs(20)).await;
    let sharp = t.elapsed().as_secs_f64() * 1000.;
    this.update(cx, |this, _| {
        let file = this.doc.viewer.as_ref().map(|v| v.title.to_string()).unwrap_or_default();
        let blank = this.perf.borrow().blank_frames - blanks;
        bench_line(format!(
            "{{\"kind\":\"switch\",\"file\":{file:?},\"switched_ms\":{switched:.1},\"shown_ms\":{shown:.1},\"first_blank\":{first_blank},\"blank\":{blank},\"sharp_ms\":{sharp:.1}}}"
        ));
    })
    .ok();
}

async fn fling(this: &WeakEntity<FolioApp>, cx: &mut AsyncWindowContext, arg: &str) {
    let mut parts = arg.split(':');
    let speed: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(20000.);
    let secs: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(4.);
    let ok = this.update(cx, |this, cx| {
        let now = Instant::now();
        let p = this.perf.borrow();
        let pages0 = this.doc.viewer.as_ref().map_or(0, |v| v.current_page());
        this.dev.fling = Some(Fling {
            speed,
            until: now + Duration::from_secs_f64(secs),
            last: now,
            dropped0: p.frames.dropped_total,
            frames0: p.frames.frames_total,
            blank0: p.blank_frames,
            gaps: Vec::new(),
            pages0,
        });
        drop(p);
        cx.notify();
    });
    if ok.is_err() {
        return;
    }
    // Collect the gaps between the fling's own frames (not the idle gap before it)
    let Ok(mut seen) = this.update(cx, |this, _| this.perf.borrow().frames.frames_total) else { return };
    loop {
        cx.background_executor().timer(Duration::from_millis(8)).await;
        let Ok(done) = this.update(cx, |this, _| {
            let p = this.perf.clone();
            let p = p.borrow();
            let f = this.dev.fling.as_mut().unwrap();
            let total = p.frames.frames_total;
            if total > seen {
                let g = p.frames.recent();
                let new = ((total - seen) as usize).min(g.len());
                f.gaps.extend(g[g.len() - new..].iter().filter(|(_, animating)| *animating).map(|(gap, _)| *gap));
                seen = total;
            }
            let v = this.doc.viewer.as_ref();
            Instant::now() >= f.until || v.is_some_and(|v| !v.opened || v.sy >= v.max_y() - 0.5)
        }) else {
            return;
        };
        if done {
            break;
        }
    }
    // Where it landed: pages already drawn sharp (the time is only swapping them in), or at
    // least one never drawn sharp in this look (the time includes rendering it)
    let Ok(Some((f, cached))) = this.update(cx, |this, cx| {
        cx.notify();
        let cached = this.doc.viewer.as_ref().is_some_and(|v| v.all_sharp());
        this.dev.fling.take().map(|f| (f, cached))
    }) else {
        return;
    };
    let settle = wait_sharp(this, cx, Duration::from_secs(15)).await;
    let _ = this.update(cx, |this, _| {
        let p = this.perf.borrow();
        let v = this.doc.viewer.as_ref();
        let gaps = folio_core::perf::summarize(&f.gaps);
        let period = p.frames.period_ms;
        let over = f.gaps.iter().filter(|g| **g > period * 1.5).count();
        let cpu: Vec<f32> = p.cpu.iter().rev().take((p.frames.frames_total - f.frames0) as usize).copied().collect();
        let cpu = folio_core::perf::summarize(&cpu);
        bench_line(format!(
            "{{\"kind\":\"fling\",\"cpu_p50\":{:.2},\"cpu_p95\":{:.2},\"file\":{:?},\"speed\":{speed},\"secs\":{secs},\"frames\":{},\"dropped\":{},\"gaps_over_1_5x\":{over},\"gap_p50\":{:.2},\"gap_p95\":{:.2},\"gap_max\":{:.2},\"blank_frames\":{},\"pages_from\":{},\"pages_to\":{},\"settle_to_sharp_ms\":{:.1},\"landing\":\"{}\"}}",
            cpu.p50,
            cpu.p95,
            v.map_or(String::new(), |v| v.title.to_string()),
            p.frames.frames_total - f.frames0,
            p.frames.dropped_total - f.dropped0,
            gaps.p50,
            gaps.p95,
            gaps.max,
            p.blank_frames - f.blank0,
            f.pages0 + 1,
            v.map_or(0, |v| v.current_page() + 1),
            settle.unwrap_or(-1.),
            if cached { "cached" } else { "fresh" },
        ));
    });
}

async fn pinch(this: &WeakEntity<FolioApp>, cx: &mut AsyncWindowContext, arg: &str) {
    let mut parts = arg.split(':');
    let factor: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(2.);
    let ms: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(400);
    let ok = this.update(cx, |this, cx| {
        let p = this.perf.borrow();
        let (blank0, dropped0) = (p.blank_frames, p.frames.dropped_total);
        drop(p);
        let Some(v) = this.doc.viewer.as_ref() else { return };
        this.dev.pinch = Some(Pinch {
            factor,
            start_zoom: v.layout.zoom,
            started: Instant::now(),
            dur: Duration::from_millis(ms),
            blank0,
            dropped0,
        });
        cx.notify();
    });
    if ok.is_err() {
        return;
    }
    cx.background_executor().timer(Duration::from_millis(ms + 20)).await;
    let Ok(Some(p)) = this.update(cx, |this, cx| {
        cx.notify();
        this.dev.pinch.take()
    }) else {
        return;
    };
    let settle = wait_sharp(this, cx, Duration::from_secs(15)).await;
    let _ = this.update(cx, |this, _| {
        let perf = this.perf.borrow();
        let zoom = this.doc.viewer.as_ref().map_or(0., |v| v.zoom_percent());
        bench_line(format!(
            "{{\"kind\":\"pinch\",\"factor\":{factor},\"ms\":{ms},\"zoom_pct\":{zoom:.0},\"dropped\":{},\"blank_frames\":{},\"sharp_after_ms\":{:.1}}}",
            perf.frames.dropped_total - p.dropped0,
            perf.blank_frames - p.blank0,
            settle.unwrap_or(-1.)
        ));
    });
}

async fn slide(this: &WeakEntity<FolioApp>, cx: &mut AsyncWindowContext, arg: &str) {
    let Ok((frames0, dropped0, blank0)) = this.update(cx, |this, cx| {
        let p = this.perf.borrow();
        let base = (p.frames.frames_total, p.frames.dropped_total, p.blank_frames);
        drop(p);
        match crate::panels::Panel::parse(arg) {
            Some(panel) => this.doc.sidebar.show(Some(panel), true),
            None => this.doc.sidebar.set_open(false, true),
        }
        cx.notify();
        base
    }) else {
        return;
    };
    let mut gaps: Vec<f32> = Vec::new();
    let mut seen = frames0;
    loop {
        cx.background_executor().timer(Duration::from_millis(8)).await;
        let Ok(done) = this.update(cx, |this, _| {
            let p = this.perf.borrow();
            let total = p.frames.frames_total;
            if total > seen {
                let g = p.frames.recent();
                let new = ((total - seen) as usize).min(g.len());
                gaps.extend(g[g.len() - new..].iter().filter(|(_, animating)| *animating).map(|(gap, _)| *gap));
                seen = total;
            }
            !this.doc.sidebar.animating()
        }) else {
            return;
        };
        if done {
            break;
        }
    }
    let settle = wait_sharp(this, cx, Duration::from_secs(15)).await;
    let _ = this.update(cx, |this, _| {
        let p = this.perf.borrow();
        let g = folio_core::perf::summarize(&gaps);
        bench_line(format!(
            "{{\"kind\":\"slide\",\"panel\":{arg:?},\"file\":{:?},\"frames\":{},\"dropped\":{},\"gap_p95\":{:.2},\"gap_max\":{:.2},\"blank_frames\":{},\"sharp_after_ms\":{:.1}}}",
            this.doc.viewer.as_ref().map_or(String::new(), |v| v.title.to_string()),
            p.frames.frames_total - frames0,
            p.frames.dropped_total - dropped0,
            g.p95,
            g.max,
            p.blank_frames - blank0,
            settle.unwrap_or(-1.)
        ));
    });
}

/// One of M5's animations, timed: `motion:zoomin|zoomout|fitpage|fitwidth|travel:<page>|turn|
/// back`. Frames are counted from the action until it has stopped moving and its fades are
/// done (FADE after the last movement), then a `kind: "motion"` line.
async fn motion(this: &WeakEntity<FolioApp>, cx: &mut AsyncWindowContext, arg: &str) {
    let what = arg.to_string();
    let Ok((frames0, dropped0, blank0)) = this.update(cx, |this, cx| {
        let p = this.perf.borrow();
        let base = (p.frames.frames_total, p.frames.dropped_total, p.blank_frames);
        drop(p);
        let (name, n) = what.split_once(':').unwrap_or((what.as_str(), ""));
        match name {
            "zoomin" | "zoomout" => this.with_viewer(cx, |v| v.zoom_step(name == "zoomin")),
            "fitpage" => this.with_viewer(cx, |v| v.set_mode(crate::viewer::ZoomMode::FitPage)),
            "fitwidth" => this.with_viewer(cx, |v| v.set_mode(crate::viewer::ZoomMode::FitWidth)),
            "travel" => {
                let page = n.parse::<usize>().unwrap_or(1).saturating_sub(1);
                this.with_viewer(cx, |v| v.go_to_page_remembering(page));
            }
            "turn" => this.step_page(1, cx),
            "back" => this.go_back(true, cx),
            _ => log::warn!("dev: no motion {what}"),
        }
        cx.notify();
        base
    }) else {
        return;
    };
    let t0 = Instant::now();
    let mut still_since: Option<Instant> = None;
    let mut gaps: Vec<f32> = Vec::new();
    let mut seen = frames0;
    while t0.elapsed() < Duration::from_secs(5) {
        cx.background_executor().timer(Duration::from_millis(8)).await;
        let Ok(moving) = this.update(cx, |this, _| {
            let p = this.perf.borrow();
            let total = p.frames.frames_total;
            if total > seen {
                let g = p.frames.recent();
                let new = ((total - seen) as usize).min(g.len());
                // Only frames drawn while something moved (not the idle wait after)
                gaps.extend(g[g.len() - new..].iter().filter(|(_, animating)| *animating).map(|(gap, _)| *gap));
                seen = total;
            }
            this.doc.viewer.as_ref().is_some_and(|v| v.animating())
        }) else {
            return;
        };
        if moving {
            still_since = None;
        } else if still_since.get_or_insert_with(Instant::now).elapsed() > crate::viewer::FADE + Duration::from_millis(60) {
            break;
        }
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.;
    let _ = this.update(cx, |this, _| {
        let p = this.perf.borrow();
        let g = folio_core::perf::summarize(&gaps);
        bench_line(format!(
            "{{\"kind\":\"motion\",\"what\":{arg:?},\"ms\":{ms:.0},\"frames\":{},\"dropped\":{},\"gap_p95\":{:.2},\"gap_max\":{:.2},\"blank_frames\":{}}}",
            p.frames.frames_total - frames0,
            p.frames.dropped_total - dropped0,
            g.p95,
            g.max,
            p.blank_frames - blank0,
        ));
    });
}

/// Wait (up to 5 s) for a page's text, asking for it
async fn wait_text(this: &WeakEntity<FolioApp>, cx: &mut AsyncWindowContext, page: usize) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        let here = this
            .update(cx, |this, _| {
                let Some(v) = this.doc.viewer.as_mut() else { return true };
                if v.text(page).is_some() {
                    return true;
                }
                v.want_text(page);
                v.pump(&mut this.engine);
                false
            })
            .unwrap_or(true);
        if here {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(10)).await;
    }
    log::warn!("dev: no text for page {} after 5 s", page + 1);
    false
}

/// Where on the canvas the text `needle` on `page` starts (or ends): the middle of its first
/// (or last) character's left (or right) edge
fn text_point(this: &FolioApp, page: usize, needle: &str, end: bool) -> Option<(f64, f64)> {
    let v = this.doc.viewer.as_ref()?;
    let t = v.text(page)?;
    let s = t.text.find(needle)?;
    let (a, b) = t.chars_of(s, s + needle.len());
    let c = t.chars.get(if end { b.checked_sub(1)? } else { a })?;
    let x = if end { c.r[2] - 0.5 } else { c.r[0] + 0.5 };
    let y = (c.r[1] + c.r[3]) / 2.;
    let r = v.frac_on_canvas(page, [x / t.w, y / t.h, x / t.w, y / t.h]);
    Some((r.x, r.y))
}

/// Find's state as a bench line
fn find_line(this: &FolioApp) {
    let (Some(f), Some(v)) = (this.doc.find.as_ref(), this.doc.viewer.as_ref()) else { return };
    bench_line(format!(
        "{{\"kind\":\"find\",\"file\":{:?},\"query\":{:?},\"matches\":{},\"current\":{},\"pages\":{},\"pages_searched\":{},\"indexed\":{},\"index_ms\":{},\"first_match_ms\":{},\"first_shown_ms\":{},\"all_searched_ms\":{}}}",
        v.title.to_string(),
        f.input_text.clone(),
        f.total,
        f.ordinal().unwrap_or(0),
        v.pages,
        f.searched,
        v.index.done,
        v.index.finished_ms.map_or("null".into(), |m| format!("{m:.0}")),
        f.first_ms.map_or("null".into(), |m| format!("{m:.1}")),
        f.shown_ms.map_or("null".into(), |m| format!("{m:.1}")),
        f.done_ms.map_or("null".into(), |m| format!("{m:.0}")),
    ));
}

/// Now, in Unix seconds (for lines a script compares with its own clock)
fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0., |d| d.as_secs_f64())
}
