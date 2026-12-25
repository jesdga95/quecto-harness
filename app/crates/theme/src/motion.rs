//! Durations, easing curves and the CSS way of moving between two colours.

use std::time::{Duration, Instant};

use gpui::{Hsla, Rgba};

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// Chips, buttons, the picker border.
pub const HOVER: Duration = ms(90);
/// Switch and search hit borders.
pub const SWITCH: Duration = ms(110);
/// Fields, carets, tiles.
pub const FIELD: Duration = ms(120);
pub const COMPOSER_BORDER: Duration = ms(130);
pub const SEND: Duration = ms(180);
pub const RING: Duration = ms(220);
pub const BRACE_COLOR: Duration = ms(300);
pub const GLOW_FADE: Duration = ms(1100);
pub const BRACE_IN: Duration = ms(1100);
pub const RISE: Duration = ms(700);
pub const WORKING: Duration = ms(1200);
pub const BREATHE: Duration = ms(1800);
pub const SPINNER: Duration = ms(1000);
pub const GLOW_BAND: Duration = ms(15_000);
pub const GLOW_POOL: Duration = ms(19_000);
/// The glow's sway while the app loads.
pub const GATHER_BAND: Duration = ms(3500);
pub const GATHER_POOL: Duration = ms(4300);
pub const FIRST_SEND: Duration = ms(980);
/// How long a copy button shows its tick.
pub const COPIED: Duration = ms(1500);
/// How long a toast that is not sticky stays.
pub const TOAST: Duration = ms(6000);

/// A CSS `cubic-bezier(x1, y1, x2, y2)` timing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bezier(pub f32, pub f32, pub f32, pub f32);

pub const EASE: Bezier = Bezier(0.25, 0.1, 0.25, 1.0);
pub const EASE_OUT: Bezier = Bezier(0.0, 0.0, 0.58, 1.0);
pub const EASE_IN_OUT: Bezier = Bezier(0.42, 0.0, 0.58, 1.0);
pub const EASE_WORKING: Bezier = Bezier(0.65, 0.0, 0.35, 1.0);
pub const EASE_BRACE: Bezier = Bezier(0.55, 0.0, 0.25, 1.0);
pub const EASE_RISE: Bezier = Bezier(0.2, 0.7, 0.2, 1.0);
pub const EASE_FIRST_SEND: Bezier = Bezier(0.3, 1.22, 0.45, 1.0);

impl Bezier {
    /// The eased value at progress `x` of the duration.
    pub fn at(self, x: f32) -> f32 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        let curve = |a: f32, b: f32, t: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
        };
        // The x curve is monotonic, so bisection always converges.
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        for _ in 0..24 {
            let mid = (low + high) / 2.0;
            if curve(self.0, self.2, mid) < x {
                low = mid;
            } else {
                high = mid;
            }
        }
        curve(self.1, self.3, (low + high) / 2.0)
    }
}

/// Interpolates two colours as CSS does, in sRGB with premultiplied alpha.
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(from), Rgba::from(to));
    let alpha = a.a + (b.a - a.a) * t;
    if alpha <= 0.0 {
        return Hsla { a: 0.0, ..to };
    }
    let channel = |x: f32, y: f32| (x * a.a + (y * b.a - x * a.a) * t) / alpha;
    Rgba {
        r: channel(a.r, b.r).clamp(0.0, 1.0),
        g: channel(a.g, b.g).clamp(0.0, 1.0),
        b: channel(a.b, b.b).clamp(0.0, 1.0),
        a: alpha.clamp(0.0, 1.0),
    }
    .into()
}

/// A colour in transition.
#[derive(Clone, Copy, Debug)]
pub struct ColorFade {
    from: Hsla,
    to: Hsla,
    start: Instant,
    duration: Duration,
}

impl ColorFade {
    pub fn still(color: Hsla) -> Self {
        Self {
            from: color,
            to: color,
            start: Instant::now(),
            duration: Duration::ZERO,
        }
    }

    /// Heads for `to` from wherever the colour is now.
    pub fn retarget(&mut self, to: Hsla, duration: Duration, now: Instant) {
        if to == self.to {
            return;
        }
        *self = Self {
            from: self.value(now),
            to,
            start: now,
            duration,
        };
    }

    pub fn value(&self, now: Instant) -> Hsla {
        if self.done(now) {
            return self.to;
        }
        let t =
            now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32();
        mix(self.from, self.to, EASE.at(t))
    }

    pub fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }
}
