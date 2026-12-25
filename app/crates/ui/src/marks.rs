//! The working marks: the spinner and the square and diamond that move while
//! a session works or waits.

use std::{
    f32::consts::{FRAC_PI_4, PI},
    time::Duration,
};

use gpui::{
    Animation, AnimationExt, App, Corners, ElementId, Gradient, GroupAnimation, GroupEffects,
    GroupPose, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Point, Radians, RenderOnce,
    Styled, Window, canvas, div, point, px,
};
use theme::{ActiveTheme, motion, u};

/// The logo's rounded plate as a 1.6px ring with a segment running round it.
#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: f32,
    color: Option<Hsla>,
}

impl Spinner {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: 14.0,
            color: None,
        }
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

/// The ring with its segment starting `turn` of the way round from the top.
fn ring(size: f32, turn: f32, run: Hsla, track: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let unit = bounds.size.width / 14.0;
            let stops = [(0.0, run), (0.24, run), (0.24, track), (1.0, track)];
            let gradient =
                Gradient::conic(gpui::point(0.5, 0.5), turn * 360.0, stops).ring(unit * 1.6);
            window.paint_gradient(bounds, Corners::all(unit * 4.0), &gradient);
        },
    )
    .size(u(size))
    .flex_shrink_0()
}

impl RenderOnce for Spinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let (run, track) = (self.color.unwrap_or(t.mode_spin), t.border_2);
        let size = self.size;
        // The angle is part of the gradient, so each frame paints it again.
        div().size(u(size)).flex_shrink_0().with_animation(
            self.id,
            Animation::new(motion::SPINNER).repeat(),
            move |d, turn| d.child(ring(size, turn, run, track)),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoMark {
    Doing,
    Done,
}

impl TodoMark {
    /// The mark's line in units of the 14px square, from its centre.
    fn line(self) -> [(f32, f32); 3] {
        match self {
            TodoMark::Doing => [(-1.25, -2.5), (1.25, 0.0), (-1.25, 2.5)],
            TodoMark::Done => [(2.7, -1.85), (-1.0, 1.85), (-2.7, 0.15)],
        }
    }
}

/// The 14px square of a plan step with a chevron in hand or a tick when done.
pub fn todo_box(mark: TodoMark, edge: Hsla, ink: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // Edge and mark start from one device pixel, so neither rounds alone.
            let scale = window.scale_factor();
            let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
            let origin = point(snap(bounds.origin.x), snap(bounds.origin.y));
            let bounds = gpui::Bounds::new(origin, bounds.size);
            let unit = bounds.size.width / 14.0;
            window.paint_quad(gpui::quad(
                bounds,
                unit * 3.5,
                gpui::transparent_black(),
                unit * 2.0,
                edge,
                gpui::BorderStyle::Solid,
            ));
            let center = bounds.center();
            let [a, b, c] = mark.line().map(|(x, y)| center + point(unit * x, unit * y));
            let mut path = PathBuilder::stroke(unit * 1.1);
            path.move_to(a);
            path.line_to(b);
            path.line_to(c);
            if let Ok(path) = path.build() {
                window.paint_path(path, ink);
            }
        },
    )
    .size(u(14.0))
    .flex_shrink_0()
}

/// The shortest time between two poses of a mark.
const FRAME: Duration = Duration::from_millis(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// Turns and shrinks, in the mode's colour.
    Working,
    /// A diamond breathing, in warn: held on a person.
    NeedsYou,
    /// A diamond breathing, in the tools blue: a command still running.
    Background,
    /// The working square at rest, in green.
    Finished,
}

/// The 7px session mark in a 12px box.
#[derive(IntoElement)]
pub struct Mark {
    kind: MarkKind,
}

impl Mark {
    pub fn new(kind: MarkKind) -> Self {
        Self { kind }
    }
}

