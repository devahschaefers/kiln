//! The in-between states: what a screen shows while it loads, when it
//! fails, and when there's nothing there.
//!
//! - [`Ghost`]: a placeholder block in the shape of what's coming (breathe a
//!   group of them with [`crate::motion::Breathe`]).
//! - [`Message`]: a glyph in a soft disc, a title, a sentence, then actions
//!   ("Couldn't reach Spotify · Try again", "Your library is empty · Search").
//! - [`Notice`]: one quiet centred line ("Nothing in Drafts").

use crate::style::{under, Refinement};
use crate::theme::{Look, Slot, Theme, ThemeExt};
use crate::zoom::{px, BuiltAt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    div, svg, AnyElement, App, Div, FontWeight, Hsla, IntoElement, ParentElement, RenderOnce, SharedString,
    StyleRefinement, Styled, ViewElement, Window,
};

/// A placeholder block
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GhostLook {
    pub bg: Slot<Hsla>,
    /// The corner radius is half the block's height, up to this
    pub max_radius: Slot<f32>,
}

/// The centred message
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MessageLook {
    /// Above the disc
    pub pad_top: Slot<f32>,
    /// The disc behind the glyph: its diameter and ground
    pub badge: Slot<f32>,
    pub badge_bg: Slot<Hsla>,
    pub glyph: Slot<f32>,
    pub glyph_color: Slot<Hsla>,
    /// Between the disc and the title
    pub title_gap: Slot<f32>,
    pub title_text: Slot<f32>,
    pub title_weight: Slot<FontWeight>,
    pub title_fg: Slot<Hsla>,
    /// Between the title and the sentence
    pub detail_gap: Slot<f32>,
    pub detail_max_w: Slot<f32>,
    pub detail_text: Slot<f32>,
    pub detail_line: Slot<f32>,
    pub detail_fg: Slot<Hsla>,
    /// Between the sentence (or title) and the actions
    pub actions_gap: Slot<f32>,
}

/// The one-line notice
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoticeLook {
    pub pad_y: Slot<f32>,
    pub text: Slot<f32>,
    pub fg: Slot<Hsla>,
}

/// How the in-between states look
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatesLook {
    pub ghost: GhostLook,
    pub message: MessageLook,
    pub notice: NoticeLook,
}

impl StatesLook {
    /// Every field `Inherit`
    pub const INHERIT: StatesLook = StatesLook {
        ghost: GhostLook { bg: Slot::Inherit, max_radius: Slot::Inherit },
        message: MessageLook {
            pad_top: Slot::Inherit,
            badge: Slot::Inherit,
            badge_bg: Slot::Inherit,
            glyph: Slot::Inherit,
            glyph_color: Slot::Inherit,
            title_gap: Slot::Inherit,
            title_text: Slot::Inherit,
            title_weight: Slot::Inherit,
            title_fg: Slot::Inherit,
            detail_gap: Slot::Inherit,
            detail_max_w: Slot::Inherit,
            detail_text: Slot::Inherit,
            detail_line: Slot::Inherit,
            detail_fg: Slot::Inherit,
            actions_gap: Slot::Inherit,
        },
        notice: NoticeLook { pad_y: Slot::Inherit, text: Slot::Inherit, fg: Slot::Inherit },
    };

