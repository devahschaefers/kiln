//! Popover parts: the floating panel (and its scrolling, bounded form), the
//! small caps label, the row a menu entry sits in, and the divider. Each is a
//! component that forwards `Styled` and `ParentElement` (and, where the part
//! is interactive, `InteractiveElement`), so it chains like the div it
//! replaces. Their look is one [`PopoverLook`] in the installed theme.
//!
//! ```ignore
//! let mut panel = PopoverPanel::new(220.).bounded(max_h).child(PopoverLabel::new("Filter"));
//! panel = panel.child(PopoverItem::new(("acct", i), on).on_click(..).child(name));
//! ```

use crate::style::{merge, paint, state_style, under, Refinement};
use crate::theme::{Look, Paint, ShadowSpec, Slot, Theme, ThemeExt};
use crate::zoom::px;
use gpui_kit::{
    div, AnyElement, App, Div, ElementId, FontWeight, Hsla, InteractiveElement, Interactivity, IntoElement, Overflow,
    ParentElement, Pixels, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled,
    ViewElement, Window,
};

/// The floating panel
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelLook {
    pub pad_y: Slot<f32>,
    pub radius: Slot<f32>,
    /// A hairline: device pixels, not zoomed
    pub border_w: Slot<f32>,
    pub text: Slot<f32>,
    /// `bg`, `fg` (`Inherit` keeps the parent's text colour), `border`
    pub paint: Paint,
    pub shadow: Slot<ShadowSpec>,
}

/// The small caps label over a group of entries ("FILTER", "GO TO")
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopoverLabelLook {
    pub pad_x: Slot<f32>,
    pub pad_top: Slot<f32>,
    pub pad_bottom: Slot<f32>,
    pub text: Slot<f32>,
    pub weight: Slot<FontWeight>,
    pub fg: Slot<Hsla>,
    /// `Set(true)`: the label is shown in capitals
    pub uppercase: Slot<bool>,
}

/// One entry of a menu
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopoverItemLook {
    pub gap: Slot<f32>,
    pub pad_x: Slot<f32>,
    pub pad_y: Slot<f32>,
    pub rest: Paint,
    /// The current entry (the chosen filter, the screen you're on), laid
    /// over `rest`
    pub current: Paint,
    pub hover: Paint,
}

/// The rule between groups of entries
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerLook {
    /// Space above and below
    pub my: Slot<f32>,
    /// Thickness in points (zoomed)
    pub thickness: Slot<f32>,
    pub color: Slot<Hsla>,
}

/// How the popover parts look
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopoverLook {
    pub panel: PanelLook,
    pub label: PopoverLabelLook,
    pub item: PopoverItemLook,
    pub divider: DividerLook,
}

impl PopoverLook {
    /// Every field `Inherit`: a look that sets nothing, to build app looks from
    pub const INHERIT: PopoverLook = PopoverLook {
        panel: PanelLook {
            pad_y: Slot::Inherit,
            radius: Slot::Inherit,
            border_w: Slot::Inherit,
            text: Slot::Inherit,
            paint: Paint::INHERIT,
            shadow: Slot::Inherit,
        },
        label: PopoverLabelLook {
            pad_x: Slot::Inherit,
            pad_top: Slot::Inherit,
            pad_bottom: Slot::Inherit,
            text: Slot::Inherit,
            weight: Slot::Inherit,
            fg: Slot::Inherit,
            uppercase: Slot::Inherit,
        },
        item: PopoverItemLook {
            gap: Slot::Inherit,
            pad_x: Slot::Inherit,
            pad_y: Slot::Inherit,
            rest: Paint::INHERIT,
            current: Paint::INHERIT,
            hover: Paint::INHERIT,
        },
        divider: DividerLook { my: Slot::Inherit, thickness: Slot::Inherit, color: Slot::Inherit },
    };

