//! Painting the lyrics by hand. GPUI has no gradient-clipped text, no text
//! shadow and no transforms for text, so the effects are built from what it
//! does have: glyphs at any position, size and alpha, and clip rectangles.
//!
//! - **Fill**: a word being sung is painted twice, dim and bright, each
//!   clipped to its side of a moving edge, with a few strips of in-between
//!   alpha across the edge so it reads as a soft wipe.
//! - **Glow**: the lit part of the word painted again in a ring around
//!   itself at low alpha.
//! - **Lift**: a y offset per word (per letter for a held word).
//! - **Scale**: the line's font size, in half-pixel steps so the glyph cache
//!   stays small.

use super::layout::{self, Block, Row, WordBox, BACKGROUND_SCALE};
use super::{LyricsView, ANCHOR};
use gpui_kit::*;
use markify_lyrics::timing::{curve, ease_in_out, ease_out_cubic};
use markify_lyrics::{Line, LineKind, Lyrics, Side};

/// A resting line is this much smaller than the one being sung
const REST_SCALE: f32 = 0.93;
/// Alpha of the words not yet sung in the active line
const UNSUNG: f32 = 0.40;
/// Resting lines, by distance from the anchor: next to it, and far from it
const REST_NEAR: f32 = 0.46;
const REST_FAR: f32 = 0.17;
/// Lines already sung sit a little further back than the ones to come
const PAST: f32 = 0.82;
/// Background vocals, relative to a lead line in the same state
const BACKGROUND_ALPHA: f32 = 0.74;
/// Plain (untimed) lyrics are all equally readable
const PLAIN: f32 = 0.82;
/// Width of the soft edge of the fill, in ems; wider when the word times are
/// estimates
const FEATHER: f32 = 0.42;
const FEATHER_ESTIMATED: f32 = 0.75;
/// Glow on lines whose word times are estimated
const GLOW_ESTIMATED: f32 = 0.6;
/// The glow: copies of the word on rings around it, as (radius in ems,
/// alpha per copy, copies). Close rings are few and faint so the word isn't
/// thickened; the far ones carry the light out to about a quarter em.
const GLOW_RINGS: [(f32, f32, usize); 5] = [(0.030, 0.024, 8), (0.070, 0.020, 10), (0.130, 0.014, 12), (0.200, 0.009, 14), (0.280, 0.005, 16)];
/// The glow fades across the fill edge in this many bands (it is too soft
/// to show them)
const GLOW_BANDS: usize = 5;

/// Word lift over its own time (0..1), in ems: starts a hair low, rises as
/// it is sung, settles just above where it began
const LIFT: [(f32, f32); 3] = [(0.0, 0.012), (0.85, -0.034), (1.0, -0.016)];
/// Glow over the word's time: quick in, held, gone as the word ends
const GLOW: [(f32, f32); 4] = [(0.0, 0.0), (0.15, 1.0), (0.6, 1.0), (1.0, 0.25)];

fn white(alpha: f32) -> Hsla {
    hsla(0., 0., 1., alpha.clamp(0.0, 1.0))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    ease_in_out(((x - from) / (to - from)).clamp(0.0, 1.0))
}

fn quantize(size: f32) -> f32 {
    (size * 2.0).round() / 2.0
}

/// What one frame needs to know to paint a line
#[derive(Clone, Copy)]
struct Frame {
    /// Track position, ms
    t: f64,
    synced: bool,
    /// Width of the fill's soft edge, in ems
    feather: f32,
    /// How strongly sung words glow, 0..=1
    glow: f32,
    /// The text column
    left: f32,
    right: f32,
    /// The area
    top: f32,
    height: f32,
    browsing: bool,
    /// Device pixels per point
    scale: f32,
}

