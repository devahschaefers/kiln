//! Marking up (docs/EDITING.md): the Markup toggle and its small tool strip, placing and moving
//! text boxes and signatures, typing in a box, the style popover, undo. Reading is untouched
//! while Markup is off: no strip, no handles, the pages' clicks select text as ever.
//!
//! The workers draw the edits into the pages' pictures. What the app draws itself (`overlay`)
//! is only what moves under the pointer, and a page's edits for the few milliseconds until its
//! new picture comes.

use crate::app::FolioApp;
use crate::theme::{self, alpha};
use crate::viewer::Viewer;
use crate::marking::{DrawKind, Drawing, Menu, NoteEdit, Prefs};
use folio_core::markup::{self as m, Art, Body, Edits, Handles, Item, MarkKind};
use folio_engine::markup::{PathCmd, VPath};
use gpui_kit::base::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::px as zpx;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Select,
    Text,
    Sign,
    /// Marks the words dragged across
    Mark(MarkKind),
    Draw(DrawKind),
    Note,
}

impl Tool {
    /// The tools' keys' order (`MarkupTool { index }`)
    pub const KEYED: [Tool; 11] = [
        Tool::Select,
        Tool::Text,
        Tool::Mark(MarkKind::Highlight),
        Tool::Mark(MarkKind::Underline),
        Tool::Mark(MarkKind::Strike),
        Tool::Draw(DrawKind::Pen),
        Tool::Draw(DrawKind::Shape(folio_core::marks::ShapeKind::Rect)),
        Tool::Draw(DrawKind::Shape(folio_core::marks::ShapeKind::Oval)),
        Tool::Draw(DrawKind::Shape(folio_core::marks::ShapeKind::Line)),
        Tool::Draw(DrawKind::Shape(folio_core::marks::ShapeKind::Arrow)),
        Tool::Note,
    ];
}

/// What a press took hold of
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Move,
    /// The bottom-right corner
    Corner,
    /// A line's end
    End(usize),
}

/// A saved signature, ready to place
pub struct SigEntry {
    pub id: i64,
    pub kind: String,
    pub art: Art,
    /// Its picture, ready to draw (an imported one)
    pub img: Option<Arc<RenderImage>>,
}

/// An item being moved or resized
pub struct Drag {
    pub nm: String,
    pub grab: Grab,
    from: (f64, f64),
    orig: Item,
    pub cur: Item,
    pub moved: bool,
    /// It was selected before this press (a click on a selected text box edits it)
    was_selected: bool,
    /// The page's box on the canvas when the press began (w, h)
    page_px: (f64, f64),
    pt: (f32, f32),
}

/// A text box being typed in
pub struct TextEdit {
    pub nm: String,
    pub page: u32,
    pub at: (f32, f32),
    pub size: f32,
    pub color: u32,
    pub input: Entity<TextareaState>,
    _sub: Subscription,
    /// The box as it was (None: a new one)
    pub orig: Option<Item>,
}

pub struct MarkupUi {
    /// Markup is on: the tool strip shows and the pages take edits
    pub on: bool,
    pub tool: Tool,
    pub edits: Edits,
    pub selected: Option<String>,
    pub hover: Option<String>,
    pub drag: Option<Drag>,
    pub editing: Option<TextEdit>,
    /// The signature picker under the Sign tool
    pub sign_menu: bool,
    pub sheet: Option<crate::sign::Sheet>,
    pub signatures: Vec<SigEntry>,
    pub sigs_asked: bool,
    /// A signature to place with the next click (its id in the store, if it's kept there)
    pub armed: Option<(Option<i64>, Art)>,
    /// Each page's edits as last sent to the workers (the viewer's revision)
    sent: HashMap<u32, u32>,
    lift_asked: HashSet<u32>,
    /// The new text boxes' size and colour (the last chosen)
    pub size: f32,
    pub color: u32,
    /// The file as it was opened or last saved, held open read-only: a change on disk is
    /// noticed before a save, and if the file goes or is replaced, a save still starts from the
    /// version shown
    pub source: Option<folio_core::save::Source>,
    /// File before rewriting any external annotation page. Undo needs its original objects.
    pub annotation_base: Option<folio_core::save::Source>,
    pub saving: Option<crate::saving::Saving>,
    /// A question about saving (Save / Don't Save / Cancel…)
    pub ask: Option<crate::saving::Ask>,
    images: HashMap<String, Arc<RenderImage>>,
    /// M2's tools' last choices
    pub prefs: Prefs,
    /// The Highlight or Draw group's menu under the strip
    pub menu: Option<Menu>,
    /// A stroke or shape being drawn
    pub drawing: Option<Drawing>,
    /// A note's popup
    pub note: Option<NoteEdit>,
    /// A press with a mark tool is selecting the words to mark (marked when it comes up)
    pub marking: bool,
    /// The last ink drawn and when (strokes soon after go into it)
    pub last_ink: Option<(String, Instant)>,
}

impl Default for MarkupUi {
    fn default() -> Self {
        MarkupUi {
            on: false,
            tool: Tool::Select,
            edits: Edits::default(),
            selected: None,
            hover: None,
            drag: None,
            editing: None,
            sign_menu: false,
            sheet: None,
            signatures: Vec::new(),
            sigs_asked: false,
            armed: None,
            sent: HashMap::new(),
            lift_asked: HashSet::new(),
            size: m::DEFAULT_SIZE,
            color: m::COLORS[0],
            source: None,
            annotation_base: None,
            saving: None,
            ask: None,
            images: HashMap::new(),
            prefs: Prefs::default(),
            menu: None,
            drawing: None,
            note: None,
            marking: false,
            last_ink: None,
        }
    }
}

impl MarkupUi {
    /// A new document: its edits start empty (the saved signatures and last style stay)
    pub fn reset(&mut self, path: Option<&std::path::Path>) {
        let signatures = std::mem::take(&mut self.signatures);
        let (size, color, sigs_asked) = (self.size, self.color, self.sigs_asked);
        let prefs = std::mem::take(&mut self.prefs);
        *self = MarkupUi { signatures, size, color, sigs_asked, prefs, ..MarkupUi::default() };
        self.source = path.and_then(|p| folio_core::save::Source::open(p).ok());
        // What saves of it that never finished left beside it goes (in the background: a big
        // folder takes a moment to list)
        if let Some(p) = path.map(std::path::Path::to_path_buf) {
            std::thread::spawn(move || folio_core::save::sweep(&p));
        }
    }

    /// Pages' edits asked for and not answered will be asked for again
    pub fn forget_asked(&mut self) {
        let edits = &self.edits;
        self.lift_asked.retain(|&p| edits.is_lifted(p));
    }

    pub fn dirty(&self) -> bool {
        self.edits.dirty()
    }
}

