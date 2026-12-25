//! Makes a box of code selectable on its own: a drag in it selects its lines,
//! and no area around it takes the press.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Element, ElementId, Global, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, SharedString, Window,
    point, px,
};
use text::{Place, Row, TextId};

use crate::Doc;

fn hashed(id: &ElementId) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

/// The selection scope of the box named `id`, never that of a transcript.
pub fn scope_of(id: &ElementId) -> u32 {
    hashed(id) as u32 | 1 << 31
}

/// Puts `child` in a selection of its own. The scope is from [`scope_of`], and
/// the parent element must hold no other selectable box. A drag held past an
/// edge that cuts the box off scrolls what holds it.
pub fn selectable(scope: u32, child: impl IntoElement) -> Selectable {
    Selectable {
        scope,
        scrolls: false,
        inner: text::area(scope, child).into_any_element(),
    }
}

pub struct Selectable {
    scope: u32,
    scrolls: bool,
    inner: AnyElement,
}

impl Selectable {
    /// `child` scrolls up and down itself, so a drag past its edges moves it.
    pub fn scrolls(mut self) -> Selectable {
        self.scrolls = true;
        self
    }
}

/// The box a press began in, while it is held, and where the pointer is.
#[derive(Default)]
struct Drag(Option<(u32, Point<Pixels>)>);

impl Global for Drag {}

/// How far to scroll this frame for a pointer held at `at`, upwards positive.
fn past(at: Point<Pixels>, bounds: Bounds<Pixels>, seen: Bounds<Pixels>, scrolls: bool) -> Pixels {
    let mask = bounds.intersect(&seen);
    let by = if at.y < mask.top() && (scrolls || bounds.top() < seen.top()) {
        mask.top() - at.y
    } else if at.y > mask.bottom() && (scrolls || bounds.bottom() > seen.bottom()) {
        mask.bottom() - at.y
    } else {
        px(0.0)
    };
    text::drag_step(by)
}

impl Element for Selectable {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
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
        (self.inner.request_layout(window, cx), ())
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
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.inner.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Registered first, so it runs after the listeners inside and before
        // those of any area around.
        let held = hitbox.clone();
        let scope = self.scope;
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && held.is_hovered(window)
            {
                cx.default_global::<Drag>().0 = Some((scope, event.position));
                cx.stop_propagation();
            }
        });
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            let drag = &mut cx.default_global::<Drag>().0;
            if phase == DispatchPhase::Bubble && drag.is_some_and(|d| d.0 == scope) {
                let held = event.pressed_button == Some(MouseButton::Left);
                *drag = held.then_some((scope, event.position));
            }
        });
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                cx.default_global::<Drag>().0 = None;
            }
        });
        self.inner.paint(window, cx);

        let Some((_, at)) = cx.default_global::<Drag>().0.filter(|d| d.0 == scope) else {
            return;
        };
        let seen = window.content_mask().bounds;
        let by = past(at, bounds, seen, self.scrolls);
        if by == px(0.0) {
            return;
        }
        // Just inside the edge, where the box that scrolls is.
        let shown = bounds.intersect(&seen).dilate(px(-1.0));
        let position = point(at.x, at.y.clamp(shown.top(), shown.bottom()));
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

/// Where each code row of a document starts in its joined text.
struct Joined {
    doc: u64,
    starts: Rc<Vec<usize>>,
}

#[derive(Default)]
struct Rows(HashMap<TextId, Joined>);

impl Global for Rows {}

/// Gives the selection the code of a pane, once for each document it shows.
/// Answers the row's id and where each of the document's rows starts in it.
pub(crate) fn register(
    id: &ElementId,
    scope: u32,
    doc: &Arc<Doc>,
    cx: &mut App,
) -> (TextId, Rc<Vec<usize>>) {
    let text_id = TextId(hashed(id) | 1 << 63);
    if let Some(held) = cx.default_global::<Rows>().0.get(&text_id)
        && held.doc == doc.id()
    {
        return (text_id, held.starts.clone());
    }
    let mut out = String::new();
    let mut starts = Vec::with_capacity(doc.rows().len());
    let mut first = true;
    for row in doc.rows() {
        if row.is_code() {
            if !first {
                out.push('\n');
            }
            first = false;
        }
        starts.push(out.len());
        if row.is_code() {
            out.push_str(&row.text);
        }
    }
    let place = Place {
        scope,
        order: 0,
        quotable: false,
    };
    text::set_row(cx, text_id, place, Row::Text(SharedString::from(out)));
    let starts = Rc::new(starts);
    let joined = Joined {
        doc: doc.id(),
        starts: starts.clone(),
    };
    cx.default_global::<Rows>().0.insert(text_id, joined);
    (text_id, starts)
}

/// Drops every pane's text.
pub(crate) fn clear(cx: &mut App) {
    let rows = std::mem::take(&mut cx.default_global::<Rows>().0);
    for id in rows.into_keys() {
        text::remove_row(cx, id);
    }
}
