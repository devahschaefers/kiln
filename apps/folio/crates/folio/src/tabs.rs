//! Several documents in one window, as tabs. Each open document has its own [`Doc`]: the view
//! of it, find, the selection, the edits with their undo history, the panels and its Ask
//! conversation. The one in front is `FolioApp::doc`; the rest wait in `FolioApp::others`.
//!
//! A tab behind the others costs little (docs/DECISIONS.md, "Tabs"): nothing of it is rendered,
//! only the pictures it was showing are kept (so coming back shows its pages at once), all such
//! pictures together have one budget taken out of the front document's, and only the last few
//! documents used stay open in the render workers. The others are opened again when their tab is.
//!
//! What comes back later for a document that may be behind by then (an answer's words, a save,
//! find's matches) runs in [`FolioApp::in_doc`], which puts that document in front's place for
//! the moment.

use crate::app::{FolioApp, TOOLBAR_H};
use crate::theme;
use crate::viewer::Viewer;
use folio_core::save::Now;
use folio_core::store::{Bookmark, DocKey, DocState};
use folio_engine::markup::PageMarks;
use folio_engine::{DocId, OpenError, Password};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::px as zpx;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The strip's height (points), under the toolbar while there are two documents or more
pub const STRIP_H: f32 = 34.;
/// A tab is never narrower or wider than these (points)
const TAB_MIN: f32 = 112.;
const TAB_MAX: f32 = 220.;
/// Tabs behind the front one whose documents stay open in the render workers
const WARM: usize = 2;
/// The pictures all the tabs behind keep, together
const BEHIND_BYTES: usize = 128 << 20;
/// A tab eases to its new place in the strip over about this long
const SLIDE: Duration = Duration::from_millis(160);

/// One open document and everything the reader has going in it
pub struct Doc {
    /// The tab's own number, the same for as long as it's open
    pub id: u64,
    pub viewer: Option<Viewer>,
    /// The text selection and the pages' right-click menu
    pub text: crate::text::TextUi,
    /// The find bar, while it's open
    pub find: Option<crate::find::Find>,
    /// What the find bar held when it last closed (text, match case, whole words): it opens with
    /// it again, selected
    pub last_find: (String, bool, bool),
    /// Marking up: the toggle, the tools, the edits and saving them
    pub markup: crate::markup::MarkupUi,
    pub sidebar: crate::panels::Sidebar,
    /// Its Ask conversation and panel
    pub ask: crate::ask::Panel,
    /// Which lookup the store's answer about it will carry
    pub open_id: u64,
    /// Its entry in the store
    pub doc_key: Option<DocKey>,
    /// Its place as last saved (saved again only when it changes)
    pub saved: Option<DocState>,
    /// Its first page's picture is in the store (for the start screen)
    pub thumb_saved: bool,
    pub bookmarks: Vec<Bookmark>,
    /// The password that opened it, if it asked for one (in memory only, while it's open)
    pub password: Option<Password>,
    /// The question for its password, while it's asked
    pub unlock: Option<crate::unlock::Unlock>,
    /// The workers don't have it open (they're told to when its tab is shown): the reader's
    /// edits as they last drew them
    parked: Option<BTreeMap<u32, PageMarks>>,
    /// A copy of the version shown, made because its file has gone (removed when it's closed)
    private: Option<PathBuf>,
    /// When it was last in front
    seen: Instant,
}

impl Doc {
    pub fn new(id: u64) -> Doc {
        Doc {
            id,
            viewer: None,
            text: Default::default(),
            find: None,
            last_find: (String::new(), false, false),
            markup: Default::default(),
            sidebar: Default::default(),
            ask: Default::default(),
            open_id: 0,
            doc_key: None,
            saved: None,
            thumb_saved: false,
            bookmarks: Vec::new(),
            password: None,
            unlock: None,
            parked: None,
            private: None,
            seen: Instant::now(),
        }
    }

    /// Take over what isn't one document's but the reader's: the panels' widths, the markup
    /// tools' settings and the saved signatures
    fn take_habits(&mut self, from: &mut Doc) {
        self.sidebar.panel_w = from.sidebar.panel_w;
        self.sidebar.fit_w = from.sidebar.fit_w;
        self.ask.w = from.ask.w;
        let (a, b) = (&mut self.markup, &mut from.markup);
        a.signatures = std::mem::take(&mut b.signatures);
        a.sigs_asked = std::mem::take(&mut b.sigs_asked);
        (a.size, a.color) = (b.size, b.color);
        a.prefs = b.prefs.clone();
    }

    pub fn path(&self) -> Option<&Path> {
        self.viewer.as_ref().map(|v| v.path.as_path())
    }

    /// Whether this tab has the file at `path` (its real one), or is being saved as it: two tabs
    /// can't be the same file, so that's already this tab's
    pub fn has_file(&self, path: &Path) -> bool {
        self.path() == Some(path) || self.markup.saving.as_ref().is_some_and(|s| s.as_new && crate::saving::real_path(&s.target) == path)
    }

    /// Edits not saved, or a save under way
    pub fn unsettled(&self) -> bool {
        self.markup.dirty() || self.markup.saving.is_some()
    }

    /// Whether it can leave the workers. Not with edits unsaved: they belong to the very version
    /// the workers hold, which may no longer be on disk.
    fn may_park(&self) -> bool {
        !self.unsettled() && self.markup.annotation_base.is_none() && !self.ask.running() && self.text_settled()
    }

    fn text_settled(&self) -> bool {
        !self.text.waiting()
    }
}

/// Put item `to` of the row `others[..at] + cur + others[at..]` in `cur`'s place, the row's
/// order unchanged
fn bring<T>(cur: &mut T, others: &mut Vec<T>, at: &mut usize, to: usize) {
    if to == *at || to > others.len() {
        return;
    }
    let new = others.remove(if to < *at { to } else { to - 1 });
    let old = std::mem::replace(cur, new);
    let back = if to < *at { *at - 1 } else { *at };
    others.insert(back, old);
    *at = to;
}