    /// Each `Token` field taken from `token` (a token-derived look)
    pub fn or_token(&self, token: &PopoverLook) -> PopoverLook {
        let (p, tp) = (&self.panel, &token.panel);
        let (l, tl) = (&self.label, &token.label);
        let (i, ti) = (&self.item, &token.item);
        let (d, td) = (&self.divider, &token.divider);
        PopoverLook {
            panel: PanelLook {
                pad_y: p.pad_y.or_token(tp.pad_y),
                radius: p.radius.or_token(tp.radius),
                border_w: p.border_w.or_token(tp.border_w),
                text: p.text.or_token(tp.text),
                paint: p.paint.or_token(tp.paint),
                shadow: p.shadow.or_token(tp.shadow),
            },
            label: PopoverLabelLook {
                pad_x: l.pad_x.or_token(tl.pad_x),
                pad_top: l.pad_top.or_token(tl.pad_top),
                pad_bottom: l.pad_bottom.or_token(tl.pad_bottom),
                text: l.text.or_token(tl.text),
                weight: l.weight.or_token(tl.weight),
                fg: l.fg.or_token(tl.fg),
                uppercase: l.uppercase.or_token(tl.uppercase),
            },
            item: PopoverItemLook {
                gap: i.gap.or_token(ti.gap),
                pad_x: i.pad_x.or_token(ti.pad_x),
                pad_y: i.pad_y.or_token(ti.pad_y),
                rest: i.rest.or_token(ti.rest),
                current: i.current.or_token(ti.current),
                hover: i.hover.or_token(ti.hover),
            },
            divider: DividerLook {
                my: d.my.or_token(td.my),
                thickness: d.thickness.or_token(td.thickness),
                color: d.color.or_token(td.color),
            },
        }
    }

    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> PopoverLook {
        theme.look::<PopoverLook>().or_token(&PopoverLook::from_tokens(theme))
    }
}

impl Look for PopoverLook {
    fn from_tokens(t: &Theme) -> Self {
        let p = &t.palette;
        PopoverLook {
            panel: PanelLook {
                pad_y: Slot::Set(t.space.sm),
                radius: Slot::Set(t.radii.lg),
                border_w: Slot::Set(1.),
                text: Slot::Set(t.text.body.size),
                paint: Paint { bg: Slot::Set(p.overlay), fg: Slot::Set(p.fg), border: Slot::Set(p.border), icon: Slot::Inherit },
                shadow: Slot::Set(t.elevation.popover),
            },
            label: PopoverLabelLook {
                pad_x: Slot::Set(t.space.lg),
                pad_top: Slot::Set(t.space.xs),
                pad_bottom: Slot::Set(t.space.xs),
                text: Slot::Set(t.text.caption.size),
                weight: Slot::Set(FontWeight::MEDIUM),
                fg: Slot::Set(p.fg_subtle),
                uppercase: Slot::Set(true),
            },
            item: PopoverItemLook {
                gap: Slot::Set(t.space.sm),
                pad_x: Slot::Set(t.space.lg),
                // Halfway between the two smallest space steps
                pad_y: Slot::Set((t.space.xs + t.space.sm) / 2.),
                rest: Paint { fg: Slot::Set(p.fg_muted), ..Paint::INHERIT },
                current: Paint { fg: Slot::Set(p.fg), ..Paint::INHERIT },
                hover: Paint { bg: Slot::Set(p.fill_hover), fg: Slot::Set(p.fg), ..Paint::INHERIT },
            },
            divider: DividerLook { my: Slot::Set(t.space.sm), thickness: Slot::Set(1.), color: Slot::Set(p.border) },
        }
    }
}

/// `Styled` and `IntoElement` for a component over `self.base`, and
/// `ParentElement` straight into it unless the component places its own
/// content first
macro_rules! forward_styled_parent {
    ($t:ty) => {
        impl ParentElement for $t {
            fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
                self.base.extend(elements);
            }
        }
        forward_styled_parent!($t, own_children);
    };
    ($t:ty, own_children) => {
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
    };
}

/// The floating panel menus and popovers sit in. Clicks inside never reach
/// what's behind it (a menu's backdrop).
pub struct PopoverPanel {
    base: Div,
    width: f32,
    max_h: Option<Pixels>,
}

impl PopoverPanel {
    /// A panel `width` points wide (unzoomed)
    pub fn new(width: f32) -> Self {
        Self { base: div().occlude(), width, max_h: None }
    }

    /// Scroll (vertically only) rather than grow past `max_h`, so a panel
    /// never runs off a short window. The scrolling panel's element id is
    /// `"popover-panel"`.
    pub fn bounded(mut self, max_h: Pixels) -> Self {
        self.max_h = Some(max_h);
        self
    }

    fn look_style(look: &PanelLook, width: f32, max_h: Option<Pixels>) -> StyleRefinement {
        let mut s = Refinement::default().w(px(width));
        if let Some(y) = look.pad_y.value() {
            s = s.py(px(y));
        }
        if let Some(r) = look.radius.value() {
            s = s.rounded(px(r));
        }
        if let Some(w) = look.border_w.value() {
            s = s.border(gpui_kit::px(w));
        }
        s = paint(s, look.paint);
        if let Some(size) = look.text.value() {
            s = s.text_size(px(size));
        }
        if let Some(shadow) = look.shadow.value() {
            s = s.shadow(vec![shadow.box_shadow()]);
        }
        if let Some(h) = max_h {
            s = s.max_h(h);
            s.0.overflow.y = Some(Overflow::Scroll);
            s.0.restrict_scroll_to_axis = Some(true);
        }
        s.0
    }
}

