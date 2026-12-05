//! Smooth time for the lyrics page. The player reports its position now and
//! then; between reports the page runs its own clock, so words fill at
//! display rate instead of jumping every half second. Springs carry the
//! page's motion (scroll, scale, glow) so it can be retargeted mid-flight
//! without a jolt.
//!
//! Nothing here reads a real clock: callers pass monotonic seconds in, which
//! keeps it testable.

/// A report this far (ms) from where the clock thought it was is a seek, not
/// drift
const SEEK_MS: f64 = 350.0;
/// Drift is blended away over this long (s)
const BLEND_S: f64 = 0.6;

/// The playback position between player reports
#[derive(Clone, Debug)]
pub struct Clock {
    /// Position (ms) at `at`
    base: f64,
    /// Monotonic seconds when `base` was true
    at: f64,
    playing: bool,
    /// Drift still to blend in (ms), measured at `at`
    drift: f64,
    /// Bumped on every seek or track change, so the page can snap
    jumps: u64,
}

impl Default for Clock {
    fn default() -> Self {
        Clock { base: 0.0, at: 0.0, playing: false, drift: 0.0, jumps: 0 }
    }
}

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Clock {
    /// The position (ms) at monotonic time `now` (s)
    pub fn position(&self, now: f64) -> f64 {
        if !self.playing {
            return self.base;
        }
        let elapsed = (now - self.at).max(0.0);
        self.base + elapsed * 1000.0 + self.drift * smoothstep(elapsed / BLEND_S)
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// How many times the position has jumped (seek, new track)
    pub fn jumps(&self) -> u64 {
        self.jumps
    }

    /// The player says: at `now` the position is `position_ms`
    pub fn report(&mut self, now: f64, position_ms: f64, playing: bool) {
        let predicted = self.position(now);
        let error = position_ms - predicted;
        let was_playing = self.playing;
        self.playing = playing;
        self.at = now;
        if error.abs() > SEEK_MS || !playing || !was_playing {
            // A seek, a pause, or a start: take the report as it is
            if error.abs() > SEEK_MS {
                self.jumps += 1;
            }
            self.base = position_ms;
            self.drift = 0.0;
        } else {
            // Drift: keep going from where we are and ease the error out.
            // The slowest the clock then runs is 1 - 1.5 * 350/600 > 0, so
            // the position never goes backwards.
            self.base = predicted;
            self.drift = error;
        }
    }

    /// Start over at `position_ms` (a new track)
    pub fn reset(&mut self, now: f64, position_ms: f64, playing: bool) {
        self.base = position_ms;
        self.at = now;
        self.playing = playing;
        self.drift = 0.0;
        self.jumps += 1;
    }
}

/// A damped spring toward a target, stepped analytically so it behaves the
/// same at any frame rate. `frequency` is in Hz, `damping` is the damping
/// ratio (1 = no overshoot, less = a little bounce).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub position: f32,
    pub velocity: f32,
    pub target: f32,
    frequency: f32,
    damping: f32,
}

impl Spring {
    pub fn new(position: f32, frequency: f32, damping: f32) -> Self {
        Spring { position, velocity: 0.0, target: position, frequency, damping }
    }

    /// Change how the spring moves from here on (a line can light faster
    /// than it fades)
    pub fn tune(&mut self, frequency: f32, damping: f32) {
        self.frequency = frequency;
        self.damping = damping;
    }

    pub fn set(&mut self, position: f32) {
        self.position = position;
        self.target = position;
        self.velocity = 0.0;
    }

    pub fn settled(&self, epsilon: f32) -> bool {
        (self.position - self.target).abs() < epsilon && self.velocity.abs() < epsilon * 4.0
    }

    /// Advance by `dt` seconds
    pub fn step(&mut self, dt: f32) -> f32 {
        if dt <= 0.0 {
            return self.position;
        }
        // Long stalls (a hidden window) land on the target
        if dt > 1.0 {
            self.set(self.target);
            return self.position;
        }
        let w = self.frequency * std::f32::consts::TAU;
        let z = self.damping;
        let x0 = self.position - self.target;
        let v0 = self.velocity;
        let (x, v) = if z < 0.999 {
            let wd = w * (1.0 - z * z).sqrt();
            let decay = (-z * w * dt).exp();
            let (sin, cos) = (wd * dt).sin_cos();
            let b = (v0 + z * w * x0) / wd;
            let x = decay * (x0 * cos + b * sin);
            let v = -z * w * x + decay * (b * wd * cos - x0 * wd * sin);
            (x, v)
        } else {
            // Critically damped
            let decay = (-w * dt).exp();
            let b = v0 + w * x0;
            let x = decay * (x0 + b * dt);
            let v = decay * (b - w * (x0 + b * dt));
            (x, v)
        };
        self.position = self.target + x;
        self.velocity = v;
        if self.settled(1e-4) {
            self.position = self.target;
            self.velocity = 0.0;
        }
        self.position
    }
}