/// A page's box on the canvas and its size in points
#[derive(Clone, Copy, Debug)]
pub struct PageGeom {
    pub page: usize,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub pt: (f32, f32),
}

impl PageGeom {
    pub fn of(v: &Viewer, page: usize) -> PageGeom {
        let (x, y, w, h) = v.page_box(page);
        PageGeom { page, x, y, w, h, pt: v.page_pt(page) }
    }

    /// The visible page under a canvas point
    pub fn at(v: &Viewer, x: f64, y: f64) -> Option<PageGeom> {
        v.visible_pages().map(|p| PageGeom::of(v, p)).find(|g| x >= g.x && x <= g.x + g.w && y >= g.y && y <= g.y + g.h)
    }

    pub fn frac(&self, x: f64, y: f64) -> (f32, f32) {
        (((x - self.x) / self.w) as f32, ((y - self.y) / self.h) as f32)
    }

    /// Page fractions to canvas px
    pub fn rect(&self, r: [f32; 4]) -> Bounds<Pixels> {
        let x0 = self.x + f64::from(r[0]) * self.w;
        let y0 = self.y + f64::from(r[1]) * self.h;
        Bounds { origin: point(px(x0 as f32), px(y0 as f32)), size: size(px(((r[2] - r[0]) as f64 * self.w) as f32), px(((r[3] - r[1]) as f64 * self.h) as f32)) }
    }

    /// Whether canvas point (x, y) is on what `it` draws, or within `slop` px of it
    fn hits(&self, it: &Item, x: f64, y: f64, slop: f64) -> bool {
        let (fx, fy) = self.frac(x, y);
        it.hit(fx, fy, (slop / f64::from(self.k().max(1e-3))) as f32, self.pt)
    }

    /// Canvas px of a point given as fractions of the page
    pub fn point(&self, p: (f32, f32)) -> (f64, f64) {
        (self.x + f64::from(p.0) * self.w, self.y + f64::from(p.1) * self.h)
    }

    /// Canvas px per point
    pub fn k(&self) -> f32 {
        (self.w / f64::from(self.pt.0.max(1.))) as f32
    }
}

/// A colour (0xRRGGBBAA) as GPUI's, in night mode's look if `night`
pub fn hsla_of(c: u32, night: bool) -> Hsla {
    let (r, g, b, a) = ((c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8);
    let (r, g, b) = if night {
        let mut px = [b, g, r, 255];
        folio_engine::look::night(&mut px);
        (px[2], px[1], px[0])
    } else {
        (r, g, b)
    };
    Rgba { r: f32::from(r) / 255., g: f32::from(g) / 255., b: f32::from(b) / 255., a: f32::from(a) / 255. }.into()
}

/// What the app draws of an edit: its paths `k` px per point from `origin` (canvas px), and its
/// image over `rect`
pub struct Ink {
    pub origin: Point<Pixels>,
    pub k: f32,
    pub rect: Bounds<Pixels>,
    pub paths: Vec<VPath>,
    pub image: Option<Arc<RenderImage>>,
}

/// What's drawn over the pages for Markup this frame
#[derive(Default)]
pub struct Overlay {
    pub inks: Vec<Ink>,
    /// The selected item's box, and whether it has a resize handle
    pub selected: Option<(Bounds<Pixels>, bool)>,
    /// The selected line's ends (handles, canvas px)
    pub ends: Option<[Point<Pixels>; 2]>,
    pub hover: Option<Bounds<Pixels>>,
    pub night: bool,
}

/// A path in canvas px
pub(crate) fn gpui_path(p: &VPath, origin: Point<Pixels>, k: f32, stroke: bool) -> Option<Path<Pixels>> {
    let at = |x: f32, y: f32| point(origin.x + px(x * k), origin.y + px(y * k));
    let mut b = if stroke {
        let w = p.stroke.map_or(1., |s| s.1) * k;
        let o = lyon_tessellation::StrokeOptions::default()
            .with_line_width(w.max(0.5))
            .with_line_cap(lyon_tessellation::LineCap::Round)
            .with_line_join(lyon_tessellation::LineJoin::Round);
        PathBuilder::stroke(px(w)).with_style(PathStyle::Stroke(o))
    } else {
        PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::non_zero()))
    };
    for c in &p.cmds {
        match *c {
            PathCmd::Move(x, y) => b.move_to(at(x, y)),
            PathCmd::Line(x, y) => b.line_to(at(x, y)),
            PathCmd::Cubic(a, bb, c, d, e, f) => b.cubic_bezier_to(at(e, f), at(a, bb), at(c, d)),
            PathCmd::Close => b.close(),
        }
    }
    b.build().ok()
}

/// Draw one edit (canvas `o` is the canvas's origin in the window)
pub fn paint_ink(ink: &Ink, o: Point<Pixels>, night: bool, window: &mut Window) {
    let origin = point(ink.origin.x + o.x, ink.origin.y + o.y);
    if let Some(img) = &ink.image {
        let r = Bounds { origin: point(ink.rect.origin.x + o.x, ink.rect.origin.y + o.y), size: ink.rect.size };
        let _ = window.paint_image(r, r, Corners::default(), img.clone(), 0, false);
    }
    for p in &ink.paths {
        if let Some(c) = p.fill {
            if let Some(path) = gpui_path(p, origin, ink.k, false) {
                window.paint_path(path, hsla_of(c, night));
            }
        }
        if let Some((c, _)) = p.stroke {
            if let Some(path) = gpui_path(p, origin, ink.k, true) {
                window.paint_path(path, hsla_of(c, night));
            }
        }
    }
}

pub fn paint_overlay(bounds: Bounds<Pixels>, ov: &Overlay, window: &mut Window) {
    let o = bounds.origin;
    let at = |b: Bounds<Pixels>| Bounds { origin: point(b.origin.x + o.x, b.origin.y + o.y), size: b.size };
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for ink in &ov.inks {
            paint_ink(ink, o, ov.night, window);
        }
        if let Some(b) = ov.hover {
            let b = grow(at(b), 2.);
            window.paint_quad(fill(b, transparent_black()).border_widths(px(1.)).border_color(alpha(theme::accent(), 0.4)).corner_radii(px(2.)));
        }
        if let Some(ends) = ov.ends {
            for e in ends {
                let h = Bounds { origin: point(e.x + o.x - px(5.), e.y + o.y - px(5.)), size: size(px(10.), px(10.)) };
                window.paint_quad(fill(h, gpui_kit::white()).border_widths(px(1.5)).border_color(theme::accent()).corner_radii(px(5.)));
            }
        } else if let Some((b, handle)) = ov.selected {
            let b = grow(at(b), 2.);
            window.paint_quad(fill(b, transparent_black()).border_widths(px(1.5)).border_color(theme::accent()).corner_radii(px(2.)));
            if handle {
                let h = Bounds { origin: point(b.origin.x + b.size.width - px(5.), b.origin.y + b.size.height - px(5.)), size: size(px(10.), px(10.)) };
                window.paint_quad(fill(h, gpui_kit::white()).border_widths(px(1.5)).border_color(theme::accent()).corner_radii(px(2.)));
            }
        }
    });
}