/// Move item `from` of the row to place `to`
fn shift<T>(cur: &mut T, others: &mut Vec<T>, at: &mut usize, from: usize, to: usize) {
    let n = others.len() + 1;
    if from == to || from >= n || to >= n {
        return;
    }
    if from == *at {
        *at = to;
        return;
    }
    let _ = cur;
    let slot = |i: usize, at: usize| if i < at { i } else { i - 1 };
    let it = others.remove(slot(from, *at));
    // The row without it: the current one has moved down if it was past it
    let at_now = if from < *at { *at - 1 } else { *at };
    // Placed before or after the current one
    let at_after = if to <= at_now { at_now + 1 } else { at_now };
    others.insert(slot(to, at_after), it);
    *at = at_after;
}

/// What each tab is called: the file's name without ".pdf", and its folder's when two files
/// share a name
fn labels(paths: &[&Path]) -> Vec<(String, Option<String>)> {
    let name = |p: &Path| {
        let pdf = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        let n = if pdf { p.file_stem() } else { p.file_name() };
        n.map_or_else(|| "Untitled".into(), |n| n.to_string_lossy().into_owned())
    };
    let names: Vec<String> = paths.iter().map(|p| name(p)).collect();
    paths
        .iter()
        .zip(&names)
        .map(|(p, n)| {
            let twin = names.iter().filter(|m| *m == n).count() > 1;
            let folder = p.parent().and_then(Path::file_name).map(|f| f.to_string_lossy().into_owned());
            (n.clone(), folder.filter(|_| twin))
        })
        .collect()
}

/// How the strip lays out `n` tabs in `room`: a tab's width, and whether they all fit
fn fit_tabs(n: usize, room: f32) -> (f32, bool) {
    let w = room / n.max(1) as f32;
    (w.clamp(TAB_MIN, TAB_MAX), w >= TAB_MIN)
}

/// The tab strip as it's shown
#[derive(Default)]
pub struct Strip {
    /// How far it's scrolled (px)
    sx: f32,
    /// Where each tab was last drawn (px from the row's start): it eases to its place
    xs: HashMap<u64, f32>,
    drawn: Option<Instant>,
    /// A tab held by the pointer
    pub drag: Option<TabDrag>,
    /// Bring the front tab into sight (it changed)
    reveal: bool,
    /// The list of every tab, open at this point
    pub menu: Option<Point<Pixels>>,
    /// Tabs still ease to their places until then (a drag has just ended)
    until: Option<Instant>,
    /// The row's left edge, a tab's width and the row's visible width, last frame (px)
    geom: (f32, f32, f32),
}

impl Strip {
    fn settling(&self, now: Instant) -> bool {
        self.until.is_some_and(|t| now < t)
    }
}

pub struct TabDrag {
    id: u64,
    /// The pointer where the tab was pressed, and now (window px)
    x0: f32,
    x: f32,
    /// How far into the tab it was pressed
    grab: f32,
    moved: bool,
}

/// What to do once the window is at hand (a tab can change with none: a file handed over)
#[derive(Default)]
pub struct Later {
    /// The keyboard goes to the pages, or the password's field
    pub focus: bool,
    /// Presentation ended by going to another tab: leave full screen
    pub leave_full: bool,
    /// A tab's name changed: the Window menu is made again
    pub menus: bool,
}

impl FolioApp {
    // --- finding a document ---------------------------------------------------------------------

    /// The tabs in their order, left to right
    pub fn docs(&self) -> impl Iterator<Item = &Doc> {
        self.others[..self.at].iter().chain(std::iter::once(&self.doc)).chain(self.others[self.at..].iter())
    }

    /// How many documents are open (0 on the start screen)
    pub fn tab_count(&self) -> usize {
        self.others.len() + usize::from(self.doc.viewer.is_some())
    }

    /// The tab strip shows: two documents or more, and not presenting
    pub fn strip_shown(&self) -> bool {
        !self.others.is_empty() && !self.presenting()
    }

    /// The room above the pages (px): the toolbar, and the tab strip when it shows
    pub fn chrome_top(&self) -> f64 {
        if self.presenting() {
            return 0.;
        }
        f64::from(f32::from(zpx(TOOLBAR_H))) + if self.strip_shown() { f64::from(f32::from(zpx(STRIP_H))) } else { 0. }
    }

    pub fn tab_where(&self, f: impl Fn(&Doc) -> bool) -> Option<u64> {
        self.docs().find(|d| f(d)).map(|d| d.id)
    }

    /// The tab whose document the workers know as `doc`
    pub fn tab_of(&self, doc: DocId) -> Option<u64> {
        self.tab_where(|d| d.viewer.as_ref().is_some_and(|v| v.doc == doc))
    }

    /// Do `f` with tab `id` in front's place, then put everything back. For what comes in for
    /// a document that may be behind another by now: None if it has been closed. `f` mustn't
    /// open, close or switch tabs (`self.after` holds what's to follow a save).
    pub fn in_doc<R>(&mut self, id: u64, f: impl FnOnce(&mut FolioApp) -> R) -> Option<R> {
        if self.doc.id == id {
            return Some(f(self));
        }
        let i = self.others.iter().position(|d| d.id == id)?;
        std::mem::swap(&mut self.doc, &mut self.others[i]);
        let n = self.others.len();
        let r = f(self);
        debug_assert!(self.others.len() == n && self.doc.id == id, "in_doc's work changed the tabs");
        std::mem::swap(&mut self.doc, &mut self.others[i]);
        Some(r)
    }

    // --- opening --------------------------------------------------------------------------------