/// Paint the page into `bounds` and remember where each line landed
pub fn page(view: &mut LyricsView, lyrics: &Lyrics, bounds: Bounds<Pixels>, hitbox: &Hitbox, window: &mut Window, cx: &mut Context<LyricsView>) {
    let t = view.tick(bounds.size, window);
    let Some(page) = view.page.take() else { return };
    let (w, h): (f32, f32) = (bounds.size.width.into(), bounds.size.height.into());
    let (col_x, column) = layout::column(w);
    let frame = Frame {
        t,
        synced: lyrics.is_synced(),
        feather: FEATHER,
        glow: 1.0,
        left: f32::from(bounds.origin.x) + col_x,
        right: f32::from(bounds.origin.x) + col_x + column,
        top: bounds.origin.y.into(),
        height: h,
        browsing: view.browsing(),
        scale: window.scale_factor(),
    };
    let user = view.user_offset();
    view.hits.clear();

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let mut y = 0.0;
        for (i, block) in page.blocks.iter().enumerate() {
            let Some(line) = lyrics.lines.get(i) else { break };
            let anim = &view.anims[i];
            let open = anim.open.position.clamp(0.0, 1.2);
            y += block.gap * open;
            let top = frame.top + y - anim.offset.position - user;
            y += block.height * open;
            if top + block.height < frame.top - block.size || top > frame.top + h + block.size {
                continue;
            }
            let emph = anim.emph.position.clamp(0.0, 1.0);
            if line.is_interlude() {
                if open > 0.02 {
                    dots(window, &frame, line, block, top, open);
                }
                continue;
            }
            let hovered = view.hovered == Some(i) && frame.synced;
            // Guessed word times get a wider, softer edge and less glow:
            // the page shouldn't look surer than it is
            let frame = if line.estimated { Frame { feather: FEATHER_ESTIMATED, glow: GLOW_ESTIMATED, ..frame } } else { frame };
            let rect = paint_line(window, cx, &frame, line, block, top, emph, hovered);
            if frame.synced {
                view.hits.push((rect, i));
            }
        }
    });
    if view.hovered.is_some() {
        window.set_cursor_style(CursorStyle::PointingHand, hitbox);
    }
    view.page = Some(page);
    if view.moving {
        // A spring is still travelling: draw again even while paused
        window.request_animation_frame();
    }
}

/// How visible a resting line is at height `center` in the area: brightest
/// next to the anchor, fading with distance and at the area's edges
fn rest_alpha(frame: &Frame, center: f32, past: bool) -> (f32, f32) {
    let rel = (center - frame.top) / frame.height;
    let d = rel - ANCHOR;
    let rest = if !frame.synced {
        PLAIN
    } else if d >= 0.0 {
        lerp(REST_NEAR, REST_FAR, smoothstep(0.03, 0.52, d))
    } else {
        lerp(REST_NEAR, REST_FAR, smoothstep(0.03, 0.30, -d)) * if past { PAST } else { 1.0 }
    };
    let edge = smoothstep(0.015, 0.13, rel) * (1.0 - smoothstep(0.80, 0.97, rel));
    (rest, edge)
}

/// Paint one sung line; returns the rectangle a click on it should hit
#[allow(clippy::too_many_arguments)]
fn paint_line(window: &mut Window, cx: &mut App, frame: &Frame, line: &Line, block: &Block, top: f32, emph: f32, hovered: bool) -> Bounds<Pixels> {
    let background = line.kind == LineKind::Background;
    let font = if background { layout::background_font() } else { layout::lead_font() };
    let past = frame.t >= line.end as f64;
    let (mut rest, edge) = rest_alpha(frame, top + block.height * 0.5, past);
    if frame.browsing {
        rest = rest.max(0.5);
    }
    if hovered {
        rest = rest.max(0.86);
    }
    let voice = if background { BACKGROUND_ALPHA } else { 1.0 };
    let dim = lerp(rest, UNSUNG, emph) * voice * edge;
    let bright = lerp(rest, 1.0, emph) * if background { lerp(1.0, 0.86, emph) * lerp(voice, 1.0, emph) } else { 1.0 } * edge;

    let scale = if frame.synced { lerp(REST_SCALE, 1.0, ease_out_cubic(emph)) } else { 1.0 };
    let size = quantize(block.size * scale);
    let s = size / block.size;
    let lead_size = if background { block.size / BACKGROUND_SCALE } else { block.size };

    let mut left = f32::MAX;
    let mut right = f32::MIN;
    for (r, row) in block.rows.iter().enumerate() {
        let row_top = top + r as f32 * block.row_h;
        let x0 = match block.side {
            Side::Left => frame.left,
            Side::Right => frame.right - row.width * s,
        };
        left = left.min(x0);
        right = right.max(x0 + row.width * s);
        if dim <= 0.004 && bright <= 0.004 {
            continue;
        }
        paint_row(window, cx, frame, line, row, &font, size, s, lead_size, x0, row_top, block.row_h, emph, dim, bright);
    }
    let pad = 10.0;
    Bounds { origin: point(px(left - pad), px(top - pad * 0.5)), size: size2(right - left + pad * 2.0, block.height + pad) }
}

