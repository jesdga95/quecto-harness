//! Blocks the dock's sections and the popovers are laid out from.

use gpui::{App, Div, Styled, div, px};
use theme::{ActiveTheme, FontExt, u};

/// A block of text with the line height for its size.
pub fn text(size: f32) -> Div {
    div()
        .text_size(u(size))
        .line_height(u(size * theme::LINE_HEIGHT))
}

/// The root of a dock section.
pub fn section(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h(px(0.0))
        .text_color(cx.theme().text)
        .sans()
}

/// The row under a section's header, before its content.
pub fn path_row(cx: &App) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(u(8.0))
        .min_h(u(38.0))
        .py(u(8.0))
        .pr(u(12.0))
        .pl(u(16.0))
        .border_b(u(1.0))
        .border_color(cx.theme().hair)
}
