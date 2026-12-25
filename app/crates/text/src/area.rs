//! The element a transcript sits in, which turns the pointer and keys into a
//! selection.

use crate::selection::{self, Pos};
use gpui::prelude::*;
use gpui::{
    App, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, KeyContext, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, ScrollDelta, ScrollEvent, Window, WindowId, actions,
    point, px,
};
use gpui_base::input::{Copy as MenuCopy, SelectAll as MenuSelectAll};
use std::any::TypeId;

actions!(text, [SelectAll, CopySelection]);

/// The key context of an area, which the copy and select all keys are bound in.
pub(crate) const CONTEXT: &str = "TextSelection";

/// Wraps what holds selectable text. The rows painted inside it select
/// together, and scroll is left to the list inside.
pub fn area(scope: u32, child: impl IntoElement) -> Area {
    Area {
        scope,
        child: child.into_any_element(),
        autoscroll: false,
    }
}

pub struct Area {
    scope: u32,
    child: gpui::AnyElement,
    autoscroll: bool,
}

impl Area {
    /// Scrolls what is under a drag held past the top or bottom edge, for a
    /// list that does not do so itself.
    pub fn autoscroll(mut self) -> Area {
        self.autoscroll = true;
        self
    }
}

impl Element for Area {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::NamedInteger(
            "text-area".into(),
            self.scope.into(),
        ))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        // Under the child's, which stay the ones on top.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let key = (window.window_handle().window_id(), self.scope);
        let held = selection::store(cx)
            .areas
            .entry(key)
            .or_default()
            .focus
            .clone();
        let focus = held.unwrap_or_else(|| cx.focus_handle());
        window.set_focus_handle(&focus, cx);
        if let Some(area) = selection::store(cx).areas.get_mut(&key) {
            area.focus = Some(focus);
        }
        self.child.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let window_id = window.window_handle().window_id();
        let key = (window_id, self.scope);
        if let Ok(context) = KeyContext::parse(CONTEXT) {
            window.set_key_context(context);
        }
        listen(key, hitbox.clone(), window);
        selection::begin_frame(cx);
        selection::store(cx).current.push(key);
        self.child.paint(window, cx);
        let store = selection::store(cx);
        store.current.pop();
        let Some(area) = store.areas.get_mut(&key) else {
            return;
        };
        selection::finish_frame(area);
        if !area.dragging {
            return;
        }
        // A list that scrolled under a held pointer moves the far end with it.
        // Kept from the pointer's own events, since a scroll sent from here
        // moves the window's idea of where the pointer is.
        let at = area.pointer;
        let bounds = hitbox.bounds;
        extend(key, clamp(at, bounds), window, cx);
        let past = if at.y < bounds.top() {
            bounds.top() - at.y
        } else if at.y > bounds.bottom() {
            bounds.bottom() - at.y
        } else {
            px(0.0)
        };
        if self.autoscroll && past != px(0.0) {
            let by = drag_step(past);
            // Just inside the edge, where the list is.
            let position = clamp(at, bounds.dilate(px(-1.0)));
            window.on_next_frame(move |window, cx| {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.0), by)),
                        ..Default::default()
                    }),
                    cx,
                );
                window.refresh();
            });
            window.request_animation_frame();
        }
    }
}

/// How far to scroll in one frame for a pointer held `past` a box's edge.
pub fn drag_step(past: Pixels) -> Pixels {
    past.clamp(px(-40.0), px(40.0)) * 0.5
}

fn clamp(at: gpui::Point<Pixels>, b: Bounds<Pixels>) -> gpui::Point<Pixels> {
    point(at.x, at.y.clamp(b.top(), b.bottom()))
}

/// Moves the far end of the selection to a point, by words or lines after a
/// double or triple click.
fn extend(key: (WindowId, u32), at: gpui::Point<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(to) = selection::pos_at(cx, key, at) else {
        return;
    };
    let Some((anchor, focus, scope)) = selection::current(cx, key.0) else {
        return;
    };
    if scope != key.1 {
        return;
    }
    let unit = selection::store(cx)
        .areas
        .get(&key)
        .and_then(|a| a.unit.clone());
    let (anchor, next) = match unit {
        Some((start, end, clicks)) => {
            let (low, high) = selection::unit_around(&to, clicks);
            if selection::order_of(cx, scope, &to, &start) {
                (end, low)
            } else {
                (
                    start,
                    if selection::order_of(cx, scope, &high, &end) {
                        end
                    } else {
                        high
                    },
                )
            }
        }
        None => (anchor, to),
    };
    let same = |a: &Pos, b: &Pos| (a.row, a.block, a.offset) == (b.row, b.block, b.offset);
    if !same(&next, &focus) {
        selection::set(window, cx, scope, anchor, next);
    }
}

fn listen(key: (WindowId, u32), hitbox: Hitbox, window: &mut Window) {
    // Registered before the child's listeners, so that a control inside can
    // keep a press to itself by stopping it.
    let held = hitbox.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
            return;
        }
        if !held.is_hovered(window) {
            // Something laid over the area keeps the selection.
            if !held.bounds.contains(&event.position)
                && selection::current(cx, key.0).is_some_and(|s| s.2 == key.1)
            {
                selection::clear_selection(window, cx);
            }
            return;
        }
        let Some(focus) = selection::store(cx)
            .areas
            .get(&key)
            .and_then(|a| a.focus.clone())
        else {
            return;
        };
        if !focus.contains_focused(window, cx) {
            window.focus(&focus, cx);
        }
        let Some(at) = selection::pos_at(cx, key, event.position) else {
            return;
        };
        let unit = (event.click_count >= 2).then(|| {
            let (a, b) = selection::unit_around(&at, event.click_count);
            (a, b, event.click_count)
        });
        let (anchor, focus) = match (&unit, selection::current(cx, key.0)) {
            (Some((a, b, _)), _) => (a.clone(), b.clone()),
            (None, Some((anchor, _, scope))) if event.modifiers.shift && scope == key.1 => {
                (anchor, at)
            }
            _ => (at.clone(), at),
        };
        if let Some(area) = selection::store(cx).areas.get_mut(&key) {
            area.unit = unit;
            area.dragging = true;
            area.pointer = event.position;
        }
        selection::set(window, cx, key.1, anchor, focus);
    });
    let held = hitbox.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        let dragging = selection::store(cx)
            .areas
            .get(&key)
            .is_some_and(|a| a.dragging);
        if phase == DispatchPhase::Bubble && dragging {
            if let Some(area) = selection::store(cx).areas.get_mut(&key) {
                area.pointer = event.position;
            }
            if event.pressed_button == Some(MouseButton::Left) {
                extend(key, clamp(event.position, held.bounds), window, cx);
                window.refresh();
            } else if let Some(area) = selection::store(cx).areas.get_mut(&key) {
                area.dragging = false;
            }
        }
    });
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture
            && let Some(area) = selection::store(cx).areas.get_mut(&key)
        {
            area.dragging = false;
        }
    });
    // The keys send this crate's actions and the Edit menu the text input's.
    for action in [TypeId::of::<SelectAll>(), TypeId::of::<MenuSelectAll>()] {
        window.on_action(action, move |_, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                selection::select_all(window, cx, key.1);
                cx.stop_propagation();
            }
        });
    }
    for action in [TypeId::of::<CopySelection>(), TypeId::of::<MenuCopy>()] {
        window.on_action(action, move |_, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                if crate::copy_selection(window, cx) {
                    cx.stop_propagation();
                } else {
                    cx.propagate();
                }
            }
        });
    }
}