    /// Open `path`: in the tab already showing it, else in a new one beside the one in front
    pub fn open_path(&mut self, path: PathBuf, t0: Instant, cx: &mut Context<Self>) {
        self.open_paths(vec![path], t0, cx);
    }

    /// Open several files: the first in front, the others in tabs after it (their documents are
    /// read when they're first shown)
    pub fn open_paths(&mut self, paths: Vec<PathBuf>, t0: Instant, cx: &mut Context<Self>) {
        let mut after = None;
        for path in paths {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            if let Some(id) = self.tab_where(|d| d.has_file(&path)) {
                if after.is_none() {
                    self.show_tab(id, cx);
                    self.freshen(t0, cx);
                    after = Some(self.at);
                }
                continue;
            }
            match after {
                None => {
                    // A document that didn't open gives up its tab (not one that needs a password,
                    // which may not have its question yet: it's made with the next frame)
                    let failed = self.doc.viewer.as_ref().is_some_and(|v| !v.opened && v.error.as_ref().is_some_and(|e| e.0 != OpenError::Password));
                    if self.doc.viewer.is_some() && !failed {
                        self.new_tab(cx);
                    }
                    self.load(path, t0, None, cx);
                    after = Some(self.at);
                }
                Some(i) => {
                    let d = self.background(path);
                    self.others.insert(i, d);
                    after = Some(i + 1);
                }
            }
        }
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Tabs for `paths` beside the only one there is, `before` of them to its left, read once
    /// they're shown (several files at launch)
    pub fn open_behind(&mut self, paths: Vec<PathBuf>, before: usize, cx: &mut Context<Self>) {
        let mut at = self.at;
        for path in paths {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            if self.tab_where(|d| d.has_file(&path)).is_none() {
                let d = self.background(path);
                self.others.insert(at, d);
                at += 1;
            }
        }
        shift(&mut self.doc, &mut self.others, &mut self.at, 0, before);
        self.strip.reveal = true;
        self.refresh_menus(cx);
    }

    /// Open `path` in the front tab, in place of what it shows (nothing, a document that didn't
    /// open, or an earlier version of the same file)
    fn load(&mut self, path: PathBuf, t0: Instant, password: Option<Password>, cx: &mut Context<Self>) {
        // Ask's thread was about the document left (the same one read again keeps it)
        if self.doc.path().is_none_or(|p| p != path) {
            self.ask_leave_document(cx);
        }
        self.save_place();
        self.save_thumb(true);
        let old = std::mem::take(&mut self.recents);
        self.perf.borrow_mut().drops.extend(old.into_iter().filter_map(|r| r.img.map(|i| i.0)));
        self.leave_window_state();
        if let Some(mut old) = self.doc.viewer.take() {
            old.release_all();
            self.perf.borrow_mut().drops.append(&mut old.drops);
            self.engine.close(old.doc);
        }
        self.drop_private();
        self.doc.text = Default::default();
        self.doc.find = None;
        self.doc.unlock = None;
        self.doc.parked = None;
        self.doc.password = password.clone();
        let doc = self.engine.open(&path, password);
        self.doc.markup.reset(Some(&path));
        let mut v = Viewer::new(doc, path, t0);
        v.night = self.night;
        self.doc.viewer = Some(v);
        self.remember_open();
        self.trim_behind();
        self.later.focus = true;
        cx.notify();
    }

    /// Documents taken out of the workers because they kept stopping them: they're opened again
    /// when their tabs are next shown
    pub fn take_gave_up(&mut self, cx: &mut Context<Self>) {
        for (doc, marks) in std::mem::take(&mut self.engine.gave_up) {
            let Some(tab) = self.tab_of(doc) else { continue };
            let front = tab == self.doc.id;
            self.in_doc(tab, |this| {
                this.doc.parked = Some(marks);
                this.doc.markup.forget_asked();
                let Some(v) = this.doc.viewer.as_mut() else { return };
                v.parked();
                if front {
                    let name = v.title.clone();
                    this.tell(format!("Folio keeps stopping on \u{201c}{name}\u{201d}, so its pages aren't being drawn. Go to another tab and back to try again."), cx);
                }
            });
        }
    }

    fn next_tab_id(&mut self) -> u64 {
        self.tab_ids += 1;
        self.tab_ids
    }

    /// An empty tab after the front one, in front now (a document is about to open in it)
    fn new_tab(&mut self, cx: &mut Context<Self>) {
        self.leave_front(cx);
        let mut new = Doc::new(self.next_tab_id());
        new.take_habits(&mut self.doc);
        new.last_find = self.doc.last_find.clone();
        // Asking about the one document, the reader likely will about the next
        new.ask.open = self.doc.ask.open;
        let old = std::mem::replace(&mut self.doc, new);
        self.others.insert(self.at, old);
        self.at += 1;
        self.strip.reveal = true;
        self.trim_behind();
    }

    /// A tab whose document is opened once it's shown
    fn background(&mut self, path: PathBuf) -> Doc {
        let mut d = Doc::new(self.next_tab_id());
        d.last_find = self.doc.last_find.clone();
        d.markup.reset(Some(&path));
        let mut v = Viewer::new(self.engine.new_doc(), path, Instant::now());
        v.hide(false, &mut self.engine);
        self.opens += 1;
        d.open_id = self.opens;
        self.store.send(folio_core::store_thread::Cmd::Open { id: d.open_id, path: v.path.clone(), title: v.title.to_string() });
        d.viewer = Some(v);
        d.parked = Some(BTreeMap::new());
        d
    }

    /// The document in front was asked for again: one that didn't open is tried again, and one
    /// whose file has changed since is read again (never over edits)
    fn freshen(&mut self, t0: Instant, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_ref() else { return };
        if self.doc.unlock.is_some() {
            return;
        }
        if v.error.is_some() && !v.opened {
            let path = v.path.clone();
            // (What opened it before the version that failed, if anything did)
            let password = self.doc.password.clone();
            return self.load(path, t0, password, cx);
        }
        let changed = self.doc.markup.source.as_ref().is_some_and(|s| matches!(s.now(&v.path), Now::Replaced | Now::ChangedInPlace));
        if changed && v.opened && !self.has_edits(cx) && self.doc.markup.saving.is_none() {
            self.reload(cx);
        }
    }

    /// Read the document's file again, the reader's place kept
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.doc.viewer.as_ref() else { return };
        let (path, place) = (v.path.clone(), v.opened.then(|| v.state(self.doc.sidebar.remembered())));
        let password = self.doc.password.clone();
        log::info!("reading {} again", path.display());
        self.load(path, Instant::now(), password, cx);
        if let Some(v) = self.doc.viewer.as_mut() {
            v.restore = place;
        }
    }

