//! What every control shares: focus, the focus ring, tracked text, window
//! dragging and the composer's panel.

use gpui::{
    App, Div, ElementId, FocusHandle, Hsla, InteractiveElement, MouseButton, ParentElement,
    SharedString, Styled, Window, actions, div,
};
use theme::motion::COMPOSER_BORDER;
use theme::{ActiveTheme, u, zoomed};

use crate::transition;

actions!(
    ui,
    [
        FocusNext,
        FocusPrevious,
        /// The sidebar's shortcuts, for whichever view answers them.
        NewSession,
        ShowRoutines,
        SearchSessions,
    ]
);

/// The focus handle of the control with this id, kept while it is rendered.
pub(crate) fn focus_for(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(
            ElementId::NamedChild(id.clone().into(), "focus".into()),
            cx,
            |_, cx| cx.focus_handle().tab_stop(true),
        )
        .read(cx)
        .clone()
}

/// Whether the focus ring shows: CSS `:focus-visible`.
pub fn focus_visible(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.last_input_was_keyboard()
}

/// The 2px accent outline, 2px off a box with this corner radius and border
/// width. Add it as a child of the focused element.
pub fn focus_ring(color: Hsla, radius: f32, border: f32) -> Div {
    let out = -(4.0 + border);
    div()
        .absolute()
        .top(u(out))
        .left(u(out))
        .right(u(out))
        .bottom(u(out))
        .rounded(u(radius + 4.0))
        .border(u(2.0))
        .border_color(color)
}

/// The same outline around a field with a 10px radius and a 1px border that
/// shows it for as long as it has the focus.
pub fn focus_outline(color: Hsla) -> Div {
    div()
        .absolute()
        .top(u(-2.0))
        .left(u(-2.0))
        .right(u(-2.0))
        .bottom(u(-2.0))
        .rounded(u(11.0))
        .border(u(2.0))
        .border_color(color)
}

/// Text with CSS `letter-spacing` in ems, for a font of `size` CSS pixels.
pub fn tracked(text: impl Into<SharedString>, size: f32, em: f32, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .letter_spacing(zoomed(size * em, cx))
        .child(text.into())
}

/// The composer's panel: tinted glass that blurs what is behind it. Its edge
/// says which mode the next turn runs in and whether the field is focused.
pub fn composer_surface(
    id: impl Into<ElementId>,
    focused: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let t = cx.theme();
    let edge = match (focused, t.is_plan()) {
        (true, _) => t.mode_edge_focus,
        (false, true) => t.mode_edge,
        // Execute is the default, so its edge stays neutral.
        (false, false) => t.border,
    };
    let edge = transition::color(&id.into(), "edge", edge, COMPOSER_BORDER, window, cx);
    let t = cx.theme();
    let shadow = t.box_shadow(t.shadow_composer);
    let (glass, blur) = (t.glass, zoomed(22.0, cx));
    div()
        .flex()
        .flex_col()
        .rounded(u(14.0))
        .border(u(1.0))
        .border_color(edge)
        .bg(glass)
        .shadow(shadow)
        .backdrop_blur(blur)
        .backdrop_saturate(1.4)
}

/// A region the window is dragged by, as the title bar it stands for.
pub trait WindowDrag: InteractiveElement + Sized {
    fn window_drag(self) -> Self {
        self.on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
    }
}

impl<T: InteractiveElement> WindowDrag for T {}

/// The accent colour of the focus ring in the theme in force.
pub(crate) fn ring_color(cx: &App) -> Hsla {
    cx.theme().accent
}
