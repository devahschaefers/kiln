//! Signatures (docs/EDITING.md §4): the picker under the strip's Signature button (the saved
//! ones, and New Signature…) and the sheet that makes one — drawn, typed in a script, or from a
//! picture. Saved signatures live in Folio's store and serve every document.

use crate::app::FolioApp;
use crate::markup::{hsla_of, paint_ink, render_image, Ink, SigEntry, Tool};
use crate::theme;
use folio_core::markup::{self as m, Art};
use folio_core::store::SavedSignature;
use folio_core::store_thread::Cmd;
use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::{px as zpx, Button, ButtonVariant, ModalPanel, Scrim};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Draw,
    Type,
    Image,
}

/// The New Signature sheet
pub struct Sheet {
    pub tab: Tab,
    /// Drawn strokes, in the pad's px
    pub strokes: Vec<Vec<(f32, f32)>>,
    drawing: Option<SignatureDrag>,
    pad_origin: Rc<Cell<(f32, f32)>>,
    pub name: Entity<InputState>,
    _sub: Subscription,
    pub color: u32,
    /// A picture chosen, made ready (its paper cleared) — or why it couldn't be
    pub image: Option<Result<(Art, Arc<RenderImage>), String>>,
    pub loading: bool,
    focus: FocusHandle,
}

const PAD_W: f32 = 440.;
const PAD_H: f32 = 150.;
/// A drawn line's thickness, pad px
const PEN: f32 = 2.4;

/// Ask AppKit for individual drag events only while the pen is down.
/// Dropping the sheet mid-stroke also restores the previous setting.
struct SignatureDrag {
    outside: bool,
    #[cfg(target_os = "macos")]
    coalescing: bool,
}

impl SignatureDrag {
    fn begin() -> Self {
        Self {
            outside: false,
            #[cfg(target_os = "macos")]
            coalescing: {
                use objc2_app_kit::NSEvent;
                let previous = NSEvent::isMouseCoalescingEnabled();
                NSEvent::setMouseCoalescingEnabled(false);
                previous
            },
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for SignatureDrag {
    fn drop(&mut self) {
        objc2_app_kit::NSEvent::setMouseCoalescingEnabled(self.coalescing);
    }
}

impl Sheet {
    fn draw_to(&mut self, position: Point<Pixels>) {
        let (ox, oy) = self.pad_origin.get();
        let p = ((f32::from(position.x) - ox).clamp(0., PAD_W), (f32::from(position.y) - oy).clamp(0., PAD_H));
        if let Some(drag) = self.drawing.as_mut() {
            if std::mem::take(&mut drag.outside) {
                self.strokes.push(vec![p]);
                return;
            }
        }
        if let Some(st) = self.strokes.last_mut() {
            if st.last() != Some(&p) {
                st.push(p);
            }
        }
    }

    /// The signature as it stands, if there is one
    pub fn art(&self, cx: &App) -> Option<(&'static str, Art)> {
        match self.tab {
            Tab::Draw => Art::drawn(&self.strokes, self.color, PEN).map(|a| ("drawn", a)),
            Tab::Type => Art::typed(&self.name.read(cx).value(), self.color).map(|a| ("typed", a)),
            Tab::Image => self.image.as_ref().and_then(|r| r.as_ref().ok()).map(|(a, _)| ("image", a.clone())),
        }
    }
}

impl SigEntry {
    pub fn from_saved(s: SavedSignature) -> Option<SigEntry> {
        let art = Art::from_saved(&s.meta, s.png.as_deref())?;
        let img = art.image.as_ref().and_then(|i| render_image(i, false));
        Some(SigEntry { id: s.id, kind: s.kind, art, img })
    }
}

/// A signature drawn to fit `bounds` (its proportions kept, centred), in the day look: it sits
/// on a paper-coloured chip whatever the chrome
fn paint_art(art: &Art, img: Option<&Arc<RenderImage>>, bounds: Bounds<Pixels>, window: &mut Window) {
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let k = (bw / art.w.max(1e-3)).min(bh / art.h.max(1e-3));
    let (w, h) = (art.w * k, art.h * k);
    let origin = point(bounds.origin.x + px((bw - w) / 2.), bounds.origin.y + px((bh - h) / 2.));
    let ink = Ink { origin: point(px(0.), px(0.)), k, rect: Bounds { origin: point(px(0.), px(0.)), size: size(px(w), px(h)) }, paths: art.paths.clone(), image: img.cloned() };
    paint_ink(&ink, origin, false, window);
}

fn art_view(art: Art, img: Option<Arc<RenderImage>>) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, _| paint_art(&art, img.as_ref(), bounds, window)).size_full()
}

impl FolioApp {
    pub fn on_signatures(&mut self, list: Vec<SavedSignature>, cx: &mut Context<Self>) {
        self.doc.markup.signatures = list.into_iter().filter_map(SigEntry::from_saved).collect();
        cx.notify();
    }