    // --- going from one to another ----------------------------------------------------------------

    /// Show tab `id`
    pub fn show_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(to) = self.docs().position(|d| d.id == id) else { return };
        if to == self.at {
            return;
        }
        let t = Instant::now();
        self.leave_front(cx);
        let old = self.doc.id;
        bring(&mut self.doc, &mut self.others, &mut self.at, to);
        if let Some(from) = self.others.iter_mut().find(|d| d.id == old) {
            self.doc.take_habits(from);
        }
        self.enter_front(cx);
        crate::trace(format_args!("switched tabs in {:.1} ms", t.elapsed().as_secs_f64() * 1000.));
        cx.notify();
    }

    /// The next tab (or the previous), around the ends
    pub fn step_tab(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.others.len() + 1;
        if n > 1 && !self.modal() {
            let to = (self.at as isize + by).rem_euclid(n as isize) as usize;
            self.nth_tab(to, cx);
        }
    }

    pub fn nth_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.modal() {
            return;
        }
        let id = self.docs().nth(i).map(|d| d.id);
        if let Some(id) = id {
            self.show_tab(id, cx);
        }
    }

    /// A sheet over the window wants an answer first
    fn modal(&self) -> bool {
        self.doc.markup.ask.is_some() || self.doc.markup.sheet.is_some() || self.ai.settings.is_some() || self.ai.chatgpt.welcome
    }

    /// The front document steps back: what's typed becomes an edit, what's under way ends, its
    /// place is saved, and it keeps only what it was showing
    fn leave_front(&mut self, cx: &mut Context<Self>) {
        self.leave_window_state();
        if self.doc.viewer.is_none() {
            return;
        }
        self.commit_text(cx);
        self.commit_note(cx);
        // An edit being dragged or drawn is let go where it was
        if let Some(d) = self.doc.markup.drag.take().filter(|d| d.moved) {
            self.push_page(d.cur.page, None);
        }
        let m = &mut self.doc.markup;
        m.drawing = None;
        m.marking = false;
        m.hover = None;
        m.menu = None;
        m.sign_menu = false;
        m.sheet = None;
        // (A question about saving left behind is as good as cancelled)
        m.ask = None;
        self.doc.text.drag = None;
        self.doc.text.menu = None;
        self.doc.text.over_text = false;
        self.doc.sidebar.drag = None;
        self.doc.ask.drag = None;
        self.doc.ask.settled = None;
        self.save_place();
        self.save_thumb(true);
        self.doc.seen = Instant::now();
        let find = self.doc.find.as_ref().is_some_and(|f| f.closing.is_none());
        if !find {
            self.doc.find = None;
        }
        if let Some(v) = self.doc.viewer.as_mut() {
            v.hide(find, &mut self.engine);
            self.perf.borrow_mut().drops.append(&mut v.drops);
        }
    }

    /// What belongs to the window while a document is in front: menus over it, the pointer's
    /// hover, presentation
    fn leave_window_state(&mut self) {
        self.goto = None;
        self.hover_link = None;
        self.press_link = None;
        self.thumb_drag = None;
        self.scrub_y = None;
        self.file_menu = None;
        self.view_menu = None;
        self.strip.menu = None;
        self.ai.model_menu = None;
        self.bar_until = None;
        self.zoom_pill_until = None;
        if let Some(p) = self.present.take() {
            if let Some(v) = self.doc.viewer.as_mut() {
                v.set_paged(p.paged);
                v.set_mode(p.mode);
            }
            self.later.leave_full = !p.was_full;
        }
    }

    /// The document now in front is shown: its pictures at once, the workers' for the rest
    fn enter_front(&mut self, cx: &mut Context<Self>) {
        self.later.focus = true;
        self.strip.reveal = true;
        self.doc.seen = Instant::now();
        let night = self.night;
        if let Some(v) = self.doc.viewer.as_mut() {
            v.show();
            v.set_night(night, &mut self.engine);
            // Pictures it still holds were to be let go at the next frame, which draws them
            self.perf.borrow_mut().drops.retain(|img| !v.holds(img));
            self.engine.bring_front(v.doc);
        }
        self.unpark(cx);
        self.trim_behind();
        self.refresh_menus(cx);
    }

    /// Have the workers open the front document if they'd let go of it
    fn unpark(&mut self, cx: &mut Context<Self>) {
        let Some(marks) = self.doc.parked.take() else { return };
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let (doc, path) = (v.doc, v.path.clone());
        if !v.opened {
            // Its first showing: the open is timed from here
            v.t0 = Instant::now();
            // (With the password being tried as the tab was left, if one was)
            let password = self.doc.unlock.as_ref().and_then(|u| u.trying()).or_else(|| self.doc.password.clone());
            self.engine.reopen(doc, &path, password, marks);
            return;
        }
        let password = self.doc.password.clone();
        if let Some(p) = self.doc.private.clone() {
            return self.engine.reopen(doc, &p, password, marks);
        }
        let source = self.doc.markup.source.as_ref();
        match source.map_or(Now::Same, |s| s.now(&path)) {
            Now::Same => self.engine.reopen(doc, &path, password, marks),
            // Another version is there now, and nothing here is unsaved: that one is shown
            Now::Replaced | Now::ChangedInPlace => self.reload(cx),
            // Moved or deleted: the version shown is still readable through its handle
            Now::Gone => {
                let Some(source) = source.and_then(|s| s.try_clone().ok()) else { return };
                let tab = self.doc.id;
                let job = cx.background_executor().spawn(async move { source.copy_out() });
                cx.spawn(async move |this, cx| {
                    let copy = job.await;
                    this.update(cx, |this, cx| {
                        let kept = copy.as_ref().ok().cloned();
                        let used = this.in_doc(tab, |this| match copy {
                            Ok(p) => {
                                this.engine.reopen(doc, &p, password, marks);
                                this.doc.private = Some(p);
                            }
                            Err(e) => {
                                log::warn!("couldn't read a file that has gone: {e}");
                                this.tell("This document was moved or deleted, so Folio can only show the pages it had drawn.", cx);
                            }
                        });
                        if let (None, Some(p)) = (used, kept) {
                            let _ = std::fs::remove_file(p);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Keep what the tabs behind the front one cost within bounds, those left longest ago
    /// giving way first
    pub fn trim_behind(&mut self) {
        let mut order: Vec<usize> = (0..self.others.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.others[i].seen));
        // The workers let go of all but the last few
        let mut warm = 0;
        for &i in &order {
            let d = &mut self.others[i];
            if d.parked.is_some() {
                continue;
            }
            warm += 1;
            if warm > WARM && d.may_park() {
                if let Some(v) = d.viewer.as_mut() {
                    d.parked = Some(self.engine.park(v.doc));
                    v.parked();
                }
                d.markup.forget_asked();
            }
        }
        // …and their pictures share one budget: first the sharp ones go, then the small ones
        let mut used: usize = self.others.iter().filter_map(|d| d.viewer.as_ref()).map(Viewer::picture_bytes).sum();
        for all in [false, true] {
            for &i in order.iter().rev() {
                if used <= BEHIND_BYTES {
                    break;
                }
                if let Some(v) = self.others[i].viewer.as_mut() {
                    let before = v.picture_bytes();
                    v.slim(all);
                    used -= before - v.picture_bytes();
                    self.perf.borrow_mut().drops.append(&mut v.drops);
                }
            }
        }
        if let Some(v) = self.doc.viewer.as_mut() {
            v.leave_room(used);
        }
    }

    // --- closing ----------------------------------------------------------------------------------

    /// ⌘W: the tab in front, or the window when it's the only one (asking about unsaved edits)
    pub fn close_front(&mut self, cx: &mut Context<Self>) {
        if self.others.is_empty() {
            self.guard(crate::saving::Then::Quit, cx);
        } else {
            self.close_tab(self.doc.id, cx);
        }
    }

    /// Close tab `id`, asking first about unsaved edits (it's brought forward for that)
    pub fn close_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.guard(crate::saving::Then::Close(id), cx);
    }

    /// Tab `id` goes, whatever is unsaved in it. Behind the last one is the start screen.
    pub fn close_tab_now(&mut self, id: u64, cx: &mut Context<Self>) {
        // Its conversation stops and is kept, and its place is saved, as when any tab is left
        self.in_doc(id, |this| {
            this.ask_leave_document(cx);
            this.save_place();
            this.save_thumb(true);
            this.doc.markup.reset(None);
        });
        if self.doc.id == id {
            self.leave_window_state();
            if self.others.is_empty() {
                let mut new = Doc::new(self.next_tab_id());
                new.take_habits(&mut self.doc);
                new.last_find = self.doc.last_find.clone();
                let old = std::mem::replace(&mut self.doc, new);
                self.dispose(old);
                self.later.focus = true;
                self.load_recents();
                self.refresh_menus(cx);
                cx.notify();
                return;
            }
            // The one to its right takes its place, or the one to its left at the end
            let next = if self.at < self.others.len() { self.at + 1 } else { self.at - 1 };
            if let Some(v) = self.doc.viewer.as_mut() {
                v.release_all();
                self.perf.borrow_mut().drops.append(&mut v.drops);
            }
            bring(&mut self.doc, &mut self.others, &mut self.at, next);
            if let Some(from) = self.others.iter_mut().find(|d| d.id == id) {
                self.doc.take_habits(from);
            }
            self.remove_behind(id);
            self.enter_front(cx);
        } else {
            self.remove_behind(id);
            self.trim_behind();
            self.refresh_menus(cx);
        }
        cx.notify();
    }

    fn remove_behind(&mut self, id: u64) {
        if let Some(i) = self.others.iter().position(|d| d.id == id) {
            let d = self.others.remove(i);
            if i < self.at {
                self.at -= 1;
            }
            self.dispose(d);
        }
    }

    /// A closed document's pictures, its place in the workers and its private copy go
    fn dispose(&mut self, mut d: Doc) {
        if let Some(v) = d.viewer.as_mut() {
            v.release_all();
            self.perf.borrow_mut().drops.append(&mut v.drops);
            self.engine.close(v.doc);
        }
        if let Some(p) = d.private.take() {
            let _ = std::fs::remove_file(p);
        }
        self.strip.xs.remove(&d.id);
    }

    /// The copies made of files that had gone (Folio is quitting)
    pub fn remove_private(&mut self) {
        for d in self.others.iter_mut().chain(std::iter::once(&mut self.doc)) {
            if let Some(p) = d.private.take() {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// The document in front no longer reads from the copy made of it
    pub fn drop_private(&mut self) {
        if let Some(p) = self.doc.private.take() {
            let _ = std::fs::remove_file(p);
        }
    }

    // --- the strip ----------------------------------------------------------------------------------

    /// The tabs' names, for the strip and the Window menu
    pub fn tab_labels(&self) -> Vec<(String, Option<String>)> {
        let paths: Vec<&Path> = self.docs().filter_map(|d| d.path()).collect();
        labels(&paths)
    }

    /// The menu bar follows the recent documents and the tabs
    pub fn refresh_menus(&mut self, cx: &mut Context<Self>) {
        let tabs: Vec<String> = if self.others.is_empty() {
            Vec::new()
        } else {
            self.tab_labels().into_iter().map(|(n, f)| f.map_or(n.clone(), |f| format!("{n} \u{2014} {f}"))).collect()
        };
        cx.set_menus(crate::app::menus(self.recent_names(), &tabs, self.at));
    }

    /// The pointer moved with a tab held: it follows, and the others make room
    pub fn drag_tab(&mut self, x: f32, cx: &mut Context<Self>) {
        let (left, w, _) = self.strip.geom;
        let sx = self.strip.sx;
        let n = self.others.len() + 1;
        let Some(d) = self.strip.drag.as_mut() else { return };
        d.x = x;
        if !d.moved && (x - d.x0).abs() < 4. {
            return;
        }
        d.moved = true;
        let (id, mid) = (d.id, x - d.grab - left + sx + w / 2.);
        let to = ((mid / w.max(1.)).floor().max(0.) as usize).min(n - 1);
        let from = self.docs().position(|d| d.id == id);
        if let Some(from) = from {
            if from != to {
                shift(&mut self.doc, &mut self.others, &mut self.at, from, to);
                self.refresh_menus(cx);
            }
        }
        cx.notify();
    }

    pub fn end_tab_drag(&mut self, cx: &mut Context<Self>) {
        if self.strip.drag.take().is_some() {
            cx.notify();
        }
    }

    /// Move tab `from` to place `to` (dev steps)
    pub fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        shift(&mut self.doc, &mut self.others, &mut self.at, from, to);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// The strip under the toolbar, with two documents or more
    pub fn strip_el(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.strip_shown() {
            self.strip.xs.clear();
            self.strip.drag = None;
            self.strip.menu = None;
            self.strip.sx = 0.;
            return None;
        }
        let now = Instant::now();
        let point = f32::from(zpx(1.)).max(0.1);
        let n = self.others.len() + 1;
        let pad = 6. * point;
        let win = f32::from(window.viewport_size().width);
        let (mut w, fits) = fit_tabs(n, (win - 2. * pad) / point);
        let more = if fits { 0. } else { 34. * point };
        w *= point;
        let room = win - 2. * pad - more;
        let max = (n as f32 * w - room).max(0.);
        let s = &mut self.strip;
        s.geom = (pad, w, room);
        if std::mem::take(&mut s.reveal) {
            // The front tab in sight, with a little of its neighbour
            let (a, b) = (self.at as f32 * w, (self.at + 1) as f32 * w);
            let peek = w * 0.35;
            s.sx = s.sx.max(b + peek - room).min(a - peek);
        }
        // A tab held at the strip's end scrolls it along
        if let Some(d) = s.drag.as_ref().filter(|d| d.moved && max > 0.) {
            let edge = 26. * point;
            let push = if d.x < pad + edge { d.x - pad - edge } else if d.x > pad + room - edge { d.x - (pad + room - edge) } else { 0. };
            if push != 0. {
                let to = (s.sx + (push * 0.25).clamp(-14., 14.)).clamp(0., max);
                if to != s.sx {
                    s.sx = to;
                    window.request_animation_frame();
                }
            }
        }
        s.sx = s.sx.clamp(0., max);
        let sx = s.sx;
        // Tabs ease to their places
        let dt = s.drawn.map_or(0., |t| now.saturating_duration_since(t).as_secs_f32()).min(0.05);
        s.drawn = Some(now);
        let slide = theme::motion(SLIDE).as_secs_f32();
        let k = if slide <= 0. { 1. } else { 1. - (-dt * 4. / slide).exp() };
        let held = s.drag.as_ref().filter(|d| d.moved).map(|d| (d.id, d.x - d.grab - pad + sx));
        let ids: Vec<u64> = self.docs().map(|d| d.id).collect();
        let mut places = Vec::with_capacity(n);
        let mut moving = false;
        let dragging = self.strip.drag.is_some();
        for (i, id) in ids.iter().enumerate() {
            let home = i as f32 * w;
            let x = match held.filter(|(h, _)| h == id) {
                Some((_, x)) => x.clamp(0., (n as f32 * w - w).max(0.)),
                None => {
                    let was = self.strip.xs.get(id).copied().unwrap_or(home);
                    // (Only a drag moves tabs about; a new width or a closed neighbour is at once)
                    let near = (home - was).abs() < 0.5;
                    if near || !(dragging || self.strip.settling(now)) { home } else { moving = true; was + (home - was) * k }
                }
            };
            self.strip.xs.insert(*id, x);
            places.push(x);
        }
        if dragging {
            self.strip.until = Some(now + SLIDE * 3);
        }
        if moving {
            window.request_animation_frame();
        }
        let names = self.tab_labels();
        let front = self.at;
        let held_id = held.map(|h| h.0);
        let info: Vec<(u64, bool, bool, String)> = self
            .docs()
            .map(|d| {
                let edited = if d.id == self.doc.id { self.has_edits(cx) } else { d.markup.dirty() };
                (d.id, edited, d.unlock.is_some(), d.path().map(|p| p.display().to_string()).unwrap_or_default())
            })
            .collect();
        let mut row = div().id("tab-row").relative().flex_none().w(px(room)).h_full().overflow_hidden().on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
            let d = ev.delta.pixel_delta(px(40.));
            let by = if d.x.abs() > d.y.abs() { d.x } else { d.y };
            this.strip.sx -= f32::from(by);
            cx.stop_propagation();
            cx.notify();
        }));
        let mut order: Vec<usize> = (0..n).collect();
        // The held tab is drawn over the others
        order.sort_by_key(|&i| Some(info[i].0) == held_id);
        for i in order {
            let (id, edited, locked, path) = info[i].clone();
            let (name, folder) = names.get(i).cloned().unwrap_or_default();
            let x = places[i] - sx;
            if x > room || x + w < 0. {
                continue;
            }
            let on = i == front;
            let up = Some(id) == held_id;
            let group = SharedString::from(format!("tab-{id}"));
            // No rule beside the front tab or the one the pointer lifts
            let rule = i > 0 && !on && i != front + 1 && !up;
            let close = div()
                .id(("tab-close", id as usize))
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(zpx(5.))
                .hover(|d| d.bg(theme::hover_bg()))
                .active(|d| d.bg(theme::pressed_bg()))
                .when(edited || !on, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_tab(id, cx);
                }))
                .tooltip(kiln_ui::tooltip(crate::view::tip("Close Tab", "⌘W", "Ctrl+W")))
                .child(svg().path("icons/folio/x.svg").size(zpx(11.)).text_color(theme::ink_muted()));
            let tab = div()
                .id(("tab", id as usize))
                .group(group.clone())
                .absolute()
                .left(px(x))
                .top(zpx(4.))
                .bottom(zpx(4.))
                .w(px(w))
                .px(zpx(2.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let x0 = f32::from(ev.position.x);
                        this.show_tab(id, cx);
                        // Where it is may have changed with it (scrolled into sight): not this time
                        this.strip.reveal = false;
                        let at = this.strip.xs.get(&id).copied().unwrap_or(0.) - this.strip.sx + this.strip.geom.0;
                        this.strip.drag = Some(TabDrag { id, x0, x: x0, grab: x0 - at, moved: false });
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_tab(id, cx);
                    }),
                )
                .when(!up, |d| d.tooltip(kiln_ui::tooltip(path)))
                .when(rule, |d| d.child(div().absolute().left(px(-0.5)).top(zpx(6.)).bottom(zpx(6.)).w(px(1.)).bg(theme::hairline())))
                .child(
                    div()
                        .size_full()
                        .pl(zpx(10.))
                        .pr(zpx(5.))
                        .flex()
                        .items_center()
                        .gap(zpx(6.))
                        .rounded(zpx(7.))
                        .text_size(zpx(12.))
                        .text_color(if on { theme::ink() } else { theme::ink_muted() })
                        .when(on, |d| d.bg(theme::tab_bg()).font_weight(FontWeight::MEDIUM))
                        .when(!on, |d| d.group_hover(group.clone(), |s| s.bg(theme::hover_bg())))
                        .when(up, |d| d.shadow(theme::popover_shadows().to_vec()))
                        .when(locked, |d| d.child(svg().path("icons/folio/lock.svg").size(zpx(11.)).flex_none().text_color(theme::ink_subtle())))
                        .child(
                            div().flex_1().min_w_0().flex().gap(zpx(5.)).child(div().min_w_0().truncate().child(name)).when_some(folder, |d, f| {
                                d.child(div().flex_shrink(4.).min_w_0().truncate().text_color(theme::ink_subtle()).child(f))
                            }),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .size(zpx(18.))
                                .when(edited, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .group_hover(group, |s| s.invisible())
                                            .child(div().size(zpx(7.)).rounded_full().bg(theme::ink_muted())),
                                    )
                                })
                                .child(close),
                        ),
                );
            row = row.child(tab);
        }
        let mut strip = div()
            .id("tab-strip")
            .flex_none()
            .h(zpx(STRIP_H))
            .w_full()
            .px(px(pad))
            .flex()
            .items_center()
            .bg(theme::toolbar_bg())
            .border_b_1()
            .border_color(theme::hairline())
            .child(row);
        if !fits {
            strip = strip.child(
                div()
                    .id("tab-more")
                    .flex_none()
                    .ml(zpx(6.))
                    .w(zpx(28.))
                    .h(zpx(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(zpx(7.))
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::hover_bg()))
                    .when(self.strip.menu.is_some(), |d| d.bg(theme::hover_bg()))
                    .tooltip(kiln_ui::tooltip("All Tabs"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_tab_menu(window, cx)))
                    .child(svg().path("icons/folio/chevron-down.svg").size(zpx(14.)).text_color(theme::ink_muted())),
            );
        }
        Some(strip.into_any_element())
    }

    pub fn toggle_tab_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.strip.menu.take().is_none() {
            let x = f32::from(window.viewport_size().width) - f32::from(zpx(300.));
            self.strip.menu = Some(point(px(x.max(8.)), zpx(TOOLBAR_H + STRIP_H + 4.)));
        }
        cx.notify();
    }

    /// Every tab, for when the strip can't show them all
    pub fn tab_menu_el(&self, max_h: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.strip.menu.filter(|_| self.strip_shown())?;
        let mut menu = kiln_ui::ContextMenu::new(at, max_h - at.y).w(px(290.));
        for (i, ((name, folder), d)) in self.tab_labels().into_iter().zip(self.docs()).enumerate() {
            let id = d.id;
            let edited = if i == self.at { self.has_edits(cx) } else { d.markup.dirty() };
            menu = menu.child(
                kiln_ui::PopoverItem::new(SharedString::from(format!("tab-item-{id}")), false)
                    .gap(px(9.))
                    .child(div().w(px(14.)).flex_none().when(i == self.at, |d| d.child(svg().path("icons/folio/check.svg").size(px(14.)).text_color(theme::accent()))))
                    .child(div().min_w_0().truncate().child(name))
                    .when_some(folder, |d, f| d.child(div().min_w_0().truncate().text_color(theme::ink_subtle()).child(f)))
                    .when(edited, |d| d.child(div().ml_auto().flex_none().size(px(7.)).rounded_full().bg(theme::ink_muted())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.strip.menu = None;
                        this.show_tab(id, cx);
                        cx.notify();
                    })),
            );
        }
        Some(menu.into_any_element())
    }

    /// The tabs as a JSON line (dev steps)
    pub fn tabs_line(&self, cx: &App) -> String {
        let mb = |b: usize| b as f64 / (1 << 20) as f64;
        let tabs: Vec<String> = self
            .docs()
            .zip(self.tab_labels())
            .map(|(d, (name, folder))| {
                let v = d.viewer.as_ref();
                format!(
                    "{{\"id\":{},\"name\":{name:?},\"folder\":{},\"front\":{},\"edited\":{},\"locked\":{},\"warm\":{},\"opened\":{},\"page\":{},\"pages\":{},\"zoom\":{:.1},\"find\":{},\"turns\":{},\"mb\":{:.1},\"flying\":{},\"undo\":{}}}",
                    d.id,
                    folder.map_or("null".into(), |f| format!("{f:?}")),
                    d.id == self.doc.id,
                    if d.id == self.doc.id { self.has_edits(cx) } else { d.markup.dirty() },
                    d.unlock.is_some(),
                    v.is_some_and(|v| self.engine.has(v.doc)),
                    v.is_some_and(|v| v.opened),
                    v.filter(|v| v.opened).map_or(0, |v| v.current_page() + 1),
                    v.map_or(0, |v| v.pages),
                    v.map_or(0., |v| v.zoom_percent()),
                    d.find.as_ref().map_or("null".into(), |f| format!("{:?}", f.input_text)),
                    d.ask.turns.len(),
                    v.map_or(0., |v| mb(v.picture_bytes())),
                    v.map_or(0, |v| v.inflight()),
                    d.markup.edits.can_undo(),
                )
            })
            .collect();
        format!(
            "{{\"kind\":\"tabs\",\"count\":{},\"strip\":{},\"strip_at\":[{:.1},{:.1},{:.1}],\"in_sight\":{},\"ask\":{:?},\"behind_mb\":{:.1},\"sharp_budget_mb\":{:.0},\"tabs\":[{}]}}",
            self.tab_count(),
            self.strip_shown(),
            // The first tab's left edge, the row's middle, a tab's width (window px)
            self.strip.geom.0 - self.strip.sx,
            self.chrome_top() as f32 - f32::from(zpx(STRIP_H)) / 2.,
            self.strip.geom.1,
            {
                let ((_, w, room), x) = (self.strip.geom, self.at as f32 * self.strip.geom.1 - self.strip.sx);
                x > -0.5 && x + w < room + 0.5
            },
            self.ask_name(),
            mb(self.others.iter().filter_map(|d| d.viewer.as_ref()).map(Viewer::picture_bytes).sum()),
            self.doc.viewer.as_ref().map_or(0., |v| v.cache_stats()[1].2),
            tabs.join(",")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{bring, fit_tabs, labels, shift, TAB_MAX, TAB_MIN};
    use std::path::Path;

    /// A row of `n` with number `at` in front
    fn row(n: usize, at: usize) -> (usize, Vec<usize>, usize) {
        (at, (0..n).filter(|i| *i != at).collect(), at)
    }

    fn list((cur, others, at): &(usize, Vec<usize>, usize)) -> Vec<usize> {
        others[..*at].iter().copied().chain([*cur]).chain(others[*at..].iter().copied()).collect()
    }

    #[test]
    fn bringing_a_tab_forward_keeps_the_order() {
        for n in 1..6 {
            for at in 0..n {
                for to in 0..n {
                    let mut r = row(n, at);
                    bring(&mut r.0, &mut r.1, &mut r.2, to);
                    assert_eq!((r.0, r.2), (to, to), "{n} tabs, {at} to {to}");
                    assert_eq!(list(&r), (0..n).collect::<Vec<_>>());
                }
            }
        }
    }

    #[test]
    fn moving_a_tab_moves_only_it_and_keeps_the_front_one() {
        for n in 1..6 {
            for at in 0..n {
                for from in 0..n {
                    for to in 0..n {
                        let mut r = row(n, at);
                        shift(&mut r.0, &mut r.1, &mut r.2, from, to);
                        let mut want: Vec<usize> = (0..n).collect();
                        let x = want.remove(from);
                        want.insert(to, x);
                        assert_eq!(list(&r), want, "{n} tabs, {at} in front, {from} to {to}");
                        assert_eq!(r.0, at);
                    }
                }
            }
        }
    }

    #[test]
    fn tabs_are_named_for_their_files_and_told_apart_by_folder() {
        let paths = ["/a/report.pdf", "/b/report.PDF", "/a/notes.pdf", "/a/v1.2"].map(Path::new);
        let got = labels(&paths);
        assert_eq!(got[0], ("report".into(), Some("a".into())));
        assert_eq!(got[1], ("report".into(), Some("b".into())));
        assert_eq!(got[2], ("notes".into(), None));
        assert_eq!(got[3], ("v1.2".into(), None), "only .pdf is dropped");
    }

    #[test]
    fn tabs_share_the_strip_until_they_would_be_too_narrow() {
        assert_eq!(fit_tabs(2, 960.), (TAB_MAX, true));
        assert_eq!(fit_tabs(6, 900.), (150., true));
        assert_eq!(fit_tabs(20, 900.), (TAB_MIN, false));
    }
}