impl RenderOnce for PopoverPanel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = PopoverLook::resolve(&cx.kiln_theme()).panel;
        let PopoverPanel { mut base, width, max_h } = self;
        under(Self::look_style(&look, width, max_h), base.style());
        match max_h {
            Some(_) => base.id("popover-panel").into_any_element(),
            None => base.into_any_element(),
        }
    }
}

forward_styled_parent!(PopoverPanel);

impl InteractiveElement for PopoverPanel {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

/// The small caps label over a group of entries
pub struct PopoverLabel {
    base: Div,
    label: SharedString,
    children: Vec<AnyElement>,
}

impl PopoverLabel {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { base: div(), label: label.into(), children: Vec::new() }
    }

    fn look_style(look: &PopoverLabelLook) -> StyleRefinement {
        let mut s = Refinement::default();
        if let Some(x) = look.pad_x.value() {
            s = s.px(px(x));
        }
        if let Some(t) = look.pad_top.value() {
            s = s.pt(px(t));
        }
        if let Some(b) = look.pad_bottom.value() {
            s = s.pb(px(b));
        }
        if let Some(size) = look.text.value() {
            s = s.text_size(px(size));
        }
        if let Some(w) = look.weight.value() {
            s = s.font_weight(w);
        }
        if let Some(fg) = look.fg.value() {
            s = s.text_color(fg);
        }
        s.0
    }

    /// The text as the look shows it
    fn text(look: &PopoverLabelLook, label: SharedString) -> SharedString {
        match look.uppercase.value() {
            Some(true) => label.to_uppercase().into(),
            _ => label,
        }
    }
}

impl RenderOnce for PopoverLabel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = PopoverLook::resolve(&cx.kiln_theme()).label;
        let PopoverLabel { mut base, label, children } = self;
        under(Self::look_style(&look), base.style());
        // The label first, as `div().child(label)` had it; children after
        base.child(Self::text(&look, label)).children(children)
    }
}

forward_styled_parent!(PopoverLabel, own_children);

impl ParentElement for PopoverLabel {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// One entry of a menu: a row that lights on hover. `current` marks the
/// entry that is in effect (the chosen filter, the screen you're on).
pub struct PopoverItem {
    base: Stateful<Div>,
    current: bool,
    hover: Option<Box<StyleRefinement>>,
}

impl PopoverItem {
    pub fn new(id: impl Into<ElementId>, current: bool) -> Self {
        Self { base: div().id(id), current, hover: None }
    }

    /// Merged over the look's hover and any earlier `.hover` (never asserts)
    pub fn hover(mut self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self {
        merge(&mut self.hover, f);
        self
    }

    fn look_style(look: &PopoverItemLook, current: bool) -> StyleRefinement {
        let mut s = Refinement::default().flex().items_center();
        if let Some(g) = look.gap.value() {
            s = s.gap(px(g));
        }
        if let Some(x) = look.pad_x.value() {
            s = s.px(px(x));
        }
        if let Some(y) = look.pad_y.value() {
            s = s.py(px(y));
        }
        s = s.cursor_pointer();
        let rest = if current { look.current.over(look.rest) } else { look.rest };
        paint(s, rest).0
    }
}

impl RenderOnce for PopoverItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = PopoverLook::resolve(&cx.kiln_theme()).item;
        let PopoverItem { mut base, current, hover } = self;
        under(Self::look_style(&look, current), base.style());
        let h = state_style(look.hover, hover);
        base.hover(move |_| h)
    }
}

forward_styled_parent!(PopoverItem);

impl InteractiveElement for PopoverItem {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for PopoverItem {}

/// The rule between groups of entries
pub struct PopoverDivider {
    base: Div,
}

impl PopoverDivider {
    pub fn new() -> Self {
        Self { base: div() }
    }