/// A square of `side` with 1.5px corners, turned by `angle`.
fn square(
    center: Point<Pixels>,
    side: f32,
    radius: f32,
    angle: f32,
    color: Hsla,
    window: &mut Window,
) {
    let half = side / 2.0;
    let (sin, cos) = angle.sin_cos();
    let at = |x: f32, y: f32| center + point(px(x * cos - y * sin), px(x * sin + y * cos));
    let r = radius.min(half);
    let mut path = PathBuilder::fill();
    path.move_to(at(-half + r, -half));
    path.line_to(at(half - r, -half));
    path.curve_to(at(half, -half + r), at(half, -half));
    path.line_to(at(half, half - r));
    path.curve_to(at(half - r, half), at(half, half));
    path.line_to(at(-half + r, half));
    path.curve_to(at(-half, half - r), at(-half, half));
    path.line_to(at(-half, -half + r));
    path.curve_to(at(-half + r, -half), at(-half, -half));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The mark's angle, scale and opacity at progress `p` of its cycle.
fn pose(kind: MarkKind, p: f32) -> (f32, f32, f32) {
    // Each keyframe interval takes the whole easing curve.
    let (half, t) = if p < 0.5 {
        (0.0, p * 2.0)
    } else {
        (1.0, p * 2.0 - 1.0)
    };
    match kind {
        MarkKind::Working => {
            let e = motion::EASE_WORKING.at(t);
            let scale = if half == 0.0 {
                1.0 - 0.5 * e
            } else {
                0.5 + 0.5 * e
            };
            ((half + e) * PI / 2.0, scale, 1.0)
        }
        MarkKind::NeedsYou | MarkKind::Background => {
            let e = motion::EASE_IN_OUT.at(t);
            let depth = if half == 0.0 { e } else { 1.0 - e };
            (FRAC_PI_4, 1.0 - 0.3 * depth, 1.0 - 0.55 * depth)
        }
        MarkKind::Finished => (0.0, 1.0, 1.0),
    }
}

impl RenderOnce for Mark {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let kind = self.kind;
        let color = match kind {
            MarkKind::Working => t.mode,
            MarkKind::NeedsYou => t.warn,
            MarkKind::Background => t.c_tools,
            MarkKind::Finished => t.ok,
        };
        let duration = match kind {
            MarkKind::Working => Some(motion::WORKING),
            MarkKind::NeedsYou | MarkKind::Background => Some(motion::BREATHE),
            MarkKind::Finished => None,
        };
        // The animation poses the painted square without painting it again.
        let (base, _, _) = pose(kind, 0.0);
        let animation = duration.filter(|_| !cx.reduce_motion()).map(|duration| {
            GroupAnimation::new(FRAME, move |elapsed| {
                let p = (elapsed.as_secs_f64() / duration.as_secs_f64()).fract() as f32;
                let (angle, scale, alpha) = pose(kind, p);
                GroupPose {
                    rotate: Radians(angle - base),
                    scale: gpui::size(scale, scale),
                    opacity: alpha,
                    ..Default::default()
                }
            })
        });
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let unit = f32::from(bounds.size.width) / 12.0;
                let effects = GroupEffects {
                    animation: animation.clone(),
                    ..Default::default()
                };
                window.paint_group(bounds, &effects, |window| {
                    let (side, radius) = (7.0 * unit, 1.5 * unit);
                    square(bounds.center(), side, radius, base, color, window);
                });
            },
        )
        .size(u(12.0))
        .flex_shrink_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_marks_are_centred() {
        for mark in [TodoMark::Doing, TodoMark::Done] {
            let line = mark.line();
            for at in [line.map(|p| p.0), line.map(|p| p.1)] {
                let low = at.into_iter().fold(f32::MAX, f32::min);
                let high = at.into_iter().fold(f32::MIN, f32::max);
                assert_eq!(low + high, 0.0, "{mark:?}");
            }
        }
    }

    #[test]
    fn marks_follow_their_keyframes() {
        assert_eq!(pose(MarkKind::Working, 0.0), (0.0, 1.0, 1.0));
        let (angle, scale, _) = pose(MarkKind::Working, 0.5);
        assert!((angle - PI / 2.0).abs() < 0.001 && (scale - 0.5).abs() < 0.001);
        let (_, scale, alpha) = pose(MarkKind::NeedsYou, 0.5);
        assert!((scale - 0.7).abs() < 0.001 && (alpha - 0.45).abs() < 0.001);
    }
}
