//! Phosphor icons, regular weight, coloured like the text around them.

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, LayoutId, Pixels,
    Radians, Style, TransformationMatrix, Window, point, px,
};
use theme::u;

macro_rules! icons {
    ($($name:ident,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon {
            $($name,)*
        }

        impl Icon {
            pub const ALL: &[Icon] = &[$(Icon::$name,)*];

            pub(crate) fn path(self) -> &'static str {
                match self {
                    $(Icon::$name => concat!("icons/", stringify!($name), ".svg"),)*
                }
            }

            pub(crate) fn svg(self) -> &'static [u8] {
                match self {
                    $(Icon::$name => include_bytes!(concat!(
                        "../../../assets/icons/", stringify!($name), ".svg"
                    )),)*
                }
            }
        }
    };
}

include!("icon_list.rs");

impl Icon {
    /// The icon at `size` CSS pixels square.
    pub fn size(self, size: f32) -> IconElement {
        IconElement {
            path: self.path(),
            width: size,
            height: size,
            color: None,
            rotation: 0.0,
        }
    }
}

/// A monochrome shape. Without a colour of its own it takes the text colour in
/// force, as `currentColor` does, so a hovered parent recolours it.
pub struct IconElement {
    pub(crate) path: &'static str,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) color: Option<Hsla>,
    rotation: f32,
}

impl IconElement {
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Turns the icon clockwise about its centre.
    pub fn rotate(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }
}

impl Element for IconElement {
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
        let mut style = Style::default();
        style.size.width = u(self.width).into();
        style.size.height = u(self.height).into();
        style.flex_shrink = 0.0;
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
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
        let color = self.color.unwrap_or_else(|| window.text_style().color);
        let mut transform = TransformationMatrix::unit();
        if self.rotation != 0.0 {
            let scale = window.scale_factor();
            let center = bounds.center();
            let center = point(center.x * scale, center.y * scale);
            let back = point(px(-f32::from(center.x)), px(-f32::from(center.y)));
            transform = transform
                .translate(center.map(|v| gpui::ScaledPixels::from(f32::from(v))))
                .rotate(Radians(self.rotation))
                .translate(back.map(|v| gpui::ScaledPixels::from(f32::from(v))));
        }
        // A missing asset source leaves the icon's room empty.
        let _ = window.paint_svg(bounds, self.path.into(), None, transform, color, cx);
    }
}