fn size2(w: f32, h: f32) -> Size<Pixels> {
    size(px(w.max(0.0)), px(h.max(0.0)))
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    window: &mut Window,
    cx: &mut App,
    frame: &Frame,
    line: &Line,
    row: &Row,
    font: &Font,
    size: f32,
    s: f32,
    lead_size: f32,
    x0: f32,
    row_top: f32,
    row_h: f32,
    emph: f32,
    dim: f32,
    bright: f32,
) {
    for word in &row.words {
        let x = x0 + word.x * s;
        let timed = word.index.and_then(|i| line.words.get(i)).filter(|_| frame.synced);
        let Some(timed) = timed else {
            // Untimed text: one even tone
            glyphs(window, cx, &word.text, font, size, x, row_top, row_h, dim);
            continue;
        };
        if emph <= 0.003 {
            glyphs(window, cx, &word.text, font, size, x, row_top, row_h, dim);
            continue;
        }
        let fill = timed.progress(frame.t);
        let duration = timed.duration().max(1) as f32;
        // The word's own time, running on past its end
        let u = ((frame.t - timed.start as f64) as f32) / duration;
        let after = ((frame.t - timed.end as f64) as f32 / 1000.0).max(0.0);

        if word.letters.is_empty() {
            let lift = lift_at(u, after) * lead_size * emph;
            let glow = glow_at(u, after) * emph;
            sung(window, cx, frame, &word.text, font, size, x, row_top + lift, row_h, word.w * s, fill, dim, bright, glow, lead_size);
        } else {
            held(window, cx, frame, word, font, size, s, x, row_top, row_h, fill, u, after, dim, bright, emph, lead_size);
        }
    }
}

fn lift_at(u: f32, after: f32) -> f32 {
    if u <= 0.0 {
        LIFT[0].1
    } else if u < 1.0 {
        curve(&LIFT, u)
    } else {
        // Settle back to the line
        LIFT[2].1 * (-after / 0.35).exp()
    }
}

fn glow_at(u: f32, after: f32) -> f32 {
    if u <= 0.0 {
        0.0
    } else if u < 1.0 {
        curve(&GLOW, u).clamp(0.0, 1.0)
    } else {
        GLOW[3].1 * (-after / 0.6).exp()
    }
}

/// A held word, letter by letter: each letter takes its share of the word's
/// time, rises twice as far and glows brighter
#[allow(clippy::too_many_arguments)]
fn held(
    window: &mut Window,
    cx: &mut App,
    frame: &Frame,
    word: &WordBox,
    font: &Font,
    size: f32,
    s: f32,
    x: f32,
    row_top: f32,
    row_h: f32,
    fill: f32,
    u: f32,
    after: f32,
    dim: f32,
    bright: f32,
    emph: f32,
    lead_size: f32,
) {
    let n = word.letters.len() as f32;
    for (k, letter) in word.letters.iter().enumerate() {
        let k = k as f32;
        let letter_fill = (fill * n - k).clamp(0.0, 1.0);
        // The letter's rise starts with its fill and lasts to the word's end
        let start = k / n;
        let local = if u <= start { 0.0 } else { ((u - start) / (1.0 - start).max(0.08)).min(1.0) };
        let done = u >= 1.0;
        let lift = if done { lift_at(1.0, after) } else { curve(&LIFT, local) * 2.0 } * lead_size * emph;
        let glow = if done { glow_at(1.0, after) } else { curve(&GLOW, local).clamp(0.0, 1.0) * 1.6 } * emph;
        sung(window, cx, frame, &letter.text, font, size, x + letter.x * s, row_top + lift, row_h, letter.w * s, letter_fill, dim, bright, glow, lead_size);
    }
}

