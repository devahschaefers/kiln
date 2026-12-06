//! Frame timing, for finding out whether scrolling (or anything else) drops
//! frames. Off unless asked for; see docs/performance.md.
//!
//! - `MARKIFY_FRAME_STATS=1` logs, every two seconds that had frames, how
//!   many frames the window drew, the CPU time each took from the app's
//!   `render()` to the end of its paint (p50 / p95 / max), how much of
//!   that was `render()` itself (building the elements; the rest is
//!   layout, prepaint and paint), and the gaps between frames while frames
//!   came back to back.
//! - The `scrollbench[:<pt per frame>]` step of `MARKIFY_OPEN` scrolls the
//!   page from top to bottom and back, drawing each frame itself and timing
//!   the whole of `Window::draw` (see [`scroll_bench`]).

use crate::app::MarkifyApp;
use gpui_kit::*;
use std::cell::RefCell;
use std::time::{Duration, Instant};

/// Gaps longer than this aren't frames coming back to back (the window was idle)
const BUSY_GAP: Duration = Duration::from_millis(100);
const REPORT_EVERY: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Stats {
    render_started: Option<Instant>,
    last_paint: Option<Instant>,
    window_started: Option<Instant>,
    /// render() to the end of paint, ms
    frames: Vec<f32>,
    /// render() alone (building the elements), ms
    renders: Vec<f32>,
    /// From one frame's end to the next's, while busy, ms
    gaps: Vec<f32>,
}

thread_local! {
    static STATS: RefCell<Stats> = RefCell::new(Stats::default());
    static ENABLED: bool = std::env::var("MARKIFY_FRAME_STATS").is_ok_and(|v| !v.is_empty() && v != "0");
}

pub fn enabled() -> bool {
    ENABLED.with(|e| *e)
}

/// The app's render() began (a frame is being drawn)
pub fn render_started() {
    if !enabled() {
        return;
    }
    STATS.with(|s| s.borrow_mut().render_started = Some(Instant::now()));
}

/// An element to put last in the window's tree: its paint marks the
/// frame's end (and asking for it, render()'s). `None` unless
/// `MARKIFY_FRAME_STATS` is set.
pub fn probe() -> Option<AnyElement> {
    if !enabled() {
        return None;
    }
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(start) = s.render_started {
            s.renders.push(ms(start.elapsed()));
        }
    });
    Some(
        canvas(|_, _, _| {}, |_, _, _, _| painted())
            .absolute()
            .size_0()
            .into_any_element(),
    )
}

fn painted() {
    let now = Instant::now();
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        let Some(start) = s.render_started.take() else { return };
        s.frames.push(ms(now - start));
        if let Some(last) = s.last_paint {
            let gap = now - last;
            if gap < BUSY_GAP {
                s.gaps.push(ms(gap));
            }
        }
        s.last_paint = Some(now);
        let began = *s.window_started.get_or_insert(now);
        if now - began >= REPORT_EVERY {
            log::info!(
                "frame stats: {} frames in {:.1} s, cpu {}, of which render() {}, gaps {}",
                s.frames.len(),
                (now - began).as_secs_f32(),
                summary(&mut s.frames),
                summary(&mut s.renders),
                summary(&mut s.gaps),
            );
            s.frames.clear();
            s.renders.clear();
            s.gaps.clear();
            s.window_started = None;
        }
    });
}

fn ms(d: Duration) -> f32 {
    d.as_secs_f32() * 1000.
}

/// "p50 1.2 / p95 3.4 / max 5.6 ms (n 120, >8.3: 2, >16.7: 0)"
pub fn summary(samples: &mut [f32]) -> String {
    if samples.is_empty() {
        return "none".into();
    }
    samples.sort_by(f32::total_cmp);
    let at = |q: f32| samples[((samples.len() - 1) as f32 * q).round() as usize];
    let over = |limit: f32| samples.iter().filter(|v| **v > limit).count();
    format!(
        "p50 {:.2} / p95 {:.2} / max {:.2} ms (n {}, >8.3: {}, >16.7: {})",
        at(0.5),
        at(0.95),
        samples[samples.len() - 1],
        samples.len(),
        over(1000. / 120.),
        over(1000. / 60.),
    )
}

/// `scrollbench[:<pt per frame>]`: scroll the page down, `step` points a
/// frame (default 40, a brisk trackpad flick at 60 Hz), for at most
/// [`BENCH_FRAMES`] frames or to the bottom, and back up the same way,
/// timing each frame's `Window::draw` (render, layout, prepaint and paint;
/// not the GPU's part). Logs one line.
pub const BENCH_FRAMES: usize = 150;

pub async fn scroll_bench(this: &WeakEntity<MarkifyApp>, arg: &str, cx: &mut AsyncWindowContext) {
    let step: f32 = arg.parse().unwrap_or(40.);
    let mut draws: Vec<f32> = Vec::new();
    let mut cpu: Vec<f32> = Vec::new();
    let mut renders = 0;
    // Settle first: the page's covers decode, the layout knows its height
    for _ in 0..20 {
        cx.background_executor().timer(Duration::from_millis(30)).await;
        if cx.update(|window, cx| window.draw(cx).clear(cx)).is_err() {
            return;
        }
    }
    let mut down = true;
    let (rows, page) = this
        .update(cx, |this, _| (this.page_tracks().map(|(_, t)| t.len()).unwrap_or(0), format!("{:?}", this.route)))
        .unwrap_or_default();
    let mut went = 0;
    for _ in 0..4 * BENCH_FRAMES {
        let Ok(turned) = this.update(cx, |this, cx| {
            let max = f32::from(this.scroll.max_offset().y);
            let y = -f32::from(this.scroll.offset().y);
            let next = if down { (y + step).min(max) } else { (y - step).max(0.) };
            this.scroll.set_offset(point(px(0.), px(-next)));
            cx.notify();
            went += 1;
            (down && (next >= max || went >= BENCH_FRAMES)) || (!down && next <= 0.)
        }) else {
            return;
        };
        let (started, cpu_started) = (Instant::now(), thread_cpu());
        if cx.update(|window, cx| window.draw(cx).clear(cx)).is_err() {
            return;
        }
        draws.push(ms(started.elapsed()));
        cpu.push(ms(thread_cpu().saturating_sub(cpu_started)));
        renders += 1;
        // Let what the frame started land (covers, fades), as between real frames
        cx.background_executor().timer(Duration::from_millis(2)).await;
        if turned {
            if !down {
                break;
            }
            down = false;
        }
    }
    log::info!("scrollbench: {page}, {rows} rows, {step} pt/frame, {renders} frames, draw {}", summary(&mut draws));
    // The main thread's own CPU time: what other programs on the machine
    // don't change much
    log::info!("scrollbench: draw cpu {}", summary(&mut cpu));
}

/// CPU time this thread has used
fn thread_cpu() -> Duration {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid out-pointer to a timespec
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) } != 0 {
        return Duration::ZERO;
    }
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}
