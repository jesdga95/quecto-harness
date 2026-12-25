//! The stepped bar and the sampling row built on it.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, DragMoveEvent, ElementId, Empty, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window,
    canvas, div, prelude::FluentBuilder, px,
};
use theme::{ActiveTheme, FontExt, u, zoomed};

use crate::base::{focus_for, focus_ring, focus_visible, ring_color};

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

const THUMB: f32 = 12.0;

/// The drag payload, which keeps one bar's drag from moving another.
struct SliderDrag(ElementId);

/// A bar of `steps` positions. `on_change` hears each new position while the
/// thumb is dragged, `on_commit` the position it is let go at.
#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    steps: usize,
    index: usize,
    label: SharedString,
    on_change: Option<Pick>,
    on_commit: Option<Pick>,
}

impl Slider {
    pub fn new(
        id: impl Into<ElementId>,
        steps: usize,
        index: usize,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            steps: steps.max(1),
            index,
            label: label.into(),
            on_change: None,
            on_commit: None,
        }
    }

    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn on_commit(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Rc::new(f));
        self
    }
}

/// The position under `x` for a bar spanning `bounds`.
fn position(x: Pixels, bounds: Bounds<Pixels>, thumb: Pixels, steps: usize) -> usize {
    let travel = bounds.size.width - thumb;
    if travel <= px(0.0) || steps < 2 {
        return 0;
    }
    let share = ((x - bounds.left() - thumb / 2.0) / travel).clamp(0.0, 1.0);
    (share * (steps - 1) as f32).round() as usize
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_for(&self.id, window, cx);
        let ringed = focus_visible(&focus, window);
        let bounds = window
            .use_keyed_state(
                ElementId::NamedChild(self.id.clone().into(), "bounds".into()),
                cx,
                |_, _| Rc::new(Cell::new(Bounds::<Pixels>::default())),
            )
            .read(cx)
            .clone();
        let t = cx.theme();
        let (track, thumb_color) = (t.surface_2, t.btn);
        let ring = ring_color(cx);
        let thumb = zoomed(THUMB, cx);
        let (steps, last) = (self.steps, self.steps - 1);
        let index = self.index.min(last);
        let share = if last == 0 {
            0.0
        } else {
            index as f32 / last as f32
        };

        let change = self.on_change.clone();
        let commit = self.on_commit.clone();
        let moved = {
            let (bounds, change) = (bounds.clone(), change.clone());
            move |x: Pixels, window: &mut Window, cx: &mut App| {
                let at = position(x, bounds.get(), thumb, steps);
                if let Some(f) = &change {
                    f(at, window, cx);
                }
                at
            }
        };
        let last_seen = Rc::new(Cell::new(index));
        let release = {
            let (last_seen, commit) = (last_seen.clone(), commit.clone());
            move |window: &mut Window, cx: &mut App| {
                if let Some(f) = &commit {
                    f(last_seen.get(), window, cx);
                }
            }
        };
        let release_out = release.clone();
        let own = self.id.clone();
        let record = bounds.clone();

        div()
            .id(self.id.clone())
            .relative()
            .w_full()
            .h(u(14.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .track_focus(&focus)
            .role(gpui::Role::Slider)
            .aria_label(self.label)
            .child(
                canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(div().w_full().h(u(4.0)).rounded_full().bg(track))
            .child(
                // The thumb's room is the bar less its own width.
                div()
                    .absolute()
                    .top(u(1.0))
                    .left(u(0.0))
                    .right(u(THUMB))
                    .child(
                        div()
                            .absolute()
                            .left(gpui::relative(share))
                            .size(u(THUMB))
                            .rounded_full()
                            .bg(thumb_color),
                    ),
            )
            .when(ringed, |d| d.child(focus_ring(ring, 3.0, 0.0)))
            .on_mouse_down(MouseButton::Left, {
                let (moved, last_seen) = (moved.clone(), last_seen.clone());
                move |e, w, cx| last_seen.set(moved(e.position.x, w, cx))
            })
            .on_drag(SliderDrag(own.clone()), |_, _, _, cx| {
                cx.stop_propagation();
                gpui::AppContext::new(cx, |_| Empty)
            })
            .on_drag_move({
                let last_seen = last_seen.clone();
                move |e: &DragMoveEvent<SliderDrag>, w, cx| {
                    if e.drag(cx).0 == own {
                        last_seen.set(moved(e.event.position.x, w, cx));
                    }
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, w, cx| release(w, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, w, cx| {
                if cx.has_active_drag() {
                    release_out(w, cx)
                }
            })
            .on_key_down(move |e, w, cx| {
                let next = match e.keystroke.key.as_str() {
                    "left" | "down" => index.saturating_sub(1),
                    "right" | "up" => (index + 1).min(last),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(f) = &change {
                    f(next, w, cx);
                }
                if let Some(f) = &commit {
                    f(next, w, cx);
                }
            })
    }
}

/// A label, the value in force, the bar and a line of help. The first position
/// is usually "Auto".
#[derive(IntoElement)]
pub struct SamplingSlider {
    slider: Slider,
    label: SharedString,
    value: SharedString,
    hint: SharedString,
}

impl SamplingSlider {
    pub fn new(
        slider: Slider,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
        hint: impl Into<SharedString>,
    ) -> Self {
        Self {
            slider,
            label: label.into(),
            value: value.into(),
            hint: hint.into(),
        }
    }
}

impl RenderOnce for SamplingSlider {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let (accent, muted) = (t.accent, t.muted);
        div()
            .flex()
            .flex_col()
            .gap(u(8.75))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_baseline()
                    .gap(u(10.5))
                    .text_size(u(13.0))
                    .line_height(u(19.5))
                    .child(self.label)
                    .child(div().mono(cx).text_color(accent).child(self.value)),
            )
            .child(self.slider)
            .child(
                div()
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(muted)
                    .child(self.hint),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn the_pointer_maps_to_the_nearest_step() {
        let bounds = Bounds::new(point(px(10.0), px(0.0)), size(px(112.0), px(14.0)));
        let at = |x| position(px(x), bounds, px(12.0), 5);
        assert_eq!(at(0.0), 0);
        assert_eq!(at(16.0), 0);
        assert_eq!(at(66.0), 2);
        assert_eq!(at(500.0), 4);
    }
}