fn grow(b: Bounds<Pixels>, by: f32) -> Bounds<Pixels> {
    Bounds { origin: point(b.origin.x - px(by), b.origin.y - px(by)), size: size(b.size.width + px(2. * by), b.size.height + px(2. * by)) }
}

/// An image for GPUI (BGRA), in night mode's look if `night`
pub fn render_image(img: &folio_engine::markup::Rgba, night: bool) -> Option<Arc<RenderImage>> {
    let mut px = img.px.as_ref().clone();
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    if night {
        // The look works on opaque pixels: alpha is kept apart
        let alphas: Vec<u8> = px.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        folio_engine::look::night(&mut px);
        for (p, a) in px.as_chunks_mut::<4>().0.iter_mut().zip(alphas) {
            p[3] = a;
        }
    }
    let buf = image::RgbaImage::from_raw(img.w, img.h, px)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buf)])))
}

/// How near an edge or handle counts as on it, canvas px
const GRAB: f64 = 6.;

impl FolioApp {
    // --- the toggle -----------------------------------------------------------------------------

    /// Why Markup can't be turned on now, if it can't
    pub fn markup_blocked(&self) -> Option<&'static str> {
        let v = self.doc.viewer.as_ref()?;
        if !v.opened {
            return Some("The document is still opening");
        }
        if !v.editable {
            return Some("This document's permissions don't allow changes");
        }
        if v.layout.rotation() != 0 {
            return Some("Turn the pages upright to mark them up");
        }
        if self.presenting() {
            return Some("Markup is off while presenting");
        }
        None
    }

    pub fn toggle_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.markup.on {
            self.end_text(window, cx);
            self.markup_off(cx);
        } else if let Some(why) = self.markup_blocked() {
            if self.doc.viewer.is_some() {
                self.tell(format!("{why}."), cx);
            }
        } else {
            self.doc.markup.on = true;
            self.doc.markup.tool = Tool::Select;
            self.doc.text.sel = None;
            if !self.doc.markup.sigs_asked {
                self.doc.markup.sigs_asked = true;
                self.store.send(folio_core::store_thread::Cmd::Signatures);
            }
            self.lift_visible();
        }
        cx.notify();
    }

    /// Markup off: the tools go, the edits stay
    pub fn markup_off(&mut self, cx: &mut Context<Self>) {
        self.commit_text(cx);
        let m = &mut self.doc.markup;
        m.on = false;
        m.tool = Tool::Select;
        m.selected = None;
        m.hover = None;
        m.drag = None;
        m.sign_menu = false;
        m.armed = None;
        m.menu = None;
        m.drawing = None;
        m.marking = false;
        self.commit_note(cx);
        cx.notify();
    }

    /// Ask for the file's own edits on the pages in view (once each)
    pub fn lift_visible(&mut self) {
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened) else { return };
        let doc = v.doc;
        let pages: Vec<u32> = v.visible_pages().map(|p| p as u32).collect();
        for p in pages {
            if !self.doc.markup.edits.is_lifted(p) && !self.doc.markup.lift_asked.contains(&p) && self.engine.lift(doc, p) {
                self.doc.markup.lift_asked.insert(p);
            }
        }
    }

    /// A worker died: what it was asked for is asked again (a save it was writing failed)
    pub fn markup_worker_died(&mut self, worker: usize, cx: &mut Context<Self>) {
        self.doc.markup.forget_asked();
        if let Some(id) = self.doc.markup.saving.as_ref().filter(|s| s.worker == Some(worker)).and_then(|s| s.id) {
            self.on_saved(id, Err((folio_engine::markup::SaveError::Other, "Folio's PDF reader stopped while saving".into())), cx);
        }
    }

    pub fn on_lifted(&mut self, page: u32, items: Vec<folio_engine::markup::Lifted>) {
        let items = items.into_iter().map(|l| Item::lifted(page, l)).collect();
        self.doc.markup.edits.set_lifted(page, items);
    }

    // --- sending ---------------------------------------------------------------------------------

    /// The workers draw `page`'s edits as they are now, leaving out `except` (moved or typed
    /// in: the app draws it meanwhile)
    pub fn push_page(&mut self, page: u32, except: Option<&str>) {
        let Some(v) = self.doc.viewer.as_mut() else { return };
        let pt = v.page_pt(page as usize);
        self.engine.set_markup(v.doc, page, self.doc.markup.edits.marks_except(page, pt, except));
        let r = self.doc.markup.sent.entry(page).or_default();
        *r += 1;
        v.set_rev(page, *r, &mut self.engine);
    }

    pub fn page_editable(&mut self, page: u32, cx: &mut Context<Self>) -> bool {
        if !self.doc.markup.edits.is_lifted(page) {
            // (Asked for as the page came into view; a moment more)
            let Some(doc) = self.doc.viewer.as_ref().map(|v| v.doc) else { return false };
            if !self.doc.markup.lift_asked.contains(&page) && self.engine.lift(doc, page) {
                self.doc.markup.lift_asked.insert(page);
            }
            return false;
        }
        if !self.doc.markup.edits.editable(page) {
            self.tell("This page has edits from a newer Folio, so it can't be changed here.", cx);
            return false;
        }
        true
    }

    // --- the pointer -------------------------------------------------------------------------------

    /// A press on the pages with Markup on; true if Markup took it (else it selects text)
    pub fn markup_press(&mut self, x: f64, y: f64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.doc.markup.on {
            return false;
        }
        if self.doc.markup.ask.is_some() || self.doc.markup.sheet.is_some() {
            return true;
        }
        if self.doc.markup.sign_menu {
            self.doc.markup.sign_menu = false;
            cx.notify();
            return true;
        }
        if self.doc.markup.menu.take().is_some() {
            cx.notify();
        }
        if self.doc.markup.editing.is_some() {
            // A press outside the box being typed in (inside, the box takes it) ends the typing
            self.end_text(window, cx);
            return true;
        }
        if self.doc.markup.note.is_some() {
            // …and outside a note's popup closes it
            self.end_note(window, cx);
            return true;
        }
        let Some(g) = self.doc.viewer.as_ref().and_then(|v| PageGeom::at(v, x, y)) else {
            self.doc.markup.selected = None;
            cx.notify();
            return !matches!(self.doc.markup.tool, Tool::Select | Tool::Mark(_));
        };
        let page = g.page as u32;
        let (fx, fy) = g.frac(x, y);
        if let (Tool::Sign, Some((id, art))) = (self.doc.markup.tool, self.doc.markup.armed.clone()) {
            if self.page_editable(page, cx) {
                let it = Item::sign(page, (fx, fy), art, m::SIGN_HEIGHT, g.pt);
                self.doc.markup.selected = Some(it.nm.clone());
                self.doc.markup.edits.add(it);
                self.push_page(page, None);
                if let Some(id) = id {
                    self.store.send(folio_core::store_thread::Cmd::UseSignature { id });
                }
            }
            self.doc.markup.armed = None;
            self.doc.markup.tool = Tool::Select;
            self.focus.focus(window, cx);
            cx.notify();
            return true;
        }
        match self.doc.markup.tool {
            Tool::Draw(kind) => {
                self.start_drawing(&g, x, y, kind, cx);
                self.focus.focus(window, cx);
                return true;
            }
            Tool::Note => {
                self.place_note(&g, fx, fy, window, cx);
                return true;
            }
            Tool::Mark(_) => {
                // The press selects words; they're marked when it comes up
                self.doc.markup.selected = None;
                self.doc.markup.marking = true;
                cx.notify();
                return false;
            }
            _ => {}
        }
        // The selected item's handles, then the topmost item under the point (a little around
        // each counts, so a thin one can be grabbed)
        let sel = self.doc.markup.selected.clone();
        let near = |p: (f64, f64)| (x - p.0).abs() <= GRAB * 1.5 && (y - p.1).abs() <= GRAB * 1.5;
        let handle = sel.as_ref().and_then(|nm| self.doc.markup.edits.get(nm)).filter(|i| i.page == page).and_then(|i| match i.handles() {
            Handles::Corner => near(g.point((i.rect[2], i.rect[3]))).then_some((i.clone(), Grab::Corner)),
            Handles::Ends => i.ends().and_then(|e| (0..2).find(|&k| near(g.point(e[k]))).map(|k| (i.clone(), Grab::End(k)))),
            Handles::None => None,
        });
        let hit = handle.or_else(|| self.doc.markup.edits.items(page).iter().rev().find(|i| g.hits(i, x, y, GRAB)).cloned().map(|i| (i, Grab::Move)));
        match hit {
            Some((item, _)) if matches!(item.body, Body::Foreign) => {
                self.tell("This edit was made by a newer Folio, so it can't be changed here.", cx);
                true
            }
            Some((item, _)) if item.is_fixed() => {
                // Words marked and other apps' annotations stay where they are: selected (to
                // restyle or delete), another app's note opened to read. The press still
                // selects the words under a mark, as it would without it.
                self.doc.markup.selected = Some(item.nm.clone());
                cx.notify();
                if matches!(&item.body, Body::Theirs(t) if t.key.subtype == folio_engine::markup::Sub::Note.subtype()) {
                    self.open_note(item, false, window, cx);
                    self.focus.focus(window, cx);
                    return true;
                }
                false
            }
            Some((item, grab)) => {
                if !self.page_editable(page, cx) {
                    return true;
                }
                let was_selected = sel.as_deref() == Some(item.nm.as_str());
                self.doc.markup.selected = Some(item.nm.clone());
                self.doc.markup.drag = Some(Drag {
                    nm: item.nm.clone(),
                    grab,
                    from: (x, y),
                    orig: item.clone(),
                    cur: item,
                    moved: false,
                    was_selected,
                    page_px: (g.w, g.h),
                    pt: g.pt,
                });
                self.focus.focus(window, cx);
                cx.notify();
                true
            }
            None if self.doc.markup.tool == Tool::Text => {
                if self.page_editable(page, cx) {
                    // The box's first line sits on the click
                    let k = m::LINE * self.doc.markup.size / 2. + m::PAD * self.doc.markup.size;
                    let at = (fx - m::PAD * self.doc.markup.size / g.pt.0, fy - k / g.pt.1);
                    self.edit_text(page, at, None, window, cx);
                }
                self.doc.markup.tool = Tool::Select;
                true
            }
            None => {
                // An empty spot: the selection goes, and the press selects text as ever
                if self.doc.markup.selected.take().is_some() {
                    cx.notify();
                }
                false
            }
        }
    }

    /// The pointer moved with the button down; true if Markup is dragging
    pub fn markup_drag_move(&mut self, x: f64, y: f64, cx: &mut Context<Self>) -> bool {
        if self.doc.markup.drawing.is_some() {
            return self.drawing_move(x, y, cx);
        }
        let Some(d) = self.doc.markup.drag.as_mut() else { return false };
        let (dx, dy) = (x - d.from.0, y - d.from.1);
        if !d.moved && dx.hypot(dy) < 3. {
            return true;
        }
        let first = !d.moved;
        d.moved = true;
        let (fdx, fdy) = ((dx / d.page_px.0) as f32, (dy / d.page_px.1) as f32);
        d.cur = match d.grab {
            Grab::Corner if matches!(d.orig.body, Body::Shape { .. }) => d.orig.stretched((d.orig.rect[2] + fdx, d.orig.rect[3] + fdy), d.pt),
            Grab::Corner => {
                let w0 = f64::from(d.orig.rect[2] - d.orig.rect[0]) * d.page_px.0;
                let k = ((w0 + dx).max(8.) / w0.max(1.)) as f32;
                d.orig.scaled(k, d.pt)
            }
            Grab::End(i) => match d.orig.ends() {
                Some(e) => d.orig.with_end(i, (e[i].0 + fdx, e[i].1 + fdy), d.pt),
                None => d.orig.clone(),
            },
            Grab::Move => d.orig.moved(fdx, fdy),
        };
        if first {
            // The page is drawn without it; the app draws it where it's dragged
            let (page, nm) = (d.orig.page, d.nm.clone());
            self.push_page(page, Some(&nm));
        }
        cx.notify();
        true
    }

    pub fn markup_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finish_drawing(cx) {
            return;
        }
        let Some(d) = self.doc.markup.drag.take() else { return };
        if d.moved {
            let page = d.cur.page;
            self.doc.markup.edits.change(d.cur);
            self.push_page(page, None);
        } else if d.was_selected && d.orig.is_text() {
            // A click on a selected text box: type in it
            let at = (d.orig.rect[0], d.orig.rect[1]);
            self.edit_text(d.orig.page, at, Some(d.orig), window, cx);
        } else if matches!(d.orig.body, Body::Note { .. }) {
            // A click on a note opens it
            self.open_note(d.orig, false, window, cx);
        }
        cx.notify();
    }

    /// The pointer over the pages with Markup on: which item it's over (outlined)
    pub fn markup_hover(&mut self, x: f64, y: f64) -> bool {
        if !self.doc.markup.on || self.doc.markup.drag.is_some() || self.doc.markup.drawing.is_some() {
            return false;
        }
        let over = matches!(self.doc.markup.tool, Tool::Select | Tool::Text)
            .then(|| self.doc.viewer.as_ref().and_then(|v| PageGeom::at(v, x, y)))
            .flatten()
            .and_then(|g| self.doc.markup.edits.items(g.page as u32).iter().rev().find(|i| g.hits(i, x, y, GRAB)).map(|i| i.nm.clone()));
        let changed = over != self.doc.markup.hover;
        self.doc.markup.hover = over;
        changed
    }

    pub fn markup_cursor(&self) -> Option<CursorStyle> {
        if !self.doc.markup.on {
            return None;
        }
        if let Some(d) = self.doc.markup.drag.as_ref().filter(|d| d.moved) {
            return Some(match d.grab {
                Grab::Move => CursorStyle::ClosedHand,
                Grab::Corner => CursorStyle::ResizeUpLeftDownRight,
                Grab::End(_) => CursorStyle::Crosshair,
            });
        }
        match self.doc.markup.tool {
            Tool::Sign if self.doc.markup.armed.is_some() => return Some(CursorStyle::Crosshair),
            Tool::Draw(_) | Tool::Note => return Some(CursorStyle::Crosshair),
            Tool::Mark(_) => return Some(CursorStyle::IBeam),
            _ => {}
        }
        if self.doc.markup.hover.is_some() {
            return Some(CursorStyle::OpenHand);
        }
        if self.doc.markup.tool == Tool::Text {
            return Some(CursorStyle::IBeam);
        }
        None
    }

    // --- typing ----------------------------------------------------------------------------------

    pub fn edit_text(&mut self, page: u32, at: (f32, f32), orig: Option<Item>, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        let (text, size, color, nm) = match &orig {
            Some(Item { nm, body: Body::Text { text, size, color }, .. }) => (text.clone(), *size, *color, nm.clone()),
            _ => (String::new(), self.doc.markup.size, self.doc.markup.color, m::new_nm()),
        };
        let input = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(false).auto_grow(1, 400).default_value(text));
        let sub = cx.subscribe_in(&input, window, |_: &mut FolioApp, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                cx.notify();
            }
        });
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        if orig.is_some() {
            self.push_page(page, Some(&nm));
        }
        self.doc.markup.selected = Some(nm.clone());
        self.doc.markup.editing = Some(TextEdit { nm, page, at, size, color, input, _sub: sub, orig });
        cx.notify();
    }

    /// The box being typed in becomes an edit (or goes, empty). The keyboard stays where it is:
    /// callers that end the typing give it back to the pages.
    pub fn commit_text(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.doc.markup.editing.take() else { return };
        let text = e.input.read(cx).value().to_string();
        let text = text.trim_end().to_string();
        let Some(pt) = self.doc.viewer.as_ref().map(|v| v.page_pt(e.page as usize)) else { return };
        match (&e.orig, text.trim().is_empty()) {
            (Some(o), true) => {
                self.doc.markup.edits.remove(&o.nm);
                self.doc.markup.selected = None;
            }
            (None, true) => self.doc.markup.selected = None,
            (orig, false) => {
                let mut it = Item { nm: e.nm.clone(), page: e.page, rect: [e.at.0, e.at.1, e.at.0, e.at.1], body: Body::Text { text, size: e.size, color: e.color } };
                it.fit(pt);
                match orig {
                    Some(o) if *o == it => {}
                    Some(_) => self.doc.markup.edits.change(it),
                    None => self.doc.markup.edits.add(it),
                }
            }
        }
        self.push_page(e.page, None);
        cx.notify();
    }

    /// End the typing, the keyboard back to the pages
    pub fn end_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.markup.editing.is_some() {
            self.commit_text(cx);
            self.focus.focus(window, cx);
        }
    }

    // --- changes ---------------------------------------------------------------------------------

    pub fn markup_undo(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_text(window, cx);
        self.end_note(window, cx);
        let page = if redo { self.doc.markup.edits.redo() } else { self.doc.markup.edits.undo() };
        if let Some(p) = page {
            self.push_page(p, None);
            if self.doc.markup.selected.as_ref().is_some_and(|nm| self.doc.markup.edits.get(nm).is_none()) {
                self.doc.markup.selected = None;
            }
        } else {
            self.notice(if redo { "Nothing to redo" } else { "Nothing to undo" }, cx);
        }
        cx.notify();
    }

    pub fn markup_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self.doc.markup.editing.take() {
            if let Some(o) = e.orig {
                self.doc.markup.edits.remove(&o.nm);
            }
            self.push_page(e.page, None);
            self.doc.markup.selected = None;
            self.focus.focus(window, cx);
        } else if let Some(nm) = self.doc.markup.selected.take() {
            if let Some(page) = self.doc.markup.edits.get(&nm).map(|i| i.page) {
                if !self.page_editable(page, cx) {
                    return;
                }
                self.doc.markup.edits.remove(&nm);
                self.push_page(page, None);
            }
        }
        cx.notify();
    }

    /// The popover's size or colour for the selected text box (or the one being typed in);
    /// remembered for the next box too
    pub fn markup_style(&mut self, size: Option<f32>, color: Option<u32>, cx: &mut Context<Self>) {
        if let Some(s) = size {
            self.doc.markup.size = s;
        }
        if let Some(c) = color {
            self.doc.markup.color = c;
        }
        if let Some(e) = self.doc.markup.editing.as_mut() {
            e.size = size.unwrap_or(e.size);
            e.color = color.unwrap_or(e.color);
        } else if let Some(it) = self.doc.markup.selected.as_ref().and_then(|nm| self.doc.markup.edits.get(nm)).cloned() {
            let Some(pt) = self.doc.viewer.as_ref().map(|v| v.page_pt(it.page as usize)) else { return };
            if let Body::Text { text, size: s0, color: c0 } = &it.body {
                let mut n = Item { body: Body::Text { text: text.clone(), size: size.unwrap_or(*s0), color: color.unwrap_or(*c0) }, ..it.clone() };
                n.fit(pt);
                let page = n.page;
                self.doc.markup.edits.change(n);
                self.push_page(page, None);
            }
        }
        cx.notify();
    }

    /// Escape: the nearest Markup thing goes; true if there was one
    pub fn markup_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.doc.markup.ask.is_some() {
            self.doc.markup.ask = None;
        } else if self.doc.markup.sheet.is_some() {
            self.doc.markup.sheet = None;
            self.focus.focus(window, cx);
        } else if self.doc.markup.editing.is_some() {
            self.end_text(window, cx);
        } else if self.doc.markup.note.is_some() {
            self.end_note(window, cx);
        } else if self.doc.markup.drawing.take().is_some() || self.doc.markup.menu.take().is_some() {
        } else if self.doc.markup.sign_menu {
            self.doc.markup.sign_menu = false;
        } else if self.doc.markup.armed.take().is_some() {
            self.doc.markup.tool = Tool::Select;
        } else if self.doc.markup.on && self.doc.markup.selected.take().is_some() {
        } else if self.doc.markup.on && self.doc.markup.tool != Tool::Select {
            self.doc.markup.tool = Tool::Select;
        } else {
            return false;
        }
        cx.notify();
        true
    }

    // --- drawing ---------------------------------------------------------------------------------

    /// What to draw over the pages this frame (also asks for the file's edits on pages coming
    /// into view)
    pub fn markup_overlay(&mut self) -> Overlay {
        let mut ov = Overlay { night: self.night, ..Overlay::default() };
        if self.doc.markup.on {
            self.lift_visible();
        }
        // (Turned pages: only their pictures, which show the edits as they come)
        let Some(v) = self.doc.viewer.as_ref().filter(|v| v.opened && v.layout.rotation() == 0) else { return ov };
        if self.doc.markup.edits.touched().next().is_none() && !self.doc.markup.on {
            return ov;
        }
        let editing = self.doc.markup.editing.as_ref().map(|e| e.nm.as_str());
        let dragging = self.doc.markup.drag.as_ref().filter(|d| d.moved);
        let mut need_images: Vec<(String, folio_engine::markup::Rgba)> = Vec::new();
        let mut inks = Vec::new();
        for p in v.visible_pages() {
            let g = PageGeom::of(v, p);
            let stale = !v.fresh(p);
            for it in self.doc.markup.edits.items(p as u32) {
                let moving = dragging.is_some_and(|d| d.nm == it.nm);
                if Some(it.nm.as_str()) == editing {
                    continue;
                }
                let it = if moving { &dragging.unwrap().cur } else { it };
                if moving || stale {
                    if let Some(ink) = self.ink(it, &g, &mut need_images) {
                        inks.push(ink);
                    }
                }
                if self.doc.markup.on && self.doc.markup.selected.as_deref() == Some(it.nm.as_str()) {
                    ov.selected = Some((g.rect(it.rect), it.handles() == Handles::Corner));
                    ov.ends = it.ends().map(|e| {
                        let at = |p: (f32, f32)| {
                            let (x, y) = g.point(p);
                            point(px(x as f32), px(y as f32))
                        };
                        [at(e[0]), at(e[1])]
                    });
                } else if self.doc.markup.on && self.doc.markup.hover.as_deref() == Some(it.nm.as_str()) {
                    ov.hover = Some(g.rect(it.rect));
                }
            }
        }
        // A new note while its popup is open, and what's being drawn
        if let Some(n) = self.doc.markup.note.as_ref().filter(|n| n.new) {
            let g = PageGeom::of(v, n.page as usize);
            if let Some(ink) = self.ink(&n.item, &g, &mut need_images) {
                inks.push(ink);
            }
        }
        inks.extend(self.drawing_ink());
        // Images made for the first time are drawn from the next frame
        for (nm, img) in need_images {
            if let Some(r) = render_image(&img, self.night) {
                self.doc.markup.images.insert(nm, r);
            }
        }
        ov.inks = inks;
        ov
    }

    fn ink(&self, it: &Item, g: &PageGeom, need: &mut Vec<(String, folio_engine::markup::Rgba)>) -> Option<Ink> {
        let rect = g.rect(it.rect);
        let k = g.k();
        let (paths, image) = match &it.body {
            Body::Text { text, size, color } => {
                let l = m::layout_text(text, *size);
                (vec![VPath { cmds: l.path, fill: Some(*color), stroke: None }], None)
            }
            Body::Sign(art) => {
                let rw = (it.rect[2] - it.rect[0]) * g.pt.0;
                let image = art.image.as_ref().and_then(|img| {
                    let key = format!("{}:{}", it.nm, self.night);
                    let got = self.doc.markup.images.get(&key).cloned();
                    if got.is_none() {
                        need.push((key, img.clone()));
                    }
                    got
                });
                (art.scaled_paths(rw / art.w.max(1e-3)), image)
            }
            Body::Mark { .. } | Body::Ink(_) | Body::Shape { .. } | Body::Note { .. } => (it.stamp(g.pt).paths, None),
            Body::Theirs(_) | Body::Foreign => return None,
        };
        Some(Ink { origin: rect.origin, k, rect, paths, image })
    }

    // --- elements --------------------------------------------------------------------------------

    /// The box being typed in, on the page
    pub fn text_editor_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let e = self.doc.markup.editing.as_ref()?;
        let v = self.doc.viewer.as_ref()?;
        let g = PageGeom::of(v, e.page as usize);
        let text = e.input.read(cx).value().to_string();
        let (w, h) = m::text_size(&text, e.size);
        let k = g.k();
        let r = g.rect([e.at.0, e.at.1, e.at.0 + w / g.pt.0, e.at.1 + h / g.pt.1]);
        let pad = m::PAD * e.size * k;
        Some(
            div()
                .id("markup-editor")
                .absolute()
                .left(r.origin.x)
                .top(r.origin.y)
                // Room for the caret past the last letter
                .w(r.size.width + px(e.size * k * 0.6))
                .h(r.size.height)
                .px(px(pad))
                .py(px(pad))
                .border_1()
                .border_dashed()
                .border_color(alpha(theme::accent(), 0.7))
                .font_family(theme::FONT)
                .text_size(px(e.size * k))
                .line_height(px(m::LINE * e.size * k))
                .text_color(hsla_of(e.color, self.night))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Textarea::new(&e.input))
                .into_any_element(),
        )
    }

    /// The selected item's size, colour and delete, just above it
    pub fn style_popover_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.doc.markup.on || self.doc.markup.drag.as_ref().is_some_and(|d| d.moved) {
            return None;
        }
        let v = self.doc.viewer.as_ref()?;
        let mut m2 = Vec::new();
        let (page, rect, text, size, color) = if let Some(e) = &self.doc.markup.editing {
            let (w, h) = m::text_size(&e.input.read(cx).value(), e.size);
            let pt = v.page_pt(e.page as usize);
            (e.page, [e.at.0, e.at.1, e.at.0 + w / pt.0, e.at.1 + h / pt.1], true, e.size, e.color)
        } else {
            let it = self.doc.markup.selected.as_ref().and_then(|nm| self.doc.markup.edits.get(nm))?;
            match &it.body {
                Body::Text { size, color, .. } => (it.page, it.rect, true, *size, *color),
                Body::Sign(_) | Body::Theirs(_) => (it.page, it.rect, false, 0., 0),
                Body::Foreign => return None,
                _ => {
                    m2 = self.m2_style_children(it, cx);
                    (it.page, it.rect, false, 0., 0)
                }
            }
        };
        let g = PageGeom::of(v, page as usize);
        let r = g.rect(rect);
        let bar_h = 34.;
        let above = f32::from(r.origin.y) - bar_h - 10.;
        let top = if above > 8. { above } else { f32::from(r.origin.y + r.size.height) + 10. };
        let mut bar = div()
            .id("markup-style")
            .occlude()
            .h(zpx(bar_h))
            .px(zpx(4.))
            .flex()
            .items_center()
            .gap(zpx(2.))
            .rounded(zpx(9.))
            .bg(theme::toolbar_bg())
            .border_1()
            .border_color(theme::hairline())
            .shadow(theme::popover_shadows().to_vec())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if text {
            for (i, s) in m::TEXT_SIZES.iter().copied().enumerate() {
                let on = (s - size).abs() < 0.01;
                bar = bar.child(
                    div()
                        .id(("markup-size", i))
                        .h(zpx(26.))
                        .min_w(zpx(26.))
                        .px(zpx(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(zpx(6.))
                        .text_size(zpx(12.))
                        .text_color(if on { theme::accent() } else { theme::ink_muted() })
                        .when(on, |d| d.bg(alpha(theme::accent(), 0.12)))
                        .hover(|d| d.bg(theme::hover_bg()))
                        .cursor_pointer()
                        .tooltip(kiln_ui::tooltip(format!("{s:.0} pt")))
                        .child(format!("{s:.0}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.markup_style(Some(s), None, cx))),
                );
            }
            bar = bar.child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mx(zpx(4.)));
            for (i, c) in m::COLORS.iter().copied().enumerate() {
                let on = c == color;
                bar = bar.child(
                    div()
                        .id(("markup-color", i))
                        .size(zpx(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::hover_bg()))
                        .tooltip(kiln_ui::tooltip(["Black", "Blue", "Red", "Green", "Grey"][i]))
                        .child(
                            div()
                                .size(zpx(14.))
                                .rounded_full()
                                .bg(hsla_of(c, false))
                                // (A hairline, so the black one shows on dark chrome)
                                .when(!on, |d| d.border_1().border_color(theme::hairline()))
                                .when(on, |d| d.border_2().border_color(theme::toolbar_bg()).shadow(vec![BoxShadow { color: theme::accent(), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.5), inset: false }])),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.markup_style(None, Some(c), cx))),
                );
            }
            bar = bar.child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mx(zpx(4.)));
        }
        bar = bar.children(m2);
        bar = bar.child(
            kiln_ui::Button::bare("markup-delete")
                .variant(kiln_ui::ButtonVariant::Ghost)
                .icon("icons/folio/trash.svg")
                .icon_size(15.)
                .w(zpx(28.))
                .h(zpx(26.))
                .p_0()
                .justify_center()
                .rounded(zpx(6.))
                .tooltip(kiln_ui::tooltip(crate::view::tip("Delete", "⌫", "Delete")))
                .on_click(cx.listener(|this, _, window, cx| this.markup_delete(window, cx))),
        );
        Some(div().absolute().left(r.origin.x).top(px(top)).child(bar).into_any_element())
    }

    /// The tool strip: Select, Text, Signature; Undo, Redo. Floats under the toolbar while
    /// Markup is on.
    pub fn markup_strip_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.doc.markup.on {
            return None;
        }
        let tool = self.doc.markup.tool;
        let button = |id: &'static str, icon: &'static str, on: bool| {
            kiln_ui::Button::bare(id)
                .variant(kiln_ui::ButtonVariant::Ghost)
                .icon(icon)
                .icon_size(16.)
                .w(zpx(32.))
                .h(zpx(28.))
                .p_0()
                .justify_center()
                .rounded(zpx(7.))
                .active(|s| s.bg(theme::pressed_bg()))
                .when(on, |b| b.bg(alpha(theme::accent(), 0.12)).icon_color(theme::accent()))
        };
        let (can_undo, can_redo) = (self.doc.markup.edits.can_undo() || self.doc.markup.editing.is_some(), self.doc.markup.edits.can_redo());
        let strip = div()
            .id("markup-strip")
            .occlude()
            .h(zpx(36.))
            .px(zpx(4.))
            .flex()
            .items_center()
            .gap(zpx(2.))
            .rounded(zpx(10.))
            .bg(theme::toolbar_bg())
            .border_1()
            .border_color(theme::hairline())
            .shadow(theme::popover_shadows().to_vec())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                button("markup-select", "icons/folio/mouse-pointer-2.svg", tool == Tool::Select)
                    .tooltip(kiln_ui::tooltip("Select  V"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.doc.markup.menu = None;
                        this.set_tool(Tool::Select, cx);
                    })),
            )
            .child(
                button("markup-text", "icons/folio/type.svg", tool == Tool::Text)
                    .tooltip(kiln_ui::tooltip("Text  T"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.doc.markup.menu = None;
                        let t = if this.doc.markup.tool == Tool::Text { Tool::Select } else { Tool::Text };
                        this.set_tool(t, cx);
                    })),
            )
            .child(
                button("markup-sign", "icons/folio/signature.svg", tool == Tool::Sign || self.doc.markup.sign_menu)
                    .w(zpx(44.))
                    .child(svg().path("icons/folio/chevron-down.svg").size(zpx(10.)).text_color(theme::ink_muted()))
                    .tooltip(kiln_ui::tooltip("Signature"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sign_menu(window, cx))),
            )
            .children(self.strip_m2_buttons(cx))
            .child(div().w(zpx(1.)).h(zpx(18.)).bg(theme::hairline()).mx(zpx(4.)))
            .child(
                button("markup-undo", "icons/folio/undo-2.svg", false)
                    .disabled(!can_undo)
                    .tooltip(kiln_ui::tooltip(crate::view::tip("Undo", "⌘Z", "Ctrl+Z")))
                    .on_click(cx.listener(|this, _, window, cx| this.markup_undo(false, window, cx))),
            )
            .child(
                button("markup-redo", "icons/folio/redo-2.svg", false)
                    .disabled(!can_redo)
                    .tooltip(kiln_ui::tooltip(crate::view::tip("Redo", "⇧⌘Z", "Ctrl+Shift+Z")))
                    .on_click(cx.listener(|this, _, window, cx| this.markup_undo(true, window, cx))),
            );
        let hint = self.tool_hint().filter(|_| !self.doc.markup.sign_menu).map(|hint| {
            div()
                .h(zpx(26.))
                .px(zpx(10.))
                .flex()
                .items_center()
                .rounded(zpx(13.))
                .bg(theme::pill_bg())
                .text_color(theme::pill_fg())
                .text_size(zpx(12.))
                .child(hint)
        });
        Some(
            div()
                .absolute()
                .top(zpx(10.))
                .left_0()
                .right_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(zpx(8.))
                .child(strip)
                .children(hint)
                .children(self.sign_menu_el(cx))
                .children(self.strip_menu_el(cx))
                .into_any_element(),
        )
    }
}