/// A smooth curve through keyframes `(time, value)`, the kind Beautiful
/// Lyrics drives its syllable springs with. Catmull-Rom between the points,
/// clamped at the ends.
pub fn curve(points: &[(f32, f32)], t: f32) -> f32 {
    let n = points.len();
    if n == 0 {
        return 0.0;
    }
    if t <= points[0].0 {
        return points[0].1;
    }
    if t >= points[n - 1].0 {
        return points[n - 1].1;
    }
    let i = points.partition_point(|p| p.0 <= t).saturating_sub(1).min(n - 2);
    let (p1, p2) = (points[i], points[i + 1]);
    let p0 = if i == 0 { p1 } else { points[i - 1] };
    let p3 = if i + 2 >= n { p2 } else { points[i + 2] };
    let u = (t - p1.0) / (p2.0 - p1.0).max(1e-6);
    let (u2, u3) = (u * u, u * u * u);
    0.5 * ((2.0 * p1.1) + (-p0.1 + p2.1) * u + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * u2 + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * u3)
}

pub fn ease_out_cubic(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

pub fn ease_in_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_runs_between_reports() {
        let mut c = Clock::default();
        c.report(10.0, 5_000.0, true);
        assert_eq!(c.position(10.0), 5_000.0);
        assert!((c.position(10.25) - 5_250.0).abs() < 1e-6);
        // Paused: it stays put
        c.report(11.0, 6_000.0, false);
        assert_eq!(c.position(15.0), 6_000.0);
    }

    #[test]
    fn small_drift_is_eased_out_without_going_backwards() {
        let mut c = Clock::default();
        c.report(0.0, 0.0, true);
        // After one second the player says we are 200 ms ahead of it
        c.report(1.0, 800.0, true);
        assert_eq!(c.jumps(), 0);
        let mut last = c.position(1.0);
        assert!((last - 1000.0).abs() < 1e-6, "no jump at the report");
        let mut t = 1.0;
        while t < 2.0 {
            t += 1.0 / 120.0;
            let p = c.position(t);
            assert!(p >= last, "went backwards at {t}: {p} < {last}");
            last = p;
        }
        // And it has converged on the player's clock
        assert!((c.position(2.0) - 1800.0).abs() < 1.0, "{}", c.position(2.0));
    }

    #[test]
    fn a_big_difference_is_a_seek() {
        let mut c = Clock::default();
        c.report(0.0, 0.0, true);
        c.report(1.0, 42_500.0, true);
        assert_eq!(c.jumps(), 1);
        assert_eq!(c.position(1.0), 42_500.0);
        assert!((c.position(1.1) - 42_600.0).abs() < 1e-6);
    }

    #[test]
    fn spring_reaches_its_target_at_any_frame_rate() {
        for fps in [30.0f32, 60.0, 120.0] {
            let mut s = Spring::new(0.0, 2.0, 0.8);
            s.target = 100.0;
            let mut t = 0.0;
            let mut peak = 0.0f32;
            while t < 3.0 {
                peak = peak.max(s.step(1.0 / fps));
                t += 1.0 / fps;
            }
            assert!((s.position - 100.0).abs() < 0.01, "{fps} fps: {}", s.position);
            // A little overshoot, never a wild one
            assert!(peak > 100.0 && peak < 106.0, "{fps} fps: peak {peak}");
        }
        // The same moment in time gives the same place whatever the steps
        let (mut a, mut b) = (Spring::new(0.0, 2.0, 0.8), Spring::new(0.0, 2.0, 0.8));
        a.target = 1.0;
        b.target = 1.0;
        for _ in 0..30 {
            a.step(1.0 / 60.0);
        }
        for _ in 0..60 {
            b.step(1.0 / 120.0);
        }
        assert!((a.position - b.position).abs() < 1e-3, "{} vs {}", a.position, b.position);
    }

    #[test]
    fn critically_damped_spring_does_not_overshoot() {
        let mut s = Spring::new(0.0, 3.0, 1.0);
        s.target = 10.0;
        for _ in 0..240 {
            assert!(s.step(1.0 / 60.0) <= 10.0001);
        }
        assert!(s.settled(0.001));
    }

    #[test]
    fn retargeting_keeps_velocity() {
        let mut s = Spring::new(0.0, 2.0, 1.0);
        s.target = 100.0;
        for _ in 0..6 {
            s.step(1.0 / 60.0);
        }
        let v = s.velocity;
        assert!(v > 0.0);
        s.target = 200.0;
        let before = s.position;
        s.step(1.0 / 600.0);
        assert!(s.position > before && s.velocity > 0.0);
    }

    #[test]
    fn curve_passes_through_its_points() {
        let scale = [(0.0, 0.95), (0.7, 1.025), (1.0, 1.0)];
        assert!((curve(&scale, 0.0) - 0.95).abs() < 1e-6);
        assert!((curve(&scale, 0.7) - 1.025).abs() < 1e-6);
        assert!((curve(&scale, 1.0) - 1.0).abs() < 1e-6);
        assert_eq!(curve(&scale, -1.0), 0.95);
        assert_eq!(curve(&scale, 2.0), 1.0);
        let mid = curve(&scale, 0.35);
        assert!(mid > 0.95 && mid < 1.03);
    }
}