#[allow(clippy::too_many_arguments)]
fn glyphs(window: &mut Window, cx: &mut App, text: &SharedString, font: &Font, size: f32, x: f32, y: f32, row_h: f32, alpha: f32) {
    if alpha <= 0.004 {
        return;
    }
    let shaped = layout::shape(window, text.clone(), font, size, white(alpha));
    shaped.paint(point(px(x), px(y)), px(row_h), TextAlign::Left, None, window, cx).ok();
}

/// A word (or letter) of the active line: dim ahead of the fill edge, bright
/// behind it, soft across it, with a glow on the bright part
#[allow(clippy::too_many_arguments)]
fn sung(
    window: &mut Window,
    cx: &mut App,
    frame: &Frame,
    text: &SharedString,
    font: &Font,
    size: f32,
    x: f32,
    y: f32,
    row_h: f32,
    w: f32,
    fill: f32,
    dim: f32,
    bright: f32,
    glow: f32,
    lead_size: f32,
) {
    if fill <= 0.0 {
        glyphs(window, cx, text, font, size, x, y, row_h, dim);
        return;
    }
    let strength = glow * frame.glow * (bright - dim).max(0.0);
    // The glow: the word again, in rings around itself, faint
    let halo = |window: &mut Window, cx: &mut App, strength: f32| {
        if strength <= 0.012 {
            return;
        }
        for (radius, alpha, steps) in GLOW_RINGS {
            for k in 0..steps {
                let a = (k as f32 + 0.5) / steps as f32 * std::f32::consts::TAU;
                glyphs(window, cx, text, font, size, x + a.cos() * radius * lead_size, y + a.sin() * radius * lead_size, row_h, strength * alpha);
            }
        }
    };
    if fill >= 1.0 {
        halo(window, cx, strength);
        glyphs(window, cx, text, font, size, x, y, row_h, bright);
        return;
    }

    // Room for overhanging glyphs and the glow
    let pad = size * 0.5;
    let feather = (frame.feather * size).min(w * 1.5).max(2.0);
    // Everything below is cut on whole device pixels: GPUI widens a clip to
    // cover partly touched pixels, so strips cut anywhere else would overlap
    // by a pixel and show as bright hairlines
    let sf = frame.scale;
    let dev = |v: f32| (v * sf).round() as i32;
    let (from, to) = (dev(x - pad), dev(x + w + pad));
    // The edge enters from the left of the word and leaves past its right
    let lo = dev(x + fill * (w + feather) - feather);
    let strip = ((feather * sf / 40.0).ceil() as i32).max(1);
    let strips = ((feather * sf / strip as f32).round() as i32).max(2);
    let hi = lo + strips * strip;
    let cut = |a: i32, b: i32| -> Option<ContentMask<Pixels>> {
        let (a, b) = (a.max(from), b.min(to));
        (b > a).then(|| ContentMask {
            bounds: Bounds { origin: point(px(a as f32 / sf), px(y - row_h * 0.4)), size: size2((b - a) as f32 / sf, row_h * 1.8) },
        })
    };

    // Glow first, under everything: full behind the edge, fading across it
    if strength > 0.012 {
        if let Some(mask) = cut(from, lo) {
            window.with_content_mask(Some(mask), |window| halo(window, cx, strength));
        }
        let band = ((hi - lo) as f32 / GLOW_BANDS as f32).ceil() as i32;
        for k in 0..GLOW_BANDS as i32 {
            let (a, b) = (lo + k * band, (lo + (k + 1) * band).min(hi));
            let mix = ease_in_out(1.0 - (k as f32 + 0.5) / GLOW_BANDS as f32);
            if let Some(mask) = cut(a, b) {
                window.with_content_mask(Some(mask), |window| halo(window, cx, strength * mix));
            }
        }
    }

    // Bright behind the edge
    if let Some(mask) = cut(from, lo) {
        window.with_content_mask(Some(mask), |window| glyphs(window, cx, text, font, size, x, y, row_h, bright));
    }
    // The soft edge: strips a device pixel or two wide, too fine to see
    for k in 0..strips {
        let mix = ease_in_out(1.0 - (k as f32 + 0.5) / strips as f32);
        if let Some(mask) = cut(lo + k * strip, lo + (k + 1) * strip) {
            window.with_content_mask(Some(mask), |window| glyphs(window, cx, text, font, size, x, y, row_h, lerp(dim, bright, mix)));
        }
    }
    // Dim ahead of it
    if let Some(mask) = cut(hi, to) {
        window.with_content_mask(Some(mask), |window| glyphs(window, cx, text, font, size, x, y, row_h, dim));
    }
}