    /// Each `Token` field taken from `token`
    pub fn or_token(&self, token: &StatesLook) -> StatesLook {
        let (g, tg) = (&self.ghost, &token.ghost);
        let (m, tm) = (&self.message, &token.message);
        let (n, tn) = (&self.notice, &token.notice);
        StatesLook {
            ghost: GhostLook { bg: g.bg.or_token(tg.bg), max_radius: g.max_radius.or_token(tg.max_radius) },
            message: MessageLook {
                pad_top: m.pad_top.or_token(tm.pad_top),
                badge: m.badge.or_token(tm.badge),
                badge_bg: m.badge_bg.or_token(tm.badge_bg),
                glyph: m.glyph.or_token(tm.glyph),
                glyph_color: m.glyph_color.or_token(tm.glyph_color),
                title_gap: m.title_gap.or_token(tm.title_gap),
                title_text: m.title_text.or_token(tm.title_text),
                title_weight: m.title_weight.or_token(tm.title_weight),
                title_fg: m.title_fg.or_token(tm.title_fg),
                detail_gap: m.detail_gap.or_token(tm.detail_gap),
                detail_max_w: m.detail_max_w.or_token(tm.detail_max_w),
                detail_text: m.detail_text.or_token(tm.detail_text),
                detail_line: m.detail_line.or_token(tm.detail_line),
                detail_fg: m.detail_fg.or_token(tm.detail_fg),
                actions_gap: m.actions_gap.or_token(tm.actions_gap),
            },
            notice: NoticeLook { pad_y: n.pad_y.or_token(tn.pad_y), text: n.text.or_token(tn.text), fg: n.fg.or_token(tn.fg) },
        }
    }

    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> StatesLook {
        theme.look::<StatesLook>().or_token(&StatesLook::from_tokens(theme))
    }
}

impl Look for StatesLook {
    fn from_tokens(t: &Theme) -> Self {
        let p = &t.palette;
        StatesLook {
            ghost: GhostLook { bg: Slot::Set(p.fill_hover), max_radius: Slot::Set(t.radii.md) },
            message: MessageLook {
                pad_top: Slot::Set(t.space.xl * 4.),
                badge: Slot::Set(t.space.xl * 2.),
                badge_bg: Slot::Set(p.fill_hover),
                glyph: Slot::Set(t.text.title.line - t.space.xs),
                glyph_color: Slot::Set(p.fg_muted),
                title_gap: Slot::Set(t.space.lg),
                title_text: Slot::Set(t.text.title.size),
                title_weight: Slot::Set(FontWeight::SEMIBOLD),
                title_fg: Slot::Set(p.fg),
                detail_gap: Slot::Set(t.space.sm),
                detail_max_w: Slot::Set(t.space.xl * 16.),
                detail_text: Slot::Set(t.text.body.size),
                detail_line: Slot::Set(t.text.body.line),
                detail_fg: Slot::Set(p.fg_muted),
                actions_gap: Slot::Set(t.space.lg),
            },
            notice: NoticeLook { pad_y: Slot::Set(t.space.xl * 2.), text: Slot::Set(t.text.body.size), fg: Slot::Set(p.fg_subtle) },
        }
    }
}

/// A placeholder block `w` × `h` points, in the shape of what's coming.
/// Its radius is the look's (half its height, capped); round it otherwise at
/// the call site (`.rounded_full()`), which wins.
pub struct Ghost {
    at: BuiltAt,
    base: Div,
    w: f32,
    h: f32,
}

impl Ghost {
    pub fn new(w: f32, h: f32) -> Self {
        Self { at: BuiltAt::here(), base: div(), w, h }
    }

    fn look_style(look: &GhostLook, w: f32, h: f32) -> StyleRefinement {
        let mut s = Refinement::default().flex_none().w(px(w)).h(px(h));
        if let Some(max) = look.max_radius.value() {
            s = s.rounded(px((h / 2.).min(max)));
        }
        if let Some(bg) = look.bg.value() {
            s = s.bg(bg);
        }
        s.0
    }
}

impl RenderOnce for Ghost {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = StatesLook::resolve(&cx.kiln_theme()).ghost;
            let Ghost { mut base, w, h, at: _ } = self;
            under(Self::look_style(&look, w, h), base.style());
            base
        })
    }
}

/// A centred message: a glyph in a soft disc, a title, a sentence (left out
/// when empty), then the actions, if any
pub struct Message {
    at: BuiltAt,
    base: Div,
    icon: SharedString,
    title: SharedString,
    detail: SharedString,
    actions: Option<AnyElement>,
}

