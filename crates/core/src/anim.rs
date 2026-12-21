//! One animation engine for every module of the shell.
//!
//! Before this, each module animated its own way:
//!   * `bar` used an exponential follower with a 0.0008 epsilon, whose tail
//!     lasted ~0.85 s after the motion stopped being visible;
//!   * `settings` used a linear ramp with a fixed duration;
//!   * `sidebar` and `notifications` read `ModuleEvent::AnimTick`, which the
//!     runtime only emits for the surface fade-in, so their slide-in could not
//!     be retriggered;
//!   * `notifications` hardcoded `dur = 0.25` in its draw.
//!
//! Three different behaviours, three different feels, and every fix had to be
//! made three times. This module is the single place where motion is defined.
//!
//! # Model
//!
//! An animation is a value that travels from `from` to `to` over a fixed
//! duration, eased on the way out. It always ends on an exact frame — unlike an
//! exponential follower, which never reaches its target and has to be cut off
//! with an epsilon, leaving a long invisible tail that keeps the module
//! repainting at 60 fps for almost a second after every hover.
//!
//! ```ignore
//! let mut hover = Anim::new(0.0);          // starts at 0
//! hover.to(1.0, 150);                      // 150 ms to reach 1
//! // every tick:
//! if hover.advance(dt) { dirty = true; }
//! let alpha = hover.value();               // eased 0..1
//! ```

use std::time::Duration;

/// Easing curve applied to the raw 0..1 progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    /// Fast start, soft landing. The default for anything the pointer drives.
    Out,
    /// Symmetric: slow start, fast middle, slow end. For page transitions.
    InOut,
    /// Constant speed. For progress bars and anything that must not overshoot.
    Linear,
}

impl Easing {
    /// Map raw progress 0..1 to eased progress 0..1.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Out => 1.0 - (1.0 - t).powi(3),
            Easing::InOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Easing::Linear => t,
        }
    }
}

/// A value that animates from `from` to `to` over a fixed duration.
///
/// `progress` is the raw 0..1 position; `value()` returns it eased. The
/// animation is driven by [`Anim::advance`], which takes the real elapsed time
/// so the motion is identical at 60 and 120 Hz.
#[derive(Debug, Clone, Copy)]
pub struct Anim {
    from: f32,
    to: f32,
    /// Raw progress 0..1.
    progress: f32,
    /// Duration in seconds. 0 means "jump straight to the target".
    duration: f32,
    easing: Easing,
}

impl Anim {
    /// A settled animation sitting at `value`.
    pub fn new(value: f32) -> Self {
        Anim {
            from: value,
            to: value,
            progress: 1.0,
            duration: 0.0,
            easing: Easing::Out,
        }
    }

    /// A settled animation at `value` with a default duration, ready to be
    /// retargeted with [`Anim::to`].
    pub fn with_duration(value: f32, ms: u32) -> Self {
        Anim {
            from: value,
            to: value,
            progress: 1.0,
            duration: (ms as f32 / 1000.0).max(0.0),
            easing: Easing::Out,
        }
    }

    /// Pick the easing curve.
    pub fn easing(mut self, easing: Easing) -> Self {
        self.easing = easing;
        self
    }

    /// Retarget the animation to `to` over `ms` milliseconds.
    ///
    /// The animation restarts from wherever it currently is, so retargeting
    /// mid-flight is smooth instead of jumping.
    pub fn to(&mut self, to: f32, ms: u32) {
        let current = self.value();
        if (current - to).abs() < f32::EPSILON {
            self.from = to;
            self.to = to;
            self.progress = 1.0;
            return;
        }
        self.from = current;
        self.to = to;
        self.progress = 0.0;
        self.duration = (ms as f32 / 1000.0).max(0.0);
    }

    /// Retarget using the duration the animation was built with.
    pub fn to_default(&mut self, to: f32) {
        let ms = (self.duration * 1000.0).round() as u32;
        self.to(to, ms);
    }

    /// Jump to `value` with no animation.
    pub fn snap(&mut self, value: f32) {
        self.from = value;
        self.to = value;
        self.progress = 1.0;
    }

    /// Advance by `dt` seconds. Returns true when the value changed, so the
    /// caller knows it must repaint.
    pub fn advance(&mut self, dt: f32) -> bool {
        if self.progress >= 1.0 {
            return false;
        }
        if self.duration <= 0.0 {
            self.progress = 1.0;
            return true;
        }
        self.progress = (self.progress + dt / self.duration).min(1.0);
        true
    }

