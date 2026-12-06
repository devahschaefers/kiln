//! Painting the lyrics by hand. GPUI has no blur or shadow for text, no
//! gradient-clipped text and no transforms, so the effects are built from
//! what it does have: glyphs at any position, size and alpha, and clip
//! rectangles.
//!
//! - **Depth**: a line dims, softens and shrinks a little with its distance
//!   from the one being sung. The softness is the line painted several times
//!   on small rings around its place, each at a fraction of its alpha.
//! - **Fill**: a word being sung is painted twice, at the unsung and the sung
//!   alpha, each clipped to its side of a moving edge, with strips of
//!   in-between alpha across the edge.
//! - **Glow**: the whole word painted again on rings around itself, in a
//!   light taken from the cover, rising as the word starts and dying after it
//!   ends. It belongs to the word, never to the moving edge.
//! - **Lift**: a y offset per word (per letter for a held word).
//! - **Scale**: the line's font size, in half-point steps so the glyph cache
//!   stays small.

use super::layout::{self, Block, Row, WordBox, ACTIVE_SCALE};
use super::LyricsView;
use gpui_kit::*;
use markify_lyrics::timing::{curve, ease_in_out, ease_out_cubic};
use markify_lyrics::{Line, LineKind, Lyrics, Side};

/// Alpha of a resting line by how many lines it is from the one being sung.
/// Lines to come stay readable; lines already sung fall back faster, the
/// song has moved on.
const AHEAD: [(f32, f32); 5] = [(0.0, 0.50), (1.0, 0.46), (2.0, 0.36), (3.0, 0.30), (4.0, 0.26)];
const BEHIND: [(f32, f32); 4] = [(0.0, 0.34), (1.0, 0.30), (2.0, 0.22), (3.0, 0.18)];
/// Softness by distance: the radius (points, at a 48 pt line) of the rings a
/// far line is painted on. The next and the last line stay sharp.
const BLUR: [(f32, f32); 4] = [(1.2, 0.0), (2.0, 0.9), (3.0, 1.6), (4.0, 2.4)];
/// Lines two or more away are this much smaller than a resting line
const FAR_SCALE: f32 = 0.97;
/// In the line being sung: words still to come, and words sung
const UNSUNG: f32 = 0.58;
const SUNG: f32 = 1.0;
/// Background vocals: resting (relative to a lead line at the same depth),
/// then unsung and sung while their line is active
const BACKGROUND_REST: f32 = 0.62;
const BACKGROUND_UNSUNG: f32 = 0.42;
const BACKGROUND_SUNG: f32 = 0.78;
const BACKGROUND_GLOW: f32 = 0.4;
/// Plain (untimed) lyrics are all equally readable
const PLAIN: f32 = 0.86;
/// While the owner scrolls or points, lines come forward enough to read
const BROWSING: f32 = 0.5;
const HOVERED: f32 = 0.72;
/// Width of the soft edge of the fill, in ems (or this share of the word,
/// if that is wider); much wider when the word times are estimates
const FEATHER: f32 = 0.35;
const FEATHER_SHARE: f32 = 0.12;
const FEATHER_ESTIMATED: f32 = 0.9;
/// The glow: copies of the word on rings around it, as (radius in ems,
/// alpha per copy) with eight copies a ring. This is a held word at its
/// peak; an ordinary word gets [`GLOW_WORD`] of it.
const GLOW_RINGS: [(f32, f32); 3] = [(0.042, 0.022), (0.083, 0.012), (0.146, 0.006)];
const GLOW_TAPS: usize = 8;
const GLOW_WORD: f32 = 0.35;
/// The glow rises over this share of a word and dies over this share after
/// it (at least [`GLOW_DECAY_MIN_S`])
const GLOW_RISE: f32 = 0.15;
const GLOW_DECAY: f32 = 0.4;
const GLOW_DECAY_MIN_S: f32 = 0.25;
/// Word lift over its own time (0..1), in ems: starts a hair low, rises as
/// it is sung, and settles back onto the line afterwards
const LIFT: [(f32, f32); 3] = [(0.0, 0.010), (0.85, -0.017), (1.0, -0.006)];
/// A held word's letters rise this much further
const HELD_LIFT: f32 = 1.9;
/// The text dissolves over this much at the top and bottom of the page
const FADE_TOP: f32 = 72.0;
const FADE_BOTTOM: f32 = 140.0;
/// With the now-playing bar showing, the text is gone this far above the
/// bottom edge
const BAR_ZONE: f32 = 84.0;
/// The credit sits this far below the last line
pub(crate) const CREDIT_GAP: f32 = 48.0;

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

