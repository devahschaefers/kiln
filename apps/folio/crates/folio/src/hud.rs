//! The perf HUD (F12, hidden by default): frame times, dropped frames, blank pages shown, the
//! render queue, latency per tier, and the caches against their budgets.

use crate::engine::Engine;
use crate::theme::{self, alpha};
use crate::viewer::Viewer;
use folio_core::perf::{summarize, Frames, Summary};
use gpui_kit::*;
use kiln_ui::px as zpx;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

/// Frame bookkeeping shared between `render()` and the canvas's paint
pub struct FramePerf {
    pub frames: Frames,
    render_started: Option<Instant>,
    last_paint: Option<Instant>,
    epoch: Instant,
    /// Whether this frame is part of an animation (gaps then count as drops)
    pub animating: bool,
    /// Whether the frame before was (the gap from an idle frame to an animation's first isn't a drop)
    was_animating: bool,
    /// Frames painted while some visible page had nothing at all to show
    pub blank_frames: u64,
    /// The CPU time of the last frames, render() to the end of paint, ms
    pub cpu: VecDeque<f32>,
    /// Textures to release at the next paint
    pub drops: Vec<Arc<RenderImage>>,
    pub released: u64,
}

impl FramePerf {
    pub fn new() -> FramePerf {
        let period = kiln_core::env::parse::<f32>("FOLIO_REFRESH_HZ").map_or(1000. / 60., |hz| 1000. / hz);
        FramePerf {
            frames: Frames::new(period),
            render_started: None,
            last_paint: None,
            epoch: Instant::now(),
            animating: false,
            was_animating: false,
            blank_frames: 0,
            cpu: VecDeque::new(),
            drops: Vec::new(),
            released: 0,
        }
    }

    pub fn render_started(&mut self) {
        self.render_started = Some(Instant::now());
    }

    /// The pages were painted (`blank`: visible pages with nothing to show)
    pub fn painted(&mut self, blank: usize) {
        let now = Instant::now();
        let cpu = self.render_started.take().map_or(0., |s| (now - s).as_secs_f32() * 1000.);
        let gap = self.last_paint.map_or(0., |l| (now - l).as_secs_f32() * 1000.);
        // Only a gap between two frames of a running animation can be a dropped frame
        let animating = self.animating && self.was_animating;
        self.was_animating = self.animating;
        self.frames.push((now - self.epoch).as_secs_f64(), gap, cpu, animating);
        self.last_paint = Some(now);
        self.cpu.push_back(cpu);
        if self.cpu.len() > 240 {
            self.cpu.pop_front();
        }
        if blank > 0 {
            self.blank_frames += 1;
        }
    }

    /// Gaps between recent frames while animating, ms
    pub fn gap_summary(&self) -> Summary {
        summarize(&self.frames.recent_animating_gaps())
    }
}

impl Default for FramePerf {
    fn default() -> Self {
        Self::new()
    }
}

fn row(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .justify_between()
        .gap(zpx(14.))
        .child(div().text_color(alpha(theme::pill_fg(), 0.6)).child(label))
        .child(div().text_color(theme::pill_fg()).child(value))
}

fn lat(q: &VecDeque<f32>) -> String {
    let v: Vec<f32> = q.iter().copied().collect();
    let s = summarize(&v);
    if s.n == 0 {
        "–".into()
    } else {
        format!("{:.0} / {:.0} / {:.0} ms", s.p50, s.p95, s.max)
    }
}

/// A sparkline of recent frame gaps: a bar per frame, the 60 Hz period marked; a late frame of
/// an animation is red, an idle gap grey
fn spark(p: &FramePerf) -> impl IntoElement {
    let gaps = p.frames.recent();
    let period = p.frames.period_ms;
    let tail: Vec<(f32, bool)> = gaps.iter().rev().take(90).rev().copied().collect();
    let h = 34.;
    div()
        .relative()
        .h(zpx(h))
        .w_full()
        .flex()
        .items_end()
        .gap(zpx(1.))
        .children(tail.into_iter().map(move |(g, animating)| {
            let frac = (g / (period * 3.)).clamp(0.03, 1.);
            let color = if !animating {
                alpha(theme::pill_fg(), 0.22)
            } else if g > period * 1.5 {
                theme::hsl(8., 80., 62.)
            } else {
                theme::hsl(150., 45., 60.)
            };
            div().flex_1().h(zpx(h * frac)).bg(color)
        }))
        .child(div().absolute().left_0().right_0().bottom(zpx(h / 3.)).h(zpx(1.)).bg(alpha(theme::pill_fg(), 0.35)))
}

pub fn panel(v: &Viewer, engine: &Engine, p: &FramePerf, now: Instant) -> impl IntoElement {
    let gaps = p.gap_summary();
    let cpu: Vec<f32> = p.cpu.iter().copied().collect();
    let cpu = summarize(&cpu);
    let [pv, sh, ti] = v.cache_stats();
    let cache = |c: (usize, f64, f64)| format!("{} · {:.0} / {:.0} MB", c.0, c.1, c.2);
    let t = &v.times;
    let ms = |x: Option<f64>| x.map_or("–".into(), |x| format!("{x:.0} ms"));
    let speed = v.speed(now);
    div()
        .absolute()
        .top(zpx(10.))
        .left(zpx(10.))
        .w(zpx(272.))
        .p(zpx(10.))
        .rounded(zpx(8.))
        .bg(theme::hud_bg())
        .border_1()
        .border_color(alpha(theme::pill_fg(), 0.08))
        .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.3), offset: point(px(0.), px(4.)), blur_radius: px(16.), spread_radius: px(0.), inset: false }])
        .font_family(theme::MONO)
        .text_size(zpx(11.))
        .line_height(zpx(15.))
        .flex()
        .flex_col()
        .gap(zpx(1.))
        .child(spark(p))
        .child(row("fps", format!("{:.0}", p.frames.fps())))
        .child(row(
            "frame gap",
            if gaps.n == 0 { "idle".into() } else { format!("{:.1} / {:.1} / {:.1}", gaps.p50, gaps.p95, gaps.max) },
        ))
        .child(row("frame cpu", format!("{:.1} / {:.1} / {:.1}", cpu.p50, cpu.p95, cpu.max)))
        .child(row("dropped", format!("{} of {}", p.frames.dropped_total, p.frames.frames_total)))
        .child(row("blank frames", p.blank_frames.to_string()))
        .child(row("speed", format!("{:.0} px/s{}", speed.abs(), if v.fast(now) { " · fast" } else { "" })))
        .child(div().h(zpx(6.)))
        .child(row("workers", format!("{} ready · {} respawned", engine.ready_count(), engine.respawns)))
        .child(row("in flight", format!("{} · {} sent · {} cancelled", v.inflight(), v.requests, v.cancels)))
        .child(row("preview", lat(&v.latency.preview)))
        .child(row("sharp", lat(&v.latency.sharp)))
        .child(row("tile", lat(&v.latency.tile)))
        .child(row("copy", lat(&v.latency.copy)))
        .child(row("settle→sharp", lat(&v.latency.settle)))
        .child(div().h(zpx(6.)))
        .child(row("previews", cache(pv)))
        .child(row("sharp", cache(sh)))
        .child(row("tiles", cache(ti)))
        .child(row("textures freed", p.released.to_string()))
        .child(div().h(zpx(6.)))
        .child(row("open", ms(t.opened_ms)))
        .child(row("first preview", ms(t.first_preview_ms)))
        .child(row("first sharp", ms(t.first_sharp_ms)))
        .child(row("zoom", format!("{:.0}% · {:.2}x", v.zoom_percent(), v.scale)))
}
