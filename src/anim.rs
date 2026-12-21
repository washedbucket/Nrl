//! Animation: easing curves, transitions, values that move toward a target over time ([`Animated`]), the frame
//! scheduler that tells the app loop when to draw next ([`Scheduler`]) and the friction model behind kinetic
//! scrolling ([`Kinetic`]). Time is in seconds, as a plain `f64` the loop hands over, so the same code runs on the
//! web, where `std::time::Instant` is not available.

use crate::geometry::{Color, Point, Rect};

/// An easing curve: maps progress 0..1 to eased progress (springs and back curves may overshoot 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// A CSS `cubic-bezier(x1, y1, x2, y2)`.
    Bezier(f32, f32, f32, f32),
    /// A damped spring settling on 1; `damping` 1 is critical (no overshoot), lower bounces.
    Spring {
        stiffness: f32,
        damping: f32,
    },
    /// Overshoots a little before settling (Material's "emphasized" feel).
    Back,
}

impl Curve {
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Curve::Linear => t,
            Curve::EaseIn => Curve::Bezier(0.42, 0.0, 1.0, 1.0).at(t),
            Curve::EaseOut => Curve::Bezier(0.0, 0.0, 0.58, 1.0).at(t),
            Curve::EaseInOut => Curve::Bezier(0.42, 0.0, 0.58, 1.0).at(t),
            Curve::Bezier(x1, y1, x2, y2) => bezier(x1, y1, x2, y2, t),
            Curve::Spring { stiffness, damping } => {
                if t >= 1.0 {
                    return 1.0;
                }
                // The transition's duration is mapped onto the spring's settling time.
                let omega = stiffness.max(1.0).sqrt();
                let zeta = damping.clamp(0.05, 1.0);
                let time = t * 6.0 / (zeta * omega).max(0.5);
                if zeta >= 1.0 {
                    1.0 - (1.0 + omega * time) * (-omega * time).exp()
                } else {
                    let wd = omega * (1.0 - zeta * zeta).sqrt();
                    1.0 - (-zeta * omega * time).exp() * ((wd * time).cos() + zeta * omega / wd * (wd * time).sin())
                }
            }
            Curve::Back => {
                let s = 1.70158;
                let u = t - 1.0;
                1.0 + u * u * ((s + 1.0) * u + s)
            }
        }
    }
}

/// `cubic-bezier`: solve x(u) = t for u with Newton steps (bisection as the fallback), then return y(u).
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let coord = |a: f32, b: f32, u: f32| 3.0 * a * u * (1.0 - u) * (1.0 - u) + 3.0 * b * u * u * (1.0 - u) + u * u * u;
    let slope = |a: f32, b: f32, u: f32| {
        3.0 * a * (1.0 - u) * (1.0 - u) + 6.0 * (b - a) * u * (1.0 - u) + 3.0 * (1.0 - b) * u * u
    };
    let mut u = t;
    for _ in 0..8 {
        let dx = coord(x1, x2, u) - t;
        if dx.abs() < 1e-5 {
            return coord(y1, y2, u);
        }
        let d = slope(x1, x2, u);
        if d.abs() < 1e-6 {
            break;
        }
        u = (u - dx / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        u = (lo + hi) / 2.0;
        if coord(x1, x2, u) < t {
            lo = u;
        } else {
            hi = u;
        }
    }
    coord(y1, y2, u)
}

/// How a change animates: duration and delay in seconds, and the curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub duration: f32,
    pub delay: f32,
    pub curve: Curve,
}

impl Transition {
    pub fn new(duration: f32, curve: Curve) -> Transition {
        Transition { duration, delay: 0.0, curve }
    }

    pub fn delay(mut self, seconds: f32) -> Transition {
        self.delay = seconds;
        self
    }

    /// Progress (eased) at `elapsed` seconds since the change.
    pub fn progress(&self, elapsed: f64) -> f32 {
        let t = (elapsed as f32 - self.delay) / self.duration.max(1e-4);
        self.curve.at(t)
    }

    pub fn done(&self, elapsed: f64) -> bool {
        elapsed as f32 >= self.delay + self.duration
    }
}

impl Default for Transition {
    fn default() -> Transition {
        Transition::new(0.2, Curve::EaseOut)
    }
}

