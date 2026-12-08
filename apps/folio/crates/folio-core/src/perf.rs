//! Numbers for the perf HUD and the benchmarks: frame times, and summaries of samples.

use std::collections::VecDeque;

/// The last few seconds of frames
#[derive(Clone, Debug)]
pub struct Frames {
    /// (when, ms since the previous frame, ms of CPU spent building and painting it, whether
    /// it was part of an animation)
    frames: VecDeque<(f64, f32, f32, bool)>,
    keep: f64,
    pub dropped_total: u64,
    pub frames_total: u64,
    /// The display's frame period, ms
    pub period_ms: f32,
}

impl Frames {
    pub fn new(period_ms: f32) -> Self {
        Frames { frames: VecDeque::new(), keep: 2.0, dropped_total: 0, frames_total: 0, period_ms }
    }

    /// A frame finished at `t` seconds; `gap_ms` since the last one, of which `cpu_ms` was ours.
    /// A gap over 1.5 periods while animating is a dropped frame.
    pub fn push(&mut self, t: f64, gap_ms: f32, cpu_ms: f32, animating: bool) {
        self.frames_total += 1;
        if animating && gap_ms > self.period_ms * 1.5 {
            self.dropped_total += ((gap_ms / self.period_ms).round() as u64).saturating_sub(1).max(1);
        }
        self.frames.push_back((t, gap_ms, cpu_ms, animating));
        while self.frames.front().is_some_and(|f| t - f.0 > self.keep) {
            self.frames.pop_front();
        }
    }

    pub fn recent_gaps(&self) -> Vec<f32> {
        self.frames.iter().map(|f| f.1).collect()
    }

    /// The gaps before frames of an animation (an idle app paints only when something changes,
    /// so the other gaps say nothing about smoothness)
    pub fn recent_animating_gaps(&self) -> Vec<f32> {
        self.frames.iter().filter(|f| f.3).map(|f| f.1).collect()
    }

    /// (gap, whether it was animating) for each recent frame
    pub fn recent(&self) -> Vec<(f32, bool)> {
        self.frames.iter().map(|f| (f.1, f.3)).collect()
    }

    pub fn recent_cpu(&self) -> Vec<f32> {
        self.frames.iter().map(|f| f.2).collect()
    }

    pub fn fps(&self) -> f32 {
        match (self.frames.front(), self.frames.back()) {
            (Some(a), Some(b)) if b.0 > a.0 => (self.frames.len() - 1) as f32 / (b.0 - a.0) as f32,
            _ => 0.,
        }
    }
}

/// p50 / p95 / max of some samples
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub n: usize,
    pub p50: f32,
    pub p95: f32,
    pub max: f32,
}

pub fn summarize(samples: &[f32]) -> Summary {
    if samples.is_empty() {
        return Summary::default();
    }
    let mut s = samples.to_vec();
    s.sort_by(f32::total_cmp);
    let at = |q: f32| s[((s.len() - 1) as f32 * q).round() as usize];
    Summary { n: s.len(), p50: at(0.5), p95: at(0.95), max: s[s.len() - 1] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_frames_count_missed_periods_only_while_animating() {
        let mut f = Frames::new(16.7);
        f.push(0.0, 16.7, 2., true);
        f.push(0.05, 50., 2., true); // two missed
        f.push(1.0, 900., 1., false); // idle, not a drop
        assert_eq!(f.dropped_total, 2);
        assert_eq!(f.frames_total, 3);
    }

    #[test]
    fn idle_gaps_stay_out_of_the_animation_numbers() {
        let mut f = Frames::new(16.7);
        f.push(0.0, 400., 1., false);
        f.push(0.02, 16.7, 2., true);
        f.push(0.04, 17., 2., true);
        assert_eq!(f.recent_animating_gaps(), vec![16.7, 17.]);
        assert_eq!(f.recent().len(), 3);
    }

    #[test]
    fn summaries() {
        let s = summarize(&[5., 1., 3., 2., 4.]);
        assert_eq!(s, Summary { n: 5, p50: 3., p95: 5., max: 5. });
        assert_eq!(summarize(&[]).n, 0);
    }
}
