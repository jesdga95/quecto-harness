//! An element drawn as one picture that an animation poses, without its view being
//! drawn again.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, GroupAnimation, GroupEffects,
    InspectorElementId, IntoElement, LayoutId, Pixels, Window,
};

pub struct Posed {
    child: AnyElement,
    animation: GroupAnimation,
}

impl Posed {
    pub fn new(child: impl IntoElement, animation: GroupAnimation) -> Self {
        Self {
            child: child.into_any_element(),
            animation,
        }
    }
}

impl Element for Posed {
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
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let still = cx.reduce_motion();
        let effects = GroupEffects {
            animation: (!still).then(|| self.animation.clone()),
            ..GroupEffects::default()
        };
        window.paint_group(bounds, &effects, |window| self.child.paint(window, cx));
    }
}