    /// Current eased value.
    pub fn value(&self) -> f32 {
        let eased = self.easing.apply(self.progress);
        self.from + (self.to - self.from) * eased
    }

    /// Current eased value as `f64`, for cairo coordinates.
    pub fn value_f64(&self) -> f64 {
        self.value() as f64
    }

    /// True while the animation is still moving.
    pub fn is_running(&self) -> bool {
        self.progress < 1.0
    }

    /// Raw progress 0..1, un-eased.
    pub fn progress(&self) -> f32 {
        self.progress
    }

    /// Target value.
    pub fn target(&self) -> f32 {
        self.to
    }
}

/// A frame-rate independent clock for a module's animations.
///
/// Modules used to compute `dt` by hand from `Instant::now()` in every tick
/// handler. This keeps the bookkeeping in one place and clamps the delta so a
/// stalled frame (a suspend, a slow fork) cannot make an animation jump.
#[derive(Debug, Default)]
pub struct Clock {
    last: Option<std::time::Instant>,
}

impl Clock {
    pub fn new() -> Self {
        Clock { last: None }
    }

    /// Seconds since the previous call, clamped to 100 ms.
    pub fn tick(&mut self) -> f32 {
        let now = std::time::Instant::now();
        let dt = self
            .last
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(0.016)
            .clamp(0.0, 0.1);
        self.last = Some(now);
        dt
    }

    /// Forget the last instant, so the next tick starts from a clean 16 ms.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// Convert a theme duration in milliseconds to seconds.
pub fn secs(ms: u32) -> f32 {
    ms as f32 / 1000.0
}

/// A duration in milliseconds as a `Duration`.
pub fn dur(ms: u32) -> Duration {
    Duration::from_millis(ms as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anim_reaches_its_target_exactly() {
        let mut a = Anim::new(0.0);
        a.to(1.0, 150);
        // 150 ms at 16 ms per frame is 10 frames.
        for _ in 0..10 {
            a.advance(0.016);
        }
        assert_eq!(a.value(), 1.0, "the animation must land exactly on the target");
        assert!(!a.is_running(), "it must report itself as finished");
    }

    #[test]
    fn anim_is_frame_rate_independent() {
        // 60 Hz and 120 Hz must land in the same place after the same time.
        let mut a = Anim::new(0.0);
        a.to(1.0, 200);
        for _ in 0..6 {
            a.advance(0.016);
        }
        let mut b = Anim::new(0.0);
        b.to(1.0, 200);
        for _ in 0..12 {
            b.advance(0.008);
        }
        assert!(
            (a.value() - b.value()).abs() < 0.02,
            "60 Hz and 120 Hz diverged: {} vs {}",
            a.value(),
            b.value()
        );
    }

    #[test]
    fn retargeting_mid_flight_is_continuous() {
        let mut a = Anim::new(0.0);
        a.to(1.0, 200);
        for _ in 0..4 {
            a.advance(0.016);
        }
        let mid = a.value();
        assert!(mid > 0.0 && mid < 1.0, "must be mid-flight, got {mid}");
        // Retarget to 0: the value must not jump, it must continue from `mid`.
        a.to(0.0, 200);
        assert!(
            (a.value() - mid).abs() < 0.001,
            "retargeting jumped from {mid} to {}",
            a.value()
        );
    }

    #[test]
    fn settled_anim_reports_no_change() {
        let mut a = Anim::new(1.0);
        assert!(!a.advance(0.016), "a settled animation must not ask for a repaint");
    }

    #[test]
    fn zero_duration_snaps_immediately() {
        let mut a = Anim::new(0.0);
        a.to(1.0, 0);
        assert!(a.advance(0.016));
        assert_eq!(a.value(), 1.0);
    }

    #[test]
    fn easing_curves_are_bounded() {
        for e in [Easing::Out, Easing::InOut, Easing::Linear] {
            assert_eq!(e.apply(0.0), 0.0);
            assert_eq!(e.apply(1.0), 1.0);
            let mid = e.apply(0.5);
            assert!((0.0..=1.0).contains(&mid), "easing left 0..1: {mid}");
        }
    }

    #[test]
    fn clock_clamps_a_stalled_frame() {
        let mut c = Clock::new();
        let first = c.tick();
        assert!(first > 0.0 && first <= 0.1);
        // A second tick immediately after must be tiny, never negative.
        let second = c.tick();
        assert!(second >= 0.0 && second <= 0.1);
    }
}
