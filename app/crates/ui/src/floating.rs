//! An element that paints a second one above the page, placed against the
//! first.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Point, Size, Window, point, px, size,
};

/// Paint order among deferred layers.
pub mod layer {
    pub const PANEL: usize = 10;
    pub const DIALOG: usize = 40;
    pub const POPOVER: usize = 50;
    pub const CONFIRM: usize = 60;
    pub const TOAST: usize = 70;
}

type Build = Box<dyn FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> Floated>;

/// What to paint and where, decided once the anchor's bounds are known.
pub(crate) struct Floated {
    pub content: AnyElement,
    /// The room offered to the content. `None` on an axis lets it take its own.
    pub width: Option<Pixels>,
    #[allow(clippy::type_complexity)]
    pub place: Box<dyn FnOnce(Size<Pixels>, &mut App) -> Point<Pixels>>,
}

pub(crate) struct Floating {
    anchor: AnyElement,
    build: Option<Build>,
    priority: usize,
}

impl Floating {
    pub fn new(anchor: AnyElement, priority: usize) -> Self {
        Self {
            anchor,
            build: None,
            priority,
        }
    }

    pub fn content(
        mut self,
        build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> Floated + 'static,
    ) -> Self {
        self.build = Some(Box::new(build));
        self
    }
}

impl Element for Floating {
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
        (self.anchor.request_layout(window, cx), ())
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
        self.anchor.prepaint(window, cx);
        let Some(build) = self.build.take() else {
            return;
        };
        let mut floated = build(bounds, window, cx);
        let width = floated
            .width
            .map_or(AvailableSpace::MinContent, AvailableSpace::Definite);
        let measured =
            floated
                .content
                .layout_as_root(size(width, AvailableSpace::MinContent), window, cx);
        let origin = (floated.place)(measured, cx);
        window.defer_draw(floated.content, origin, self.priority, None);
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
        self.anchor.paint(window, cx);
    }
}

/// The margin kept from the window's edge.
pub(crate) const EDGE: f32 = 8.0;

/// Keeps a box of `length` starting at `at` inside `room`.
pub(crate) fn clamp(at: Pixels, length: Pixels, room: Pixels) -> Pixels {
    at.min(room - length - px(EDGE)).max(px(EDGE))
}

/// Opens down and right of the pointer, flipping on either axis that would
/// leave the window.
pub(crate) fn at_pointer(
    at: Point<Pixels>,
    content: Size<Pixels>,
    view: Size<Pixels>,
) -> Point<Pixels> {
    let edge = px(EDGE);
    let x = if at.x + content.width > view.width - edge {
        at.x - content.width
    } else {
        at.x
    };
    let y = if at.y + content.height > view.height - edge {
        at.y - content.height
    } else {
        at.y
    };
    point(x.max(edge), y.max(edge))
}
