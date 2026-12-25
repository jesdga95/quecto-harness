//! Placing a native view in an element. GPUI clips one to a rectangle only, so
//! rounded corners are painted over it in the colour around it.

use gpui::{
    BorderStyle, ContentMask, Corners, Edges, Hsla, IntoElement, NativeView, ParentElement, Pixels,
    Styled, canvas, div, quad,
};

/// The corners a native view is cut to, and what shows through them.
#[derive(Clone, Copy, Default)]
pub struct Frame {
    pub radii: Corners<Pixels>,
    pub behind: Hsla,
}

pub(crate) fn corners(frame: Frame) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let r = frame.radii;
            let most = r
                .top_left
                .max(r.top_right)
                .max(r.bottom_left)
                .max(r.bottom_right);
            if most <= Pixels::ZERO {
                return;
            }
            // A ring outside the box whose inner edge is the rounded corner.
            let outer = Corners {
                top_left: r.top_left + most,
                top_right: r.top_right + most,
                bottom_left: r.bottom_left + most,
                bottom_right: r.bottom_right + most,
            };
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(quad(
                    bounds.dilate(most),
                    outer,
                    gpui::transparent_black(),
                    Edges::all(most),
                    frame.behind,
                    BorderStyle::Solid,
                ));
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The view filling its parent, with its corners cut.
pub(crate) fn framed(view: &NativeView, frame: Frame) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(view.clone())
        .child(corners(frame))
}