impl Message {
    pub fn new(icon: impl Into<SharedString>, title: impl Into<SharedString>, detail: impl Into<SharedString>) -> Self {
        Self { at: BuiltAt::here(), base: div(), icon: icon.into(), title: title.into(), detail: detail.into(), actions: None }
    }

    /// What to do about it: a button, or a column of them
    pub fn actions(mut self, actions: Option<AnyElement>) -> Self {
        self.actions = actions;
        self
    }

    fn badge(look: &MessageLook, icon: SharedString) -> Div {
        let mut glyph = svg().path(icon);
        if let Some(size) = look.glyph.value() {
            glyph = glyph.size(px(size));
        }
        if let Some(color) = look.glyph_color.value() {
            glyph = glyph.text_color(color);
        }
        let mut d = div();
        if let Some(size) = look.badge.value() {
            d = d.size(px(size));
        }
        d = d.rounded_full();
        if let Some(bg) = look.badge_bg.value() {
            d = d.bg(bg);
        }
        d.flex().items_center().justify_center().child(glyph)
    }

    fn title(look: &MessageLook, title: SharedString) -> Div {
        let mut d = div();
        if let Some(gap) = look.title_gap.value() {
            d = d.mt(px(gap));
        }
        if let Some(size) = look.title_text.value() {
            d = d.text_size(px(size));
        }
        if let Some(w) = look.title_weight.value() {
            d = d.font_weight(w);
        }
        if let Some(fg) = look.title_fg.value() {
            d = d.text_color(fg);
        }
        d.child(title)
    }

    fn detail(look: &MessageLook, detail: SharedString) -> Div {
        let mut d = div();
        if let Some(gap) = look.detail_gap.value() {
            d = d.mt(px(gap));
        }
        if let Some(w) = look.detail_max_w.value() {
            d = d.max_w(px(w));
        }
        d = d.text_center();
        if let Some(size) = look.detail_text.value() {
            d = d.text_size(px(size));
        }
        if let Some(line) = look.detail_line.value() {
            d = d.line_height(px(line));
        }
        if let Some(fg) = look.detail_fg.value() {
            d = d.text_color(fg);
        }
        d.child(detail)
    }
}

impl RenderOnce for Message {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = StatesLook::resolve(&cx.kiln_theme()).message;
            let Message { mut base, icon, title, detail, actions, at: _ } = self;
            let mut s = Refinement::default().flex().flex_col().items_center();
            if let Some(top) = look.pad_top.value() {
                s = s.pt(px(top));
            }
            under(s.0, base.style());
            let gap = look.actions_gap.value();
            base.child(Self::badge(&look, icon))
                .child(Self::title(&look, title))
                .when(!detail.is_empty(), |d| d.child(Self::detail(&look, detail)))
                .when_some(actions, |d, a| d.child(div().when_some(gap, |d, g| d.mt(px(g))).child(a)))
        })
    }
}

/// One quiet centred line: what isn't there ("Nothing in Drafts")
pub struct Notice {
    at: BuiltAt,
    base: Div,
    text: SharedString,
}

impl Notice {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { at: BuiltAt::here(), base: div(), text: text.into() }
    }

    fn look_style(look: &NoticeLook) -> StyleRefinement {
        let mut s = Refinement::default();
        if let Some(y) = look.pad_y.value() {
            s = s.py(px(y));
        }
        s = s.text_center();
        if let Some(size) = look.text.value() {
            s = s.text_size(px(size));
        }
        if let Some(fg) = look.fg.value() {
            s = s.text_color(fg);
        }
        s.0
    }
}

impl RenderOnce for Notice {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = StatesLook::resolve(&cx.kiln_theme()).notice;
            let Notice { mut base, text, at: _ } = self;
            under(Self::look_style(&look), base.style());
            base.child(text)
        })
    }
}

macro_rules! styled_component {
    ($($t:ty),*) => {$(
        impl Styled for $t {
            fn style(&mut self) -> &mut StyleRefinement {
                self.base.style()
            }
        }

        impl IntoElement for $t {
            type Element = ViewElement<Self>;

            #[track_caller]
            fn into_element(self) -> Self::Element {
                ViewElement::new(self)
            }
        }
    )*};
}