/// Values that can be blended.
pub trait Lerp: Clone + PartialEq {
    fn lerp(&self, to: &Self, t: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(&self, to: &f32, t: f32) -> f32 {
        self + (to - self) * t
    }
}

impl Lerp for Point {
    fn lerp(&self, to: &Point, t: f32) -> Point {
        Point::lerp(*self, *to, t)
    }
}

impl Lerp for Color {
    fn lerp(&self, to: &Color, t: f32) -> Color {
        Color::lerp(*self, *to, t)
    }
}

impl Lerp for Rect {
    fn lerp(&self, to: &Rect, t: f32) -> Rect {
        crate::geometry::rect(
            self.x.lerp(&to.x, t),
            self.y.lerp(&to.y, t),
            self.width.lerp(&to.width, t),
            self.height.lerp(&to.height, t),
        )
    }
}

/// A value that eases toward its target whenever the target changes (an implicit animation).
#[derive(Clone, Debug)]
pub struct Animated<T: Lerp> {
    from: T,
    to: T,
    start: f64,
    pub transition: Transition,
}

impl<T: Lerp> Animated<T> {
    pub fn new(value: T, transition: Transition) -> Animated<T> {
        Animated { from: value.clone(), to: value, start: f64::NEG_INFINITY, transition }
    }

    /// Moves the target; a running animation continues from where it is now.
    pub fn set(&mut self, target: T, now: f64) {
        if target != self.to {
            self.from = self.value(now);
            self.to = target;
            self.start = now;
        }
    }

    /// Jumps to `value` with no animation.
    pub fn snap(&mut self, value: T) {
        self.from = value.clone();
        self.to = value;
        self.start = f64::NEG_INFINITY;
    }

    pub fn target(&self) -> &T {
        &self.to
    }

    pub fn value(&self, now: f64) -> T {
        let elapsed = now - self.start;
        if self.transition.done(elapsed) {
            self.to.clone()
        } else {
            self.from.lerp(&self.to, self.transition.progress(elapsed))
        }
    }

    pub fn running(&self, now: f64) -> bool {
        !self.transition.done(now - self.start)
    }
}

/// When the next frame is due: animations ask for the next display frame, timers (a tooltip's delay, the caret's
/// blink) for a later time. The loop sleeps until the earliest request.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scheduler {
    next: Option<f64>,
}

/// Seconds per frame at 60 Hz.
pub const FRAME: f64 = 1.0 / 60.0;

impl Scheduler {
    /// Asks for a frame at `at` seconds (keeps the earliest request).
    pub fn at(&mut self, at: f64) {
        self.next = Some(self.next.map_or(at, |n| n.min(at)));
    }

    /// Asks for the next display frame after `now`.
    pub fn frame(&mut self, now: f64) {
        self.at(now + FRAME);
    }

    pub fn next(&self) -> Option<f64> {
        self.next
    }

    pub fn due(&self, now: f64) -> bool {
        self.next.is_some_and(|n| now >= n)
    }

    pub fn clear(&mut self) {
        self.next = None;
    }
}

/// Fling physics: a velocity (pixels per second) that friction slows exponentially, as iOS and Flutter scroll.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Kinetic {
    pub velocity: f32,
}

impl Kinetic {
    /// Fraction of velocity left after one second.
    const DECAY: f32 = 0.05;

    /// Advances `dt` seconds; returns the distance moved.
    pub fn step(&mut self, dt: f32) -> f32 {
        let k = Self::DECAY.ln();
        let before = self.velocity;
        self.velocity *= (k * dt).exp();
        let moved = (self.velocity - before) / k;
        if self.velocity.abs() < 8.0 {
            self.velocity = 0.0;
        }
        moved
    }

    pub fn moving(&self) -> bool {
        self.velocity != 0.0
    }
}

/// Velocity from the last few samples of a moving pointer (pixels per second).
#[derive(Clone, Debug, Default)]
pub struct VelocityTracker {
    samples: Vec<(f64, Point)>,
}

impl VelocityTracker {
    pub fn add(&mut self, time: f64, p: Point) {
        self.samples.retain(|(t, _)| time - t < 0.1);
        self.samples.push((time, p));
    }

    pub fn velocity(&self) -> Point {
        match (self.samples.first(), self.samples.last()) {
            (Some(&(t0, p0)), Some(&(t1, p1))) if t1 - t0 > 0.005 => {
                let dt = (t1 - t0) as f32;
                crate::geometry::point((p1.x - p0.x) / dt, (p1.y - p0.y) / dt)
            }
            _ => crate::geometry::point(0.0, 0.0),
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}
