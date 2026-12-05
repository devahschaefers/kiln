//! The cover's wash crossfades when the page or the song changes, instead
//! of snapping from one color to the next.

use hearth::art::Tint;
use std::time::{Duration, Instant};

/// How long one wash takes to give way to the next
pub const CROSSFADE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Wash {
    /// The wash being shown (or faded to)
    cur: Option<Tint>,
    /// The one it's leaving, and when it started to leave
    prev: Option<(Option<Tint>, Instant)>,
}

impl Wash {
    /// Aim at `tint`; true when that starts a fade
    pub fn set(&mut self, tint: Option<Tint>) -> bool {
        if tint == self.cur {
            return false;
        }
        let old = self.cur;
        self.cur = tint;
        self.prev = Some((old, Instant::now()));
        true
    }

    /// The layers to draw, back to front, with their opacity
    pub fn layers(&self) -> Vec<(Tint, f32)> {
        self.layers_at(Instant::now())
    }

    fn layers_at(&self, now: Instant) -> Vec<(Tint, f32)> {
        let p = self.progress(now);
        let mut out = Vec::new();
        if p < 1. {
            if let Some((Some(old), _)) = self.prev {
                out.push((old, 1. - p));
            }
        }
        if let Some(cur) = self.cur {
            out.push((cur, p));
        }
        out
    }

    /// 0 when a fade starts, 1 when it's done (eased)
    fn progress(&self, now: Instant) -> f32 {
        match self.prev {
            None => 1.,
            Some((_, at)) => {
                let t = (now.saturating_duration_since(at).as_secs_f32() / CROSSFADE.as_secs_f32())
                    .clamp(0., 1.);
                // Ease in and out
                t * t * (3. - 2. * t)
            }
        }
    }

    /// Whether a fade is still under way (frames are needed)
    pub fn moving(&self) -> bool {
        self.progress(Instant::now()) < 1.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tint(top: u32) -> Tint {
        Tint { top, bar: top }
    }

    #[test]
    fn crossfades_and_settles() {
        let mut w = Wash::default();
        assert!(w.set(Some(tint(1))));
        assert!(!w.set(Some(tint(1))), "the same wash again is no change");
        let start = w.prev.unwrap().1;
        // From nothing: the new wash fades in alone
        let l = w.layers_at(start);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].1, 0.);
        assert!(w.set(Some(tint(2))));
        let start = w.prev.unwrap().1;
        let mid = w.layers_at(start + CROSSFADE / 2);
        assert_eq!(mid.len(), 2);
        assert_eq!(mid[0].0, tint(1));
        assert!((mid[0].1 - 0.5).abs() < 0.01 && (mid[1].1 - 0.5).abs() < 0.01);
        let end = w.layers_at(start + CROSSFADE * 2);
        assert_eq!(end, vec![(tint(2), 1.)]);
        // To nothing: the old one fades out
        assert!(w.set(None));
        let start = w.prev.unwrap().1;
        assert_eq!(w.layers_at(start + CROSSFADE / 4).len(), 1);
        assert!(w.layers_at(start + CROSSFADE).is_empty());
    }
}
