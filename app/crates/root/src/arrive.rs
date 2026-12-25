//! The first message's composer drops from where the empty screen had it to
//! where the conversation keeps it.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{
    AnyElement, AnyView, App, Bounds, Context, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Point, Render, Styled,
    Window, div, point,
};
use theme::motion::{EASE_FIRST_SEND, FIRST_SEND};

#[derive(Default)]
struct Path {
    /// Where the composer was last laid out.
    at: Cell<Point<Pixels>>,
    from: Cell<Option<Point<Pixels>>>,
    start: Cell<Option<Instant>>,
}

#[derive(Clone, Default)]
pub(crate) struct Flight(Rc<Path>);

impl Flight {
    /// Starts from where the composer is now.
    pub fn leave(&self) {
        self.0.from.set(Some(self.0.at.get()));
        self.0.start.set(None);
    }

    /// How far off its place the composer is drawn this frame.
    fn offset(&self, to: Point<Pixels>, window: &mut Window, cx: &App) -> Point<Pixels> {
        self.0.at.set(to);
        let Some(from) = self.0.from.get() else {
            return Point::default();
        };
        let now = cx.background_executor().now();
        let start = self.0.start.get().unwrap_or_else(|| {
            self.0.start.set(Some(now));
            now
        });
        let t = now.saturating_duration_since(start).as_secs_f32() / FIRST_SEND.as_secs_f32();
        if t >= 1.0 {
            self.0.from.set(None);
            return Point::default();
        }
        window.request_animation_frame();
        let left = 1.0 - EASE_FIRST_SEND.at(t);
        point((from.x - to.x) * left, (from.y - to.y) * left)
    }
}

pub(crate) struct Arrive {
    child: AnyView,
    flight: Flight,
}

impl Arrive {
    pub fn new(child: AnyView, flight: Flight) -> Self {
        Self { child, flight }
    }
}

impl Render for Arrive {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w_full().child(Moved {
            child: div().w_full().child(self.child.clone()).into_any_element(),
            flight: self.flight.clone(),
        })
    }
}

struct Moved {
    child: AnyElement,
    flight: Flight,
}

impl Element for Moved {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
    ) {
        let offset = self.flight.offset(bounds.origin, window, cx);
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