/// An instrumental gap: three dots that light up one after another across
/// the gap, breathing while they wait
fn dots(window: &mut Window, frame: &Frame, line: &Line, block: &Block, top: f32, open: f32) {
    let (_, edge) = rest_alpha(frame, top + block.height * 0.5, false);
    let progress = line.progress(frame.t);
    let seconds = (frame.t - line.start as f64) as f32 / 1000.0;
    // The whole group breathes, a slow in and out
    let breath = 1.0 + 0.05 * (seconds * std::f32::consts::TAU / 2.25).sin();
    let group = open.min(1.12) * breath;
    let d = block.size * 0.30;
    let pitch = d * 1.7;
    let cy = top + block.height * 0.5 * open.min(1.0);
    for k in 0..3 {
        // Each dot takes about a third of the gap to come up
        let q = ((progress - k as f32 * 0.3) / 0.31).clamp(0.0, 1.0);
        let lit = ease_in_out(q);
        let scale = group * lerp(0.78, 1.0, lit) * (1.0 + 0.07 * (q * std::f32::consts::PI).sin());
        let rise = -0.16 * d * (q * std::f32::consts::PI).sin();
        let alpha = lerp(0.32, 0.94, lit) * edge * open.min(1.0);
        let r = d * 0.5 * scale;
        let center = point(px(frame.left + d * 0.5 + k as f32 * pitch), px(cy + rise));
        let bounds = Bounds { origin: point(center.x - px(r), center.y - px(r)), size: size2(r * 2.0, r * 2.0) };
        // A lit dot glows
        if lit > 0.02 {
            let glow = BoxShadow { color: white(0.34 * lit * alpha), offset: point(px(0.), px(0.)), blur_radius: px(d * 0.9), spread_radius: px(d * 0.08), inset: false };
            window.paint_drop_shadows(bounds, Corners::all(px(r)), &[glow]);
        }
        window.paint_quad(quad(bounds, px(r), white(alpha), px(0.), transparent_black(), BorderStyle::default()));
    }
}

/// Clicks seek, the wheel scrolls, the pointer shows what a click would hit
pub fn listen(view: Entity<LyricsView>, bounds: Bounds<Pixels>, window: &mut Window) {
    let hit = |view: &LyricsView, at: Point<Pixels>| view.hits.iter().find(|(rect, _)| rect.contains(&at)).map(|(_, i)| *i);

    window.on_mouse_event({
        let view = view.clone();
        move |ev: &MouseDownEvent, phase, _, cx| {
            if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !bounds.contains(&ev.position) {
                return;
            }
            view.update(cx, |this, cx| {
                if let Some(i) = hit(this, ev.position) {
                    this.seek_to_line(i);
                    cx.notify();
                }
            });
        }
    });
    window.on_mouse_event({
        let view = view.clone();
        move |ev: &ScrollEvent, phase, _, cx| {
            if phase != DispatchPhase::Bubble || !bounds.contains(&ev.position) {
                return;
            }
            let dy: f32 = ev.delta.pixel_delta(px(24.)).y.into();
            view.update(cx, |this, cx| {
                this.scrolled(dy, bounds.size.height.into());
                cx.notify();
            });
        }
    });
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        view.update(cx, |this, cx| {
            let over = if bounds.contains(&ev.position) { hit(this, ev.position) } else { None };
            if over != this.hovered {
                this.hovered = over;
                cx.notify();
            }
        });
    });
}
