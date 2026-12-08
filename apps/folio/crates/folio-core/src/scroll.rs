//! Scrolling that feels physical: a velocity estimate for the scheduler (is this a fling?), an
//! eased glide to a target for wheels and keys, and inertia after a trackpad flick where the
//! platform doesn't supply its own momentum. Time is passed in (seconds), so it's testable.

use std::collections::VecDeque;

/// Velocity over the last stretch of movement, in px/s
#[derive(Clone, Debug, Default)]
pub struct Velocity {
    samples: VecDeque<(f64, f64)>,
}

/// Samples older than this don't count
const WINDOW: f64 = 0.1;
/// Nothing has moved for this long: stopped (a scroll that stops dead reads 0 this soon, not a
/// whole window later)
const IDLE: f64 = 0.035;

impl Velocity {
    /// The position at time `t`
    pub fn push(&mut self, t: f64, y: f64) {
        self.samples.push_back((t, y));
        while self.samples.len() > 2 && t - self.samples[0].0 > WINDOW {
            self.samples.pop_front();
        }
    }

    /// px/s at time `now` (0 once nothing has moved for a window)
    pub fn get(&self, now: f64) -> f64 {
        if self.samples.back().is_none_or(|(t, _)| now - t > IDLE) {
            return 0.;
        }
        let recent: Vec<&(f64, f64)> = self.samples.iter().filter(|(t, _)| now - t <= WINDOW).collect();
        if recent.len() < 2 {
            return 0.;
        }
        let (t0, y0) = *recent[0];
        let (t1, y1) = *recent[recent.len() - 1];
        if t1 - t0 < 1e-4 {
            0.
        } else {
            (y1 - y0) / (t1 - t0)
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// From when on the velocity reads 0 unless something moves again (it needs two samples
    /// inside the window), in the same seconds as the samples
    pub fn quiet_at(&self) -> Option<f64> {
        let n = self.samples.len();
        (n >= 2).then(|| (self.samples[n - 2].0 + WINDOW).min(self.samples[n - 1].0 + IDLE))
    }
}

/// An eased glide to a target: each frame closes a share of the distance that depends only on
/// the frame's length, so it looks the same at any frame rate
#[derive(Clone, Copy, Debug)]
pub struct Glide {
    pub target: f64,
    /// Time constant, seconds: ~63 % of the way in this long
    pub tau: f64,
}

impl Glide {
    pub fn new(target: f64) -> Self {
        Glide { target, tau: 0.055 }
    }

    /// The next position from `y` after `dt` seconds; `None` once it has arrived
    pub fn step(&self, y: f64, dt: f64) -> Option<f64> {
        let d = self.target - y;
        if d.abs() < 0.5 {
            return None;
        }
        let k = 1. - (-dt.max(0.) / self.tau).exp();
        Some(y + d * k)
    }
}

/// Coasting after a flick: velocity decays exponentially
#[derive(Clone, Copy, Debug)]
pub struct Coast {
    pub v: f64,
    pub tau: f64,
}

impl Coast {
    pub fn new(v: f64) -> Self {
        Coast { v, tau: 0.325 }
    }

    /// Distance moved in `dt`, and whether it's still moving afterwards
    pub fn step(&mut self, dt: f64) -> (f64, bool) {
        let decay = (-dt.max(0.) / self.tau).exp();
        let d = self.v * self.tau * (1. - decay);
        self.v *= decay;
        (d, self.v.abs() > 15.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn velocity_is_distance_over_time_within_the_window() {
        let mut v = Velocity::default();
        for i in 0..20 {
            v.push(i as f64 / 60., i as f64 * 50.); // 50 px per 60 Hz frame
        }
        let now = 19. / 60.;
        assert!((v.get(now) - 3000.).abs() < 1., "{}", v.get(now));
        // A pause: velocity falls to nothing once the samples are stale
        assert_eq!(v.get(now + 0.2), 0.);
        v.clear();
        assert_eq!(v.get(now), 0.);
    }

    #[test]
    fn the_velocity_is_known_to_be_quiet_a_window_after_the_last_movement() {
        let mut v = Velocity::default();
        assert_eq!(v.quiet_at(), None);
        for i in 0..10 {
            v.push(i as f64 / 60., i as f64 * 100.);
        }
        let q = v.quiet_at().unwrap();
        assert!(v.get(q - 0.001).abs() > 2500., "still fast just before");
        assert_eq!(v.get(q + 1e-6), 0.);
        assert!(q - 9. / 60. <= IDLE + 1e-9, "a scroll that stops dead is quiet {IDLE} s after its last step");
    }

    #[test]
    fn a_glide_arrives_and_its_shape_doesnt_depend_on_frame_rate() {
        let g = Glide::new(1000.);
        let run = |hz: f64| {
            let (mut y, mut t) = (0., 0.);
            while let Some(n) = g.step(y, 1. / hz) {
                y = n;
                t += 1. / hz;
                if (t - 0.1).abs() < 0.5 / hz {
                    return y;
                }
            }
            y
        };
        let (a, b) = (run(60.), run(120.));
        assert!((a - b).abs() < 15., "60 Hz {a} vs 120 Hz {b}");
        assert!(a > 800., "most of the way in 100 ms: {a}");
        // And it stops
        let mut y = 0.;
        let mut frames = 0;
        while let Some(n) = g.step(y, 1. / 60.) {
            y = n;
            frames += 1;
            assert!(frames < 200);
        }
        assert!((y - 1000.).abs() < 0.5);
    }

    #[test]
    fn a_coast_goes_v_times_tau_in_all_and_stops() {
        let mut c = Coast::new(2000.);
        let mut total = 0.;
        let mut frames = 0;
        loop {
            let (d, moving) = c.step(1. / 60.);
            total += d;
            frames += 1;
            if !moving {
                break;
            }
        }
        assert!((total - 2000. * 0.325).abs() < 10., "{total}");
        assert!(frames < 200);
    }
}