    fn look_style(look: &DividerLook) -> StyleRefinement {
        let mut s = Refinement::default();
        if let Some(m) = look.my.value() {
            s = s.my(px(m));
        }
        if let Some(t) = look.thickness.value() {
            s = s.h(px(t));
        }
        if let Some(c) = look.color.value() {
            s = s.bg(c);
        }
        s.0
    }
}

impl Default for PopoverDivider {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for PopoverDivider {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = PopoverLook::resolve(&cx.kiln_theme()).divider;
        let PopoverDivider { mut base } = self;
        under(Self::look_style(&look), base.style());
        base
    }
}

forward_styled_parent!(PopoverDivider);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{install, Appearance, Palette};
    use gpui_kit::{canvas, hsla, Bounds, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    fn red() -> Hsla {
        hsla(0., 1., 0.5, 1.)
    }

    #[test]
    fn an_app_look_falls_back_to_tokens_where_it_says_token() {
        let mut t = Theme::dark();
        let tokens = PopoverLook::from_tokens(&t);
        assert_eq!(PopoverLook::resolve(&t), tokens, "no look installed: the tokens'");

        let mut app = PopoverLook::INHERIT;
        app.panel.radius = Slot::Set(3.);
        app.item.pad_y = Slot::Token;
        t.set_look(app);
        let r = PopoverLook::resolve(&t);
        assert_eq!(r.panel.radius, Slot::Set(3.));
        assert_eq!(r.item.pad_y, tokens.item.pad_y);
        assert_eq!(r.panel.text, Slot::Inherit, "Inherit stays Inherit");
    }

    #[test]
    fn labels_are_capitals_only_when_the_look_says_so() {
        let mut look = PopoverLook::from_tokens(&Theme::dark()).label;
        assert_eq!(PopoverLabel::text(&look, "Go to".into()).as_ref(), "GO TO");
        look.uppercase = Slot::Inherit;
        assert_eq!(PopoverLabel::text(&look, "Go to".into()).as_ref(), "Go to");
    }

    #[test]
    fn the_current_entry_lays_its_paint_over_rest() {
        let look = PopoverItemLook {
            rest: Paint { fg: Slot::Set(hsla(0., 0., 0.5, 1.)), bg: Slot::Set(red()), ..Paint::INHERIT },
            current: Paint { fg: Slot::Set(hsla(0., 0., 1., 1.)), ..Paint::INHERIT },
            ..PopoverLook::INHERIT.item
        };
        let rest = PopoverItem::look_style(&look, false);
        let cur = PopoverItem::look_style(&look, true);
        assert_eq!(rest.text.color, Some(hsla(0., 0., 0.5, 1.)));
        assert_eq!(cur.text.color, Some(hsla(0., 0., 1., 1.)));
        assert_eq!(cur.background, rest.background, "rest's background shows through");
    }

    #[test]
    fn a_bounded_panel_scrolls_on_one_axis_only() {
        let look = PopoverLook::from_tokens(&Theme::dark()).panel;
        let open = PopoverPanel::look_style(&look, 200., None);
        assert_eq!(open.overflow.y, None);
        assert_eq!(open.max_size.height, None);
        let bounded = PopoverPanel::look_style(&look, 200., Some(gpui_kit::px(90.)));
        assert_eq!(bounded.overflow.y, Some(Overflow::Scroll));
        assert_eq!(bounded.restrict_scroll_to_axis, Some(true));
        assert!(bounded.max_size.height.is_some());
    }

    #[test]
    fn panels_and_rows_lay_out_from_the_look_and_call_sites_win() {
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        type Probe = Rc<Cell<Bounds<Pixels>>>;
        let (panel, row, rule): (Probe, Probe, Probe) = Default::default();
        let (p2, r2, d2) = (panel.clone(), row.clone(), rule.clone());

        struct View(Probe, Probe, Probe);
        impl gpui_kit::Render for View {
            fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
                let probe = |cell: Probe| canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                let tall = || div().h(gpui_kit::px(50.));
                div().child(
                    PopoverPanel::new(200.)
                        .bounded(gpui_kit::px(120.))
                        .relative()
                        .child(probe(self.0.clone()))
                        .child(PopoverItem::new("a", true).relative().child(probe(self.1.clone())).child(tall()))
                        .child(PopoverDivider::new().relative().child(probe(self.2.clone())))
                        .child(tall())
                        .child(tall()),
                )
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(|cx| {
            let mut t = Theme::new(Appearance::Dark, Palette::neutral_dark());
            let mut look = PopoverLook::from_tokens(&t);
            look.panel.pad_y = Slot::Set(10.);
            look.panel.border_w = Slot::Inherit; // so the probe's box is the panel's
            look.item.pad_y = Slot::Set(5.);
            look.divider = DividerLook { my: Slot::Set(4.), thickness: Slot::Set(2.), color: Slot::Set(red()) };
            t.set_look(look);
            install(t, cx);
        });
        let (_view, vcx) = cx.add_window_view(|_, _| View(p2, r2, d2));
        vcx.run_until_parked();
        let (panel, row, rule) = (panel.get(), row.get(), rule.get());
        assert_eq!(panel.size.width, gpui_kit::px(200.), "the width it was made with");
        assert_eq!(panel.size.height, gpui_kit::px(120.), "bounded: 10 + 60 + 8 + 100 + 10 would overflow");
        assert_eq!(row.size.height, gpui_kit::px(60.), "50 plus the look's 5 above and below");
        assert_eq!(row.origin.y, panel.origin.y + gpui_kit::px(10.), "the panel's padding");
        assert_eq!(rule.size.height, gpui_kit::px(2.));
        assert_eq!(rule.origin.y, row.origin.y + row.size.height + gpui_kit::px(4.));
    }
}