// --- dev steps -----------------------------------------------------------------------------------

impl FolioApp {
    /// Canvas px of a point given as a fraction of page `page` (scrolled into view first)
    fn dev_point(&mut self, page: usize, fx: f64, fy: f64) -> Option<(f64, f64)> {
        let v = self.doc.viewer.as_mut()?;
        if !v.visible_pages().contains(&page) {
            v.go_to_page(page, false);
            v.pump(&mut self.engine);
        }
        let g = PageGeom::of(v, page);
        Some((g.x + fx * g.w, g.y + fy * g.h))
    }

    /// A click on the pages with Markup on, through the same code as a real one
    pub fn dev_markup_click(&mut self, page: usize, fx: f64, fy: f64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((x, y)) = self.dev_point(page, fx, fy) else { return };
        if !self.markup_press(x, y, window, cx) {
            self.text_press(x, y, 1, false, cx);
            self.text_release(cx);
        }
        self.markup_release(window, cx);
    }

    pub fn dev_markup_drag(&mut self, page: usize, from: (f64, f64), to: (f64, f64), window: &mut Window, cx: &mut Context<Self>) {
        let (Some(a), Some(b)) = (self.dev_point(page, from.0, from.1), self.dev_point(page, to.0, to.1)) else { return };
        if !self.markup_press(a.0, a.1, window, cx) {
            return;
        }
        for i in 1..=8 {
            let t = f64::from(i) / 8.;
            self.markup_drag_move(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, cx);
        }
        self.markup_release(window, cx);
    }

