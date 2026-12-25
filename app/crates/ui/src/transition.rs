//! CSS transitions: a value that eases from where it is to a new target.
//! Reduced motion jumps. Nothing moves on an element's first frame.

use std::time::{Duration, Instant};

use gpui::{App, ElementId, Entity, Hsla, Window};
use theme::motion::{ColorFade, EASE};

fn key(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(id.clone().into(), name.into())
}

/// The colour to draw this frame on the way to `target`. `id` and `name` tell
/// this property apart from the others of the same view.
pub fn color(
    id: &ElementId,
    name: &'static str,
    target: Hsla,
    duration: Duration,
    window: &mut Window,
    cx: &mut App,
) -> Hsla {
    let state = window.use_keyed_state(key(id, name), cx, |_, _| ColorFade::still(target));
    let now = cx.background_executor().now();
    let duration = if cx.reduce_motion() {
        Duration::ZERO
    } else {
        duration
    };
    let (value, done) = state.update(cx, |fade, _| {
        fade.retarget(target, duration, now);
        (fade.value(now), fade.done(now))
    });
    if !done {
        window.request_animation_frame();
    }
    value
}

#[derive(Clone, Copy)]
struct Number {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Number {
    fn at(&self, now: Instant) -> (f32, bool) {
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= self.duration {
            return (self.to, true);
        }
        let t = EASE.at(elapsed.as_secs_f32() / self.duration.as_secs_f32());
        (self.from + (self.to - self.from) * t, false)
    }
}

/// [`color`] for a plain number, such as an opacity.
pub fn number(
    id: &ElementId,
    name: &'static str,
    target: f32,
    duration: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(key(id, name), cx, |_, _| Number {
        from: target,
        to: target,
        start: now,
        duration: Duration::ZERO,
    });
    let duration = if cx.reduce_motion() {
        Duration::ZERO
    } else {
        duration
    };
    let (value, done) = state.update(cx, |n, _| {
        if n.to != target {
            *n = Number {
                from: n.at(now).0,
                to: target,
                start: now,
                duration,
            };
        }
        n.at(now)
    });
    if !done {
        window.request_animation_frame();
    }
    value
}

/// Whether the pointer is over an element, for one that eases into its hover
/// look. Pass the second value to the element's `on_hover`.
pub fn hover(
    id: &ElementId,
    window: &mut Window,
    cx: &mut App,
) -> (bool, impl Fn(&bool, &mut Window, &mut App) + 'static) {
    let state: Entity<bool> = window.use_keyed_state(key(id, "hover"), cx, |_, _| false);
    let over = *state.read(cx);
    (over, move |over: &bool, _: &mut Window, cx: &mut App| {
        state.update(cx, |v, cx| {
            *v = *over;
            cx.notify();
        })
    })
}