/// Straight lines between `points`, flat beyond them
fn table(points: &[(f32, f32)], x: f32) -> f32 {
    let first = points[0];
    if x <= first.0 {
        return first.1;
    }
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if x <= b.0 {
            return lerp(a.1, b.1, (x - a.0) / (b.0 - a.0));
        }
    }
    points[points.len() - 1].1
}

/// How a line `distance` lines from the active one rests: alpha, softness
/// (ring radius in ems) and scale relative to the size it was measured at
pub(crate) fn depth(past: bool, distance: f32) -> (f32, f32, f32) {
    let d = distance.abs();
    let alpha = table(if past { &BEHIND } else { &AHEAD }, d);
    let blur = table(&BLUR, d) / 48.0;
    let scale = lerp(1.0, FAR_SCALE, smoothstep(1.2, 2.0, d)) / ACTIVE_SCALE;
    (alpha, blur, scale)
}

/// What one frame needs to know to paint a line
#[derive(Clone, Copy)]
struct Frame {
    /// Track position, ms
    t: f64,
    synced: bool,
    /// The text column
    left: f32,
    right: f32,
    /// The area
    top: f32,
    height: f32,
    /// 0 following the song, 1 while the owner scrolls the page by hand
    browse: f32,
    /// How visible the now-playing bar is
    bar: f32,
    /// 1 while a long instrumental gap rests the page
    rest: f32,
    /// The light sung words give off
    glow: Hsla,
    /// Device pixels per point
    scale: f32,
}