styled_component!(Ghost, Message, Notice);

impl ParentElement for Ghost {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{install, Appearance, Palette};
    use gpui_kit::{canvas, hsla, Bounds, Pixels, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn a_ghost_rounds_by_half_its_height_up_to_the_cap() {
        let look = GhostLook { bg: Slot::Set(hsla(0., 0., 0.2, 1.)), max_radius: Slot::Set(6.) };
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        let thin = Ghost::look_style(&look, 100., 8.);
        let tall = Ghost::look_style(&look, 48., 48.);
        let want = |r: f32| Refinement::default().rounded(gpui_kit::px(r)).0.corner_radii;
        assert_eq!(thin.corner_radii, want(4.));
        assert_eq!(tall.corner_radii, want(6.));
        let flat = Ghost::look_style(&GhostLook { max_radius: Slot::Inherit, ..look }, 48., 48.);
        assert_eq!(flat.corner_radii, Default::default(), "Inherit: square");
    }

    #[test]
    fn an_app_look_falls_back_to_tokens_where_it_says_token() {
        let mut t = Theme::dark();
        let tokens = StatesLook::from_tokens(&t);
        assert_eq!(StatesLook::resolve(&t), tokens);
        let mut app = StatesLook::INHERIT;
        app.message.badge = Slot::Set(44.);
        app.notice.fg = Slot::Token;
        t.set_look(app);
        let r = StatesLook::resolve(&t);
        assert_eq!(r.message.badge, Slot::Set(44.));
        assert_eq!(r.notice.fg, tokens.notice.fg);
        assert_eq!(r.ghost.bg, Slot::Inherit);
    }

    #[test]
    fn a_message_stacks_disc_title_sentence_and_actions_from_the_look() {
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        type Probe = Rc<Cell<Bounds<Pixels>>>;
        let (whole, action, short): (Probe, Probe, Probe) = Default::default();
        let (w2, a2, s2) = (whole.clone(), action.clone(), short.clone());

        struct View(Probe, Probe, Probe);
        impl gpui_kit::Render for View {
            fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
                let probe = |cell: Probe| canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                let button = div().relative().w(gpui_kit::px(30.)).h(gpui_kit::px(10.)).child(probe(self.1.clone()));
                div()
                    .flex()
                    .items_start()
                    .child(Message::new("x.svg", "Title", "A sentence.").actions(Some(button.into_any_element())).relative().child_probe(probe(self.0.clone())))
                    .child(Message::new("x.svg", "Title", "").relative().child_probe(probe(self.2.clone())))
            }
        }
        trait ChildProbe {
            fn child_probe(self, probe: impl IntoElement) -> Div;
        }
        impl ChildProbe for Message {
            fn child_probe(self, probe: impl IntoElement) -> Div {
                div().relative().child(self).child(probe)
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(|cx| {
            let mut t = Theme::new(Appearance::Dark, Palette::neutral_dark());
            let mut look = StatesLook::from_tokens(&t);
            look.message.pad_top = Slot::Set(10.);
            look.message.badge = Slot::Set(20.);
            look.message.title_gap = Slot::Set(5.);
            look.message.detail_gap = Slot::Set(3.);
            look.message.actions_gap = Slot::Set(7.);
            t.set_look(look);
            install(t, cx);
        });
        let (_view, vcx) = cx.add_window_view(|_, _| View(w2, a2, s2));
        vcx.run_until_parked();
        let (whole, action, short) = (whole.get(), action.get(), short.get());
        assert!(short.size.height < whole.size.height, "no sentence, no actions: shorter");
        assert_eq!(action.origin.y + action.size.height, whole.origin.y + whole.size.height, "the actions come last");
        assert!(action.origin.y > whole.origin.y + gpui_kit::px(10. + 20. + 5. + 3. + 7.), "below the padding, disc and gaps");
    }
}