    /// The strip's Signature button: the picker, or straight to making one if none is saved
    pub fn toggle_sign_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        self.commit_note(cx);
        self.doc.markup.menu = None;
        if self.doc.markup.sign_menu {
            self.doc.markup.sign_menu = false;
        } else if self.doc.markup.signatures.is_empty() {
            self.new_signature(window, cx);
        } else {
            self.doc.markup.sign_menu = true;
        }
        cx.notify();
    }

    /// A saved signature (or one just made) goes where the next click is
    pub fn arm_signature(&mut self, id: Option<i64>, art: Art, cx: &mut Context<Self>) {
        self.doc.markup.armed = Some((id, art));
        self.doc.markup.tool = Tool::Sign;
        self.doc.markup.sign_menu = false;
        self.doc.markup.selected = None;
        cx.notify();
    }

    pub fn new_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.markup.sign_menu = false;
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Your name"));
        let sub = cx.subscribe_in(&name, window, |this: &mut FolioApp, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.add_signature(window, cx),
            _ => {}
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.doc.markup.sheet = Some(Sheet {
            tab: Tab::Draw,
            strokes: Vec::new(),
            drawing: None,
            pad_origin: Rc::new(Cell::new((0., 0.))),
            name,
            _sub: sub,
            color: m::SIGN_COLORS[0],
            image: None,
            loading: false,
            focus,
        });
        cx.notify();
    }