/// Paint the page into `bounds` and remember where each line landed
pub fn page(view: &mut LyricsView, lyrics: &Lyrics, bounds: Bounds<Pixels>, hitbox: &Hitbox, window: &mut Window, cx: &mut Context<LyricsView>) {
    let started = std::time::Instant::now();
    let t = view.tick(bounds.size, window);
    let Some(page) = view.page.take() else { return };
    let h: f32 = bounds.size.height.into();
    let left = f32::from(bounds.origin.x) + page.left;
    let frame = Frame {
        t,
        synced: lyrics.is_synced(),
        left,
        right: left + page.column,
        top: bounds.origin.y.into(),
        height: h,
        browse: view.browse(),
        bar: view.bar_opacity(),
        rest: view.rest(),
        glow: view.glow_color(),
        scale: window.scale_factor(),
    };
    let user = view.user_offset();
    view.hits.clear();

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let mut y = 0.0;
        let mut last_bottom = frame.top;
        for (i, block) in page.blocks.iter().enumerate() {
            let Some(line) = lyrics.lines.get(i) else { break };
            let anim = &view.anims[i];
            let open = anim.open.position.clamp(0.0, 1.2);
            y += block.gap * open;
            let top = frame.top + y - anim.offset.position - user;
            y += block.height * open;
            last_bottom = top + block.height;
            if top + block.height < frame.top - block.size || top > frame.top + h + block.size {
                continue;
            }
            if line.is_interlude() {
                if frame.synced && open > 0.02 {
                    let x = match block.side {
                        Side::Left => frame.left,
                        Side::Right => frame.right - page.size * DOTS_WIDTH,
                    };
                    dots(window, &frame, x, line.progress(frame.t), (frame.t - line.start as f64) as f32 / 1000.0, page.size, top + block.height * 0.5 * open.min(1.0), open);
                }
                continue;
            }
            let hover = anim.hover.position.clamp(0.0, 1.0);
            let rect = paint_line(window, cx, &frame, line, block, top, anim.emph.position.clamp(0.0, 1.0), anim.depth.position, hover);
            if frame.synced {
                view.hits.push((rect, i));
            }
        }

        // Who the words are from, after the last of them
        let credit_top = last_bottom + CREDIT_GAP;
        if credit_top < frame.top + h {
            let fade = edge(&frame, credit_top, credit_top + 34.0);
            let font = Font { weight: FontWeight::NORMAL, ..layout::lead_font() };
            let mut notes = vec![credit(lyrics)];
            if lyrics.is_synced() && lyrics.estimated_words {
                notes.push("Word timing estimated".into());
            } else if !lyrics.is_synced() {
                notes.push("Not synced to the song".into());
            }
            for (k, note) in notes.into_iter().enumerate() {
                glyphs(window, cx, &note, &font, 12.0, frame.left, credit_top + k as f32 * 17.0, 17.0, white(0.35 * fade));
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
    view.painted(started.elapsed());
}

fn credit(lyrics: &Lyrics) -> SharedString {
    if lyrics.provider == "Fixture" {
        "Fixture lyrics, written for Markify".into()
    } else {
        format!("Lyrics from {}", lyrics.provider).into()
    }
}

/// How much of a box between `top` and `bottom` shows: the text dissolves
/// toward the top and bottom of the page, and clears the now-playing bar
/// while that is showing. The ground is left alone.
fn edge(frame: &Frame, top: f32, bottom: f32) -> f32 {
    let floor = frame.top + frame.height - BAR_ZONE * frame.bar;
    smoothstep(0.0, FADE_TOP, top - frame.top + 14.0) * (1.0 - smoothstep(floor - FADE_BOTTOM, floor, bottom - 6.0))
}

/// Paint one line; returns the rectangle a click on it should hit
#[allow(clippy::too_many_arguments)]
fn paint_line(window: &mut Window, cx: &mut App, frame: &Frame, line: &Line, block: &Block, top: f32, emph: f32, distance: f32, hover: f32) -> Bounds<Pixels> {
    let background = line.kind == LineKind::Background;
    let fade = edge(frame, top, top + block.height);

    // Resting: where the line sits in the depth of the page
    let (mut rest, mut blur, far) = if frame.synced { depth(frame.t >= line.end as f64, distance) } else { (PLAIN, 0.0, 1.0) };
    if frame.synced {
        // A long instrumental gap rests the page
        rest *= lerp(1.0, 0.6, frame.rest);
        // Scrolled by hand, the page is for reading
        rest = lerp(rest, rest.max(BROWSING), frame.browse);
        blur *= 1.0 - frame.browse;
        // Under the pointer a line comes forward: it is about to be clicked
        rest = lerp(rest, rest.max(HOVERED), hover);
        blur *= 1.0 - hover;
    }
    let (rest, unsung, sung) = if background { (rest * BACKGROUND_REST, BACKGROUND_UNSUNG, BACKGROUND_SUNG) } else { (rest, UNSUNG, SUNG) };
    let dim = lerp(rest, unsung, emph) * fade;
    let bright = lerp(rest, sung, emph) * fade;

    let scale = if frame.synced { lerp(far, 1.0, ease_out_cubic(emph)) } else { 1.0 };
    let size = quantize(block.size * scale);
    let s = size / block.size;
    let ink = Ink { font: &block.font, size, s, em: block.size, row_h: block.row_h };

    let mut left = f32::MAX;
    let mut right = f32::MIN;
    let mut origins = Vec::with_capacity(block.rows.len());
    for (r, row) in block.rows.iter().enumerate() {
        let x0 = match block.side {
            Side::Left => frame.left,
            Side::Right => frame.right - row.width * s,
        };
        left = left.min(x0);
        right = right.max(x0 + row.width * s);
        origins.push((x0, top + r as f32 * block.row_h));
    }
    let (pad_x, pad_y) = (10.0, 6.0);
    let rect = Bounds { origin: point(px(left - pad_x), px(top - pad_y)), size: size2(right - left + pad_x * 2.0, block.height + pad_y * 2.0) };
    if hover > 0.01 {
        window.paint_quad(quad(rect, px(10.), white(0.06 * hover * fade), px(0.), transparent_black(), BorderStyle::default()));
    }
    if dim <= 0.004 && bright <= 0.004 {
        return rect;
    }

    for (row, (x0, row_top)) in block.rows.iter().zip(origins) {
        if emph <= 0.003 || !frame.synced {
            // Not being sung: one tone, the whole row at once
            soft(window, cx, &row.text, &ink, x0, row_top, dim, blur * (1.0 - emph));
        } else if row.words.is_empty() {
            // Right-to-left text lights a row at a time (see the layout)
            soft(window, cx, &row.text, &ink, x0, row_top, bright, 0.0);
        } else {
            paint_row(window, cx, frame, line, row, &ink, x0, row_top, emph, dim, bright, if background { BACKGROUND_GLOW } else { 1.0 });
        }
    }
    rect
}

fn size2(w: f32, h: f32) -> Size<Pixels> {
    size(px(w.max(0.0)), px(h.max(0.0)))
}

/// How a line's text is set this frame
struct Ink<'a> {
    font: &'a Font,
    /// Font size, after the line's scale
    size: f32,
    /// That size over the size the line was measured at
    s: f32,
    /// The size the line was measured at: what ems of lift, glow and
    /// softness refer to, so a smaller voice moves and glows in proportion
    em: f32,
    row_h: f32,
}

/// Text at `alpha`, softened by `blur` (ring radius in ems): painted on two
/// rings around its place instead of once on it. Each copy carries the alpha
/// that makes the copies add up to `alpha` where they all overlap.
#[allow(clippy::too_many_arguments)]
fn soft(window: &mut Window, cx: &mut App, text: &SharedString, ink: &Ink, x: f32, y: f32, alpha: f32, blur: f32) {
    let radius = blur * ink.em;
    if radius < 0.2 {
        glyphs(window, cx, text, ink.font, ink.size, x, y, ink.row_h, white(alpha));
        return;
    }
    const OUTER: usize = 8;
    const INNER: usize = 4;
    let each = white(1.0 - (1.0 - alpha.clamp(0.0, 0.98)).powf(1.0 / (OUTER + INNER) as f32));
    ring(window, cx, text, ink, x, y, radius, OUTER, 0.0, each);
    ring(window, cx, text, ink, x, y, radius * 0.45, INNER, 0.5, each);
}

/// `taps` copies of the text evenly round a circle of `radius` points,
/// shaped once and painted `taps` times
#[allow(clippy::too_many_arguments)]
fn ring(window: &mut Window, cx: &mut App, text: &SharedString, ink: &Ink, x: f32, y: f32, radius: f32, taps: usize, turn: f32, color: Hsla) {
    if color.a <= 0.003 {
        return;
    }
    let shaped = layout::shape(window, text.clone(), ink.font, ink.size, color);
    for k in 0..taps {
        let a = (k as f32 + turn) / taps as f32 * std::f32::consts::TAU;
        shaped.paint(point(px(x + a.cos() * radius), px(y + a.sin() * radius)), px(ink.row_h), TextAlign::Left, None, window, cx).ok();
    }
}

/// A row of the line being sung (or about to be): word by word
#[allow(clippy::too_many_arguments)]
fn paint_row(window: &mut Window, cx: &mut App, frame: &Frame, line: &Line, row: &Row, ink: &Ink, x0: f32, row_top: f32, emph: f32, dim: f32, bright: f32, glow_gain: f32) {
    // Estimated times: the whole line glows a little while it is sung, and
    // no word claims a moment of its own
    let line_glow = if line.estimated {
        let span = line.end.saturating_sub(line.start).max(1) as f32;
        envelope(((frame.t - line.start as f64) as f32) / span, span / 1000.0, ((frame.t - line.end as f64) as f32 / 1000.0).max(0.0))
    } else {
        0.0
    };
    for word in &row.words {
        let x = x0 + word.x * ink.s;
        let Some(timed) = word.index.and_then(|i| line.words.get(i)) else {
            glyphs(window, cx, &word.text, ink.font, ink.size, x, row_top, ink.row_h, white(dim));
            continue;
        };
        let fill = timed.progress(frame.t);
        let seconds = timed.duration().max(1) as f32 / 1000.0;
        // The word's own time, running on past its end
        let u = ((frame.t - timed.start as f64) as f32 / 1000.0) / seconds;
        let after = ((frame.t - timed.end as f64) as f32 / 1000.0).max(0.0);
        // The soft edge of the fill: it comes in from the left of the word
        // and leaves past its right
        let w = word.w * ink.s;
        let feather = ((if line.estimated { FEATHER_ESTIMATED } else { FEATHER }) * ink.size).max(w * FEATHER_SHARE).min(w * 1.5).max(2.0);
        let edge = if fill <= 0.0 {
            f32::MIN
        } else if fill >= 1.0 {
            f32::MAX
        } else {
            x + fill * (w + feather) - feather
        };
        let tone = Tone { edge, feather, dim, bright, glow_color: frame.glow, scale: frame.scale };

        if line.estimated {
            let glow = line_glow * GLOW_WORD * glow_gain * emph;
            sung(window, cx, &word.text, ink, x, row_top, w, &tone, glow);
        } else if word.letters.is_empty() {
            let lift = lift_at(u, after) * ink.em * emph;
            let glow = envelope(u, seconds, after) * GLOW_WORD * glow_gain * emph;
            sung(window, cx, &word.text, ink, x, row_top + lift, w, &tone, glow);
        } else {
            held(window, cx, word, ink, x, row_top, &tone, u, seconds, after, emph * glow_gain, emph);
        }
    }
}

/// Lift over a word's own time `u` (0..1 while sung), `after` seconds past
/// its end
fn lift_at(u: f32, after: f32) -> f32 {
    if u <= 0.0 {
        LIFT[0].1
    } else if u < 1.0 {
        curve(&LIFT, u)
    } else {
        // Settle back onto the line
        LIFT[2].1 * (-after / 0.22).exp()
    }
}

/// The glow's strength over a word (or line) `seconds` long: a quick rise,
/// held while it is sung, dying after it ends
fn envelope(u: f32, seconds: f32, after: f32) -> f32 {
    if u <= 0.0 {
        0.0
    } else if u < 1.0 {
        ease_out_cubic((u / GLOW_RISE).min(1.0))
    } else {
        let decay = (seconds * GLOW_DECAY).max(GLOW_DECAY_MIN_S);
        let left = 1.0 - (after / decay).min(1.0);
        left * left
    }
}

/// A held word, letter by letter. The fill is one edge travelling across
/// the whole word (so the light passes from letter to letter without a
/// seam); each letter rises further than a word does as the edge reaches
/// it, glows at full strength, and stays up until the word ends.
#[allow(clippy::too_many_arguments)]
fn held(window: &mut Window, cx: &mut App, word: &WordBox, ink: &Ink, x: f32, row_top: f32, tone: &Tone, u: f32, seconds: f32, after: f32, glow_gain: f32, emph: f32) {
    for letter in &word.letters {
        // The letter's own time starts when the edge reaches it and lasts
        // to the word's end
        let start = (letter.x / word.w.max(1.0)).clamp(0.0, 0.92);
        let local = if u <= start { 0.0 } else { ((u - start) / (1.0 - start)).min(1.0) };
        let (lift, glow) = if u >= 1.0 {
            // Past the end the letters come down together, from where the
            // word left them
            (lift_at(1.0, after) * HELD_LIFT, envelope(1.0, seconds, after))
        } else if local <= 0.0 {
            (LIFT[0].1, 0.0)
        } else {
            (curve(&LIFT, local) * HELD_LIFT, ease_out_cubic((local / GLOW_RISE).min(1.0)))
        };
        sung(window, cx, &letter.text, ink, x + letter.x * ink.s, row_top + lift * ink.em * emph, letter.w * ink.s, tone, glow * glow_gain);
    }
}

#[allow(clippy::too_many_arguments)]
fn glyphs(window: &mut Window, cx: &mut App, text: &SharedString, font: &Font, size: f32, x: f32, y: f32, row_h: f32, color: Hsla) {
    if color.a <= 0.004 {
        return;
    }
    let shaped = layout::shape(window, text.clone(), font, size, color);
    shaped.paint(point(px(x), px(y)), px(row_h), TextAlign::Left, None, window, cx).ok();
}

/// How a word of the active line is toned this frame
#[derive(Clone, Copy)]
struct Tone {
    /// Where the soft edge of the fill begins (x, in points): everything
    /// left of it is sung. `f32::MIN` before the word, `f32::MAX` after it.
    edge: f32,
    /// How wide the soft edge is, in points
    feather: f32,
    /// Alpha ahead of the edge, and behind it
    dim: f32,
    bright: f32,
    glow_color: Hsla,
    /// Device pixels per point
    scale: f32,
}

/// A word (or letter) of the active line at `x`, `w` wide: bright behind
/// the fill edge, dim ahead of it, soft across it, in a glow of strength
/// `glow` (0..=1)
#[allow(clippy::too_many_arguments)]
fn sung(window: &mut Window, cx: &mut App, text: &SharedString, ink: &Ink, x: f32, y: f32, w: f32, tone: &Tone, glow: f32) {
    let (font, size, row_h) = (ink.font, ink.size, ink.row_h);
    // The glow first, under the word: all of the word, wherever the edge is
    let strength = glow * tone.bright;
    if strength > 0.02 {
        for (radius, alpha) in GLOW_RINGS {
            let color = Hsla { a: (alpha * strength).min(1.0), ..tone.glow_color };
            ring(window, cx, text, ink, x, y, radius * ink.em, GLOW_TAPS, 0.5, color);
        }
    }
    let (dim, bright) = (white(tone.dim), white(tone.bright));
    if tone.edge + tone.feather <= x {
        glyphs(window, cx, text, font, size, x, y, row_h, dim);
        return;
    }
    if tone.edge >= x + w {
        glyphs(window, cx, text, font, size, x, y, row_h, bright);
        return;
    }

    // Room for overhanging glyphs
    let pad = size * 0.5;
    // Everything below is cut on whole device pixels: GPUI widens a clip to
    // cover partly touched pixels, so strips cut anywhere else would overlap
    // by a pixel and show as bright hairlines
    let sf = tone.scale;
    let dev = |v: f32| (v * sf).round() as i32;
    let (from, to) = (dev(x - pad), dev(x + w + pad));
    let lo = dev(tone.edge);
    let strip = ((tone.feather * sf / 40.0).ceil() as i32).max(1);
    let strips = ((tone.feather * sf / strip as f32).round() as i32).max(2);
    let hi = lo + strips * strip;
    let cut = |a: i32, b: i32| -> Option<ContentMask<Pixels>> {
        let (a, b) = (a.max(from), b.min(to));
        (b > a).then(|| ContentMask {
            bounds: Bounds { origin: point(px(a as f32 / sf), px(y - row_h * 0.4)), size: size2((b - a) as f32 / sf, row_h * 1.8) },
        })
    };

    // Bright behind the edge
    if let Some(mask) = cut(from, lo) {
        window.with_content_mask(Some(mask), |window| glyphs(window, cx, text, font, size, x, y, row_h, bright));
    }
    // The soft edge: strips a device pixel or two wide, too fine to see
    for k in 0..strips {
        let mix = ease_in_out(1.0 - (k as f32 + 0.5) / strips as f32);
        if let Some(mask) = cut(lo + k * strip, lo + (k + 1) * strip) {
            window.with_content_mask(Some(mask), |window| glyphs(window, cx, text, font, size, x, y, row_h, white(lerp(tone.dim, tone.bright, mix))));
        }
    }
    // Dim ahead of it
    if let Some(mask) = cut(hi, to) {
        window.with_content_mask(Some(mask), |window| glyphs(window, cx, text, font, size, x, y, row_h, dim));
    }
}

/// An instrumental gap: three dots on one line that light one after another
/// across the gap while the group breathes. `progress` is how far through
/// the gap the song is, `seconds` how long it has run, `open` how far the
/// dots have unfolded (they shrink away as the next line lights).
#[allow(clippy::too_many_arguments)]
fn dots(window: &mut Window, frame: &Frame, x: f32, progress: f32, seconds: f32, size: f32, cy: f32, open: f32) {
    let fade = edge(frame, cy - size * 0.5, cy + size * 0.5);
    dots_at(window, x, cy, size, progress, seconds, open, fade, frame.glow);
}

/// The dots' size and the gap between them, in ems of the lead line
const DOT: f32 = 0.36;
const DOT_GAP: f32 = 0.26;
const DOTS_WIDTH: f32 = DOT * 3.0 + DOT_GAP * 2.0;

/// The dots themselves, with their left edge at `x` and centers on `cy`
#[allow(clippy::too_many_arguments)]
pub(crate) fn dots_at(window: &mut Window, x: f32, cy: f32, size: f32, progress: f32, seconds: f32, open: f32, fade: f32, glow: Hsla) {
    // The whole group breathes, a slow in and out
    let breath = 1.0 + 0.05 * (seconds * std::f32::consts::TAU / 2.25).sin();
    // Leaving, the group shrinks to 0.6 as it goes clear
    let present = open.clamp(0.0, 1.0);
    let group = lerp(0.6, 1.0, present) * breath;
    let d = size * DOT;
    let pitch = d + size * DOT_GAP;
    for k in 0..3 {
        // Each dot takes about a third of the gap to come up
        let lit = ease_out_cubic(((progress - k as f32 * 0.3) / 0.31).clamp(0.0, 1.0));
        let r = d * 0.5 * group * lerp(0.72, 1.0, lit);
        let alpha = lerp(0.32, 1.0, lit) * fade * present;
        let center = point(px(x + d * 0.5 + k as f32 * pitch), px(cy));
        let bounds = Bounds { origin: point(center.x - px(r), center.y - px(r)), size: size2(r * 2.0, r * 2.0) };
        // A lit dot gives off the same light as a sung word
        if lit > 0.02 {
            let halo = BoxShadow { color: Hsla { a: 0.30 * lit * alpha, ..glow }, offset: point(px(0.), px(0.)), blur_radius: px(d * 0.9), spread_radius: px(d * 0.06), inset: false };
            window.paint_drop_shadows(bounds, Corners::all(px(r)), &[halo]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn lines_recede_with_distance_and_the_past_faster() {
        let mut last = (1.0, 1.0);
        for d in [0.0, 1.0, 2.0, 3.0, 4.0, 9.0] {
            let (ahead, blur, scale) = depth(false, d);
            let (behind, ..) = depth(true, -d);
            assert!(ahead <= last.0 && behind <= last.1, "dimmer with distance at {d}");
            assert!(behind < ahead, "sung lines sit further back at {d}");
            // The neighbors of the active line are sharp and full size
            if d <= 1.0 {
                assert_eq!(blur, 0.0);
                assert!((scale * ACTIVE_SCALE - 1.0).abs() < 1e-6);
            }
            last = (ahead, behind);
        }
        let (alpha, blur, scale) = depth(false, 9.0);
        assert_eq!(alpha, 0.26);
        assert!((blur * 48.0 - 2.4).abs() < 1e-5, "softness stops at 2.4 pt");
        assert!((scale * ACTIVE_SCALE - FAR_SCALE).abs() < 1e-6);
    }

    #[::core::prelude::v1::test]
    fn the_glow_rises_holds_and_dies() {
        assert_eq!(envelope(0.0, 1.0, 0.0), 0.0);
        assert!(envelope(0.05, 1.0, 0.0) > 0.5, "quick in");
        assert_eq!(envelope(0.5, 1.0, 0.0), 1.0);
        // A short word still gets a quarter second to fade
        assert!(envelope(1.2, 0.2, 0.1) > 0.2);
        assert_eq!(envelope(3.0, 0.2, 0.3), 0.0);
        // A long one fades for longer
        assert!(envelope(1.1, 2.0, 0.5) > 0.1);
    }

    #[::core::prelude::v1::test]
    fn tables_interpolate_and_clamp() {
        assert_eq!(table(&AHEAD, -1.0), 0.50);
        assert!((table(&AHEAD, 1.5) - 0.41).abs() < 1e-6);
        assert_eq!(table(&BEHIND, 7.0), 0.18);
    }
}
