//! The 34x18 switch.

use std::rc::Rc;

use gpui::{
    Animation, AnimationExt, App, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::{ActiveTheme, motion, u};

use crate::base::{focus_for, focus_ring, focus_visible, ring_color};
use crate::button::Force;
use crate::transition;

type Change = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    label: SharedString,
    disabled: bool,
    force: Force,
    on_change: Option<Change>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, on: bool, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            on,
            label: label.into(),
            disabled: false,
            force: Force::None,
            on_change: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn force(mut self, force: Force) -> Self {
        self.force = force;
        self
    }

    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_for(&self.id, window, cx);
        let ringed =
            !self.disabled && (self.force == Force::Focus || focus_visible(&focus, window));
        // The knob slides only after the value has changed under this element.
        let memory = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "was".into()),
            cx,
            |_, _| (self.on, false),
        );
        let (was, mut slid) = *memory.read(cx);
        if was != self.on {
            slid = true;
            memory.update(cx, |m, _| *m = (self.on, true));
        }
        let t = cx.theme();
        let on = self.on;
        let (track, edge) = if on {
            (t.btn, gpui::transparent_black())
        } else {
            (t.surface_2, t.border_2)
        };
        let knob_color = if on { t.btn_text } else { t.muted };
        let ring = ring_color(cx);
        let id = &self.id;
        let mut ease =
            |name, colour| transition::color(id, name, colour, motion::SWITCH, window, cx);
        let track = ease("track", track);
        let edge = ease("edge", edge);
        let knob_color = ease("knob-fill", knob_color);
        let knob = div()
            .absolute()
            .top(u(2.0))
            .size(u(12.0))
            .rounded_full()
            .bg(knob_color);
        let at = move |p: f32| if on { 2.0 + 16.0 * p } else { 18.0 - 16.0 * p };
        let knob = if slid && !cx.reduce_motion() {
            knob.with_animation(
                ElementId::named_usize("knob", usize::from(on)),
                Animation::new(motion::SWITCH).with_easing(|x| motion::EASE.at(x)),
                move |k, p| k.left(u(at(p))),
            )
            .into_any_element()
        } else {
            knob.left(u(at(1.0))).into_any_element()
        };

        div()
            .id(self.id)
            .relative()
            .flex_shrink_0()
            .w(u(34.0))
            .h(u(18.0))
            .rounded_full()
            .border(u(1.0))
            .border_color(edge)
            .bg(track)
            .role(gpui::Role::Switch)
            .aria_label(self.label)
            .when(self.disabled, |d| d.cursor_not_allowed())
            .when(!self.disabled, |d| d.track_focus(&focus).cursor_pointer())
            .child(knob)
            .when(ringed, |d| d.child(focus_ring(ring, 9.0, 1.0)))
            .when_some(self.on_change.filter(|_| !self.disabled), |d, f| {
                d.on_click(move |_, w, cx| f(!on, w, cx))
            })
    }
}