    pub fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.markup.sheet = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.doc.markup.sheet.as_mut() else { return };
        s.tab = tab;
        if tab == Tab::Type {
            s.name.update(cx, |n, cx| n.focus(window, cx));
        } else {
            s.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// The sheet's Add Signature: kept in the store, and placed with the next click
    pub fn add_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, art)) = self.doc.markup.sheet.as_ref().and_then(|s| s.art(cx)) else { return };
        let (meta, png) = art.to_saved();
        self.store.send(Cmd::AddSignature { kind: kind.into(), meta, png, w: art.w, h: art.h });
        self.close_sheet(window, cx);
        self.arm_signature(None, art, cx);
    }

    fn choose_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let path = match rx.await {
                Ok(Ok(Some(p))) => p.into_iter().next(),
                Ok(Ok(None)) => None,
                _ => {
                    this.update(cx, |this, cx| this.tell("No file chooser could open.", cx)).ok();
                    None
                }
            };
            if let Some(p) = path {
                this.update(cx, |this, cx| this.load_signature_image(p, cx)).ok();
            }
        })
        .detach();
    }

    /// A PNG or JPEG of a signature: its paper made clear, off the window's thread
    pub fn load_signature_image(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let Some(s) = self.doc.markup.sheet.as_mut() else { return };
        s.loading = true;
        s.tab = Tab::Image;
        let job = cx.background_executor().spawn(async move {
            let img = decode_upright(&path)?;
            let (w, h) = img.dimensions();
            let rgba = folio_engine::markup::Rgba { w, h, px: Arc::new(img.into_raw()) };
            let art = Art::image(&rgba).ok_or_else(|| "Folio couldn't find a signature in that picture: it looks blank.".to_string())?;
            let shown = art.image.as_ref().and_then(|i| render_image(i, false)).ok_or_else(|| "That picture couldn't be shown.".to_string())?;
            Ok::<_, String>((art, shown))
        });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            this.update(cx, |this, cx| {
                if let Some(s) = this.doc.markup.sheet.as_mut() {
                    s.loading = false;
                    s.image = Some(r);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // --- elements --------------------------------------------------------------------------------

    /// The picker: each saved signature (a click places it; × forgets it), then New Signature…
    pub fn sign_menu_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.doc.markup.on || !self.doc.markup.sign_menu {
            return None;
        }
        let mut col = div()
            .id("sign-menu")
            .occlude()
            .w(zpx(260.))
            .p(zpx(5.))
            .flex()
            .flex_col()
            .gap(zpx(2.))
            .rounded(zpx(10.))
            .bg(theme::toolbar_bg())
            .border_1()
            .border_color(theme::hairline())
            .shadow(theme::popover_shadows().to_vec())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (i, s) in self.doc.markup.signatures.iter().enumerate() {
            let (id, art) = (s.id, s.art.clone());
            col = col.child(
                div()
                    .id(("sign-saved", i))
                    .group("sign-row")
                    .relative()
                    .h(zpx(58.))
                    .p(zpx(4.))
                    .rounded(zpx(7.))
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::hover_bg()))
                    .child(div().size_full().rounded(zpx(5.)).bg(theme::paper()).p(zpx(5.)).child(art_view(s.art.clone(), s.img.clone())))
                    .child(
                        div()
                            .id(("sign-forget", i))
                            .absolute()
                            .top(zpx(8.))
                            .right(zpx(8.))
                            .size(zpx(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(theme::toolbar_bg())
                            .border_1()
                            .border_color(theme::hairline())
                            .invisible()
                            .group_hover("sign-row", |d| d.visible())
                            .tooltip(kiln_ui::tooltip("Remove Signature"))
                            .child(svg().path("icons/folio/x.svg").size(zpx(10.)).text_color(theme::ink_muted()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.doc.markup.signatures.retain(|s| s.id != id);
                                this.store.send(Cmd::DeleteSignature { id });
                                if this.doc.markup.signatures.is_empty() {
                                    this.doc.markup.sign_menu = false;
                                }
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.arm_signature(Some(id), art.clone(), cx))),
            );
        }
        col = col.child(kiln_ui::PopoverDivider::new()).child(
            kiln_ui::PopoverItem::new("sign-new", false)
                .gap(px(9.))
                .child(svg().path("icons/folio/plus.svg").size(px(15.)).flex_none().text_color(theme::ink_muted()))
                .child("New Signature\u{2026}")
                .on_click(cx.listener(|this, _, window, cx| this.new_signature(window, cx))),
        );
        Some(col.into_any_element())
    }

    pub fn sign_sheet_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.doc.markup.sheet.as_ref()?;
        let tab_button = |id: &'static str, label: &'static str, icon: &'static str, tab: Tab| {
            let on = s.tab == tab;
            div()
                .id(id)
                .h(zpx(28.))
                .px(zpx(10.))
                .flex()
                .items_center()
                .gap(zpx(6.))
                .rounded(zpx(7.))
                .cursor_pointer()
                .text_size(zpx(13.))
                .text_color(if on { theme::ink() } else { theme::ink_muted() })
                .when(on, |d| d.bg(theme::toolbar_bg()).shadow(theme::thumb_shadows().to_vec()))
                .child(svg().path(icon).size(zpx(14.)).text_color(if on { theme::accent() } else { theme::ink_muted() }))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(tab, window, cx)))
        };
        let tabs = div()
            .flex()
            .gap(zpx(2.))
            .p(zpx(2.))
            .rounded(zpx(9.))
            .bg(theme::hover_bg())
            .child(tab_button("sign-tab-draw", "Draw", "icons/folio/pen-line.svg", Tab::Draw))
            .child(tab_button("sign-tab-type", "Type", "icons/folio/type.svg", Tab::Type))
            .child(tab_button("sign-tab-image", "Image", "icons/folio/image-up.svg", Tab::Image));
        // The paper the signature is made on (the day look whatever the chrome: it's how it'll
        // sit on a page)
        let paper = || div().w(zpx(PAD_W)).h(zpx(PAD_H)).relative().rounded(zpx(8.)).bg(theme::paper()).border_1().border_color(theme::hairline());
        let ink = hsla_of(s.color, false);
        let body = match s.tab {
            Tab::Draw => {
                let path = m::signature_path(&s.strokes, s.color, PEN);
                let origin = s.pad_origin.clone();
                // A pad listener only sees moves inside it. Break the line on exit so
                // returning with the button held cannot draw a chord across the pad.
                let outside = cx.listener(|this, ev: &MouseMoveEvent, _, _| {
                    if let Some(s) = this.doc.markup.sheet.as_mut() {
                        if ev.pressed_button != Some(MouseButton::Left) {
                            s.drawing = None;
                        } else if let Some(drag) = s.drawing.as_mut() {
                            drag.outside = true;
                        }
                    }
                });
                let pad = canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture && !bounds.contains(&ev.position) {
                                outside(ev, window, cx);
                            }
                        });
                        origin.set((f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
                        if let Some(p) = crate::markup::gpui_path(&path, bounds.origin, 1., true) {
                            window.paint_path(p, ink);
                        }
                    },
                )
                .size_full();
                let empty = s.strokes.is_empty();
                paper()
                    .id("sign-pad")
                    .cursor(CursorStyle::Crosshair)
                    .child(pad)
                    // The line to sign on
                    .child(div().absolute().left(zpx(28.)).right(zpx(28.)).bottom(zpx(34.)).h(zpx(1.)).bg(hsla(0., 0., 0.8, 1.)))
                    .when(empty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(zpx(13.))
                                .text_color(hsla(0., 0., 0.55, 1.))
                                .child(if cfg!(target_os = "macos") { "Sign here with the trackpad or mouse" } else { "Sign here with the mouse" }),
                        )
                    })
                    .when(!empty, |d| {
                        d.child(
                            div()
                                .id("sign-clear")
                                .absolute()
                                .top(zpx(8.))
                                .right(zpx(10.))
                                .text_size(zpx(12.))
                                .text_color(hsla(0., 0., 0.4, 1.))
                                .cursor_pointer()
                                .hover(|d| d.text_color(hsla(0., 0., 0.15, 1.)))
                                .child("Clear")
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(s) = this.doc.markup.sheet.as_mut() {
                                        s.strokes.clear();
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            if let Some(s) = this.doc.markup.sheet.as_mut() {
                                let (ox, oy) = s.pad_origin.get();
                                s.strokes.push(vec![(f32::from(ev.position.x) - ox, f32::from(ev.position.y) - oy)]);
                                s.drawing.get_or_insert_with(SignatureDrag::begin).outside = false;
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        let Some(s) = this.doc.markup.sheet.as_mut().filter(|s| s.drawing.is_some()) else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            s.drawing = None;
                            return;
                        }
                        s.draw_to(ev.position);
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseUpEvent, _, cx| {
                            if let Some(s) = this.doc.markup.sheet.as_mut().filter(|s| s.drawing.is_some()) {
                                s.draw_to(ev.position);
                                s.drawing = None;
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            if let Some(s) = this.doc.markup.sheet.as_mut() {
                                s.drawing = None;
                            }
                        }),
                    )
                    .into_any_element()
            }
            Tab::Type => {
                let preview = s.art(cx).map(|(_, a)| a);
                div()
                    .flex()
                    .flex_col()
                    .gap(zpx(10.))
                    .child(
                        div()
                            .h(zpx(32.))
                            .px(zpx(8.))
                            .flex()
                            .items_center()
                            .rounded(zpx(7.))
                            .border_1()
                            .border_color(theme::hairline())
                            .bg(theme::field_bg())
                            .text_size(zpx(13.))
                            .child(Input::new(&s.name)),
                    )
                    .child(paper().p(zpx(18.)).children(preview.map(|a| art_view(a, None))))
                    .into_any_element()
            }
            Tab::Image => {
                let inner = match (&s.image, s.loading) {
                    (_, true) => div().text_size(zpx(13.)).text_color(hsla(0., 0., 0.5, 1.)).child("Reading the picture\u{2026}").into_any_element(),
                    (Some(Ok((art, img))), _) => div().size_full().p(zpx(14.)).child(art_view(art.clone(), Some(img.clone()))).into_any_element(),
                    (Some(Err(e)), _) => div().px(zpx(24.)).text_center().text_size(zpx(13.)).text_color(hsla(4. / 360., 0.62, 0.46, 1.)).child(e.clone()).into_any_element(),
                    (None, _) => div()
                        .text_center()
                        .text_size(zpx(13.))
                        .text_color(hsla(0., 0., 0.5, 1.))
                        .child("A photo or scan of your signature on white paper (PNG or JPEG)")
                        .into_any_element(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(zpx(10.))
                    .child(paper().flex().items_center().justify_center().child(inner))
                    .child(
                        div().flex().child(
                            Button::new("sign-choose", "Choose Picture\u{2026}")
                                .variant(ButtonVariant::Secondary)
                                .on_click(cx.listener(|this, _, window, cx| this.choose_image(window, cx))),
                        ),
                    )
                    .into_any_element()
            }
        };
        let colors = (s.tab != Tab::Image).then(|| {
            let mut row = div().flex().items_center().gap(zpx(4.)).child(div().mr(zpx(4.)).text_size(zpx(12.)).text_color(theme::ink_muted()).child("Ink"));
            for (i, c) in m::SIGN_COLORS.iter().copied().enumerate() {
                let on = c == s.color;
                row = row.child(
                    div()
                        .id(("sign-ink", i))
                        .size(zpx(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::hover_bg()))
                        .tooltip(kiln_ui::tooltip(["Black", "Blue"][i]))
                        .child(div().size(zpx(14.)).rounded_full().bg(hsla_of(c, false)).when(!on, |d| d.border_1().border_color(theme::hairline())).when(on, |d| {
                            d.border_2().border_color(theme::toolbar_bg()).shadow(vec![BoxShadow {
                                color: theme::accent(),
                                offset: point(px(0.), px(0.)),
                                blur_radius: px(0.),
                                spread_radius: px(1.5),
                                inset: false,
                            }])
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.doc.markup.sheet.as_mut() {
                                s.color = c;
                            }
                            cx.notify();
                        })),
                );
            }
            row
        });
        let ready = if s.tab == Tab::Draw { !s.strokes.is_empty() } else { s.art(cx).is_some() };
        let panel = ModalPanel::new()
            .w(zpx(PAD_W + 40.))
            .rounded(zpx(12.))
            .p(zpx(20.))
            .flex()
            .flex_col()
            .gap(zpx(14.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(zpx(15.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("New Signature"))
                    .child(tabs),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .children(colors)
                    .child(div().flex_1())
                    .child(Button::new("sign-cancel", "Cancel").variant(ButtonVariant::Secondary).on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx))))
                    .child(
                        Button::new("sign-add", "Add Signature")
                            .variant(ButtonVariant::Primary)
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.add_signature(window, cx))),
                    ),
            );
        Some(
            Scrim::new("sign-scrim")
                .track_focus(&s.focus)
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(zpx(72.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_sheet(window, cx)))
                .child(panel)
                .into_any_element(),
        )
    }
}