    /// A pen stroke through `pts` (fractions of the page), as the pointer would draw it
    pub fn dev_stroke(&mut self, page: usize, pts: &[(f64, f64)], window: &mut Window, cx: &mut Context<Self>) {
        let Some(&first) = pts.first() else { return };
        let Some(a) = self.dev_point(page, first.0, first.1) else { return };
        if !self.markup_press(a.0, a.1, window, cx) {
            return;
        }
        for w in pts.windows(2) {
            for i in 1..=6 {
                let t = f64::from(i) / 6.;
                let (fx, fy) = (w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t);
                if let Some(p) = self.dev_point(page, fx, fy) {
                    self.markup_drag_move(p.0, p.1, cx);
                }
            }
        }
        self.markup_release(window, cx);
    }

    /// The open note holds `text`
    pub fn dev_note_type(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.doc.markup.note.as_ref().and_then(|n| n.input.clone()) else { return };
        input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
        cx.notify();
    }

    /// The selected item's popover's choice (`restyle:` step)
    pub fn dev_restyle(&mut self, arg: &str, cx: &mut Context<Self>) {
        use crate::marking::Restyle;
        let mut parts = arg.splitn(2, ':');
        let (what, val) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let marky = self.doc.markup.selected.as_ref().and_then(|nm| self.doc.markup.edits.get(nm)).is_some_and(|i| matches!(i.body, Body::Mark { .. } | Body::Note { .. }));
        let r = match what {
            "color" => {
                let i: usize = val.parse().unwrap_or(0);
                let list: &[u32] = if marky { &folio_core::marks::MARK_COLORS } else { &m::COLORS };
                list.get(i).copied().map(Restyle::Color)
            }
            "width" => val.parse().ok().map(Restyle::Width),
            "fill" => Some(Restyle::Fill),
            "kind" => MarkKind::parse(val).map(Restyle::Mark),
            _ => None,
        };
        if let Some(r) = r {
            self.restyle(r, cx);
        }
    }