/// A made-up signature's strokes, as a hand on the pad might draw them (dev steps)
pub fn sample_strokes() -> Vec<Vec<(f32, f32)>> {
    let mut a = Vec::new();
    for i in 0..=60 {
        let t = i as f32 / 60.;
        a.push((30. + t * 220., 95. - (t * 9.).sin() * 28. * (1. - t * 0.5) - t * 20.));
    }
    let mut b = Vec::new();
    for i in 0..=40 {
        let t = i as f32 / 40.;
        b.push((240. + t * 140., 80. + (t * 6.).cos() * 18.));
    }
    let c = vec![(60., 112.), (200., 108.), (360., 104.)];
    vec![a, b, c]
}

/// A picture file the right way up: a phone's photo is stored as the sensor saw it, with a note
/// (EXIF orientation) of how to turn it
fn decode_upright(path: &std::path::Path) -> Result<image::RgbaImage, String> {
    use image::ImageDecoder;
    let unreadable = || "That file isn't a PNG or JPEG picture Folio can read.".to_string();
    let mut dec = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .into_decoder()
        .map_err(|_| unreadable())?;
    let turn = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(dec).map_err(|_| unreadable())?;
    img.apply_orientation(turn);
    Ok(img.into_rgba8())
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[test]
    fn signature_drag_restores_event_delivery() {
        use objc2_app_kit::NSEvent;
        let before = NSEvent::isMouseCoalescingEnabled();
        let drag = super::SignatureDrag::begin();
        assert!(!NSEvent::isMouseCoalescingEnabled());
        drop(drag);
        assert_eq!(NSEvent::isMouseCoalescingEnabled(), before);
    }

    /// A JPEG of `w`×`h` with an EXIF orientation note
    fn jpeg_with_orientation(w: u32, h: u32, orientation: u8) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, _| if x < w / 2 { image::Rgb([20, 20, 30]) } else { image::Rgb([240, 240, 235]) });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&img).unwrap();
        // APP1 "Exif": a big-endian TIFF header and one IFD entry, 0x0112 (Orientation) SHORT
        let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        tiff.extend([orientation, 0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = jpeg[..2].to_vec();
        out.extend([0xFF, 0xE1]);
        out.extend(len.to_be_bytes());
        out.extend(app1);
        out.extend(&jpeg[2..]);
        out
    }

    #[test]
    fn a_photo_stored_on_its_side_comes_in_upright() {
        let d = std::env::temp_dir().join(format!("folio-sign-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // Stored 40×100 (as a phone held sideways saw it), to be shown turned a quarter: 100×40
        let p = d.join("turned.jpg");
        std::fs::write(&p, jpeg_with_orientation(40, 100, 6)).unwrap();
        assert_eq!(super::decode_upright(&p).unwrap().dimensions(), (100, 40));
        let p = d.join("upright.jpg");
        std::fs::write(&p, jpeg_with_orientation(40, 100, 1)).unwrap();
        assert_eq!(super::decode_upright(&p).unwrap().dimensions(), (40, 100));
        let _ = std::fs::remove_dir_all(&d);
    }
}