    /// The box being typed in holds `text`
    pub fn dev_type(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.doc.markup.editing.as_ref() else { return };
        let input = e.input.clone();
        input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
        cx.notify();
    }

    /// Markup's state, for scripts (`kind: "edits"`)
    pub fn edits_line(&self, cx: &App) -> String {
        let m = &self.doc.markup;
        let mut items = Vec::new();
        if let Some(v) = self.doc.viewer.as_ref() {
            for p in 0..v.pages as u32 {
                for it in m.edits.items(p) {
                    let (kind, text) = match &it.body {
                        Body::Text { text, size, color } => ("text", serde_json::json!({ "text": text, "size": size, "color": format!("{color:08X}") })),
                        Body::Sign(a) => ("sign", serde_json::json!({ "image": a.image.is_some(), "paths": a.paths.len() })),
                        Body::Mark { kind, color, quads, text } => ("mark", serde_json::json!({ "mark": kind.name(), "color": format!("{color:08X}"), "quads": quads.len(), "text": text })),
                        Body::Ink(a) => ("ink", serde_json::json!({ "strokes": a.strokes.len(), "color": format!("{:08X}", a.color), "width": a.width })),
                        Body::Shape { kind, color, width, fill, ends } => ("shape", serde_json::json!({ "shape": kind.name(), "color": format!("{color:08X}"), "width": width, "fill": fill, "ends": ends })),
                        Body::Note { text, color } => ("note", serde_json::json!({ "text": text, "color": format!("{color:08X}") })),
                        Body::Theirs(t) => ("theirs", serde_json::json!({ "subtype": t.key.subtype, "index": t.key.index, "contents": t.contents })),
                        Body::Foreign => ("foreign", serde_json::Value::Null),
                    };
                    items.push(serde_json::json!({ "page": p + 1, "nm": it.nm, "kind": kind, "rect": it.rect, "body": text }));
                }
            }
        }
        let ask = self.ask_name();
        serde_json::json!({
            "kind": "edits",
            "on": m.on,
            "tool": format!("{:?}", m.tool),
            "dirty": m.dirty(),
            "edited": self.has_edits(cx),
            "can_undo": m.edits.can_undo(),
            "can_redo": m.edits.can_redo(),
            "editable": self.doc.viewer.as_ref().is_some_and(|v| v.editable),
            "selected": m.selected,
            "editing": m.editing.as_ref().map(|e| e.input.read(cx).value().to_string()),
            "items": items,
            "signatures": m.signatures.iter().map(|s| serde_json::json!({ "id": s.id, "kind": s.kind })).collect::<Vec<_>>(),
            "armed": m.armed.is_some(),
            "menu": m.menu.map(|x| format!("{x:?}")),
            "note": m.note.as_ref().map(|n| serde_json::json!({ "nm": n.nm, "new": n.new, "text": n.input.as_ref().map(|i| i.read(cx).value().to_string()) })),
            "drawing": m.drawing.is_some(),
            "mark_bar": self.mark_bar_shown(),
            "sheet": m.sheet.is_some(),
            "saving": m.saving.is_some(),
            "ask": ask,
            "file": self.doc.viewer.as_ref().map(|v| v.path.display().to_string()),
            "message": self.message.as_ref().map(|m| m.text.to_string()),
        })
        .to_string()
    }
}
