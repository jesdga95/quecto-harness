//! The boxes and type rules the panes are made of, in CSS pixels.

use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::{ActiveTheme, FontExt, u};
use ui::{Label, Spinner, scrollbar};

/// Running text of `size` with its line height.
pub fn text(size: f32, content: impl Into<SharedString>) -> Div {
    div()
        .text_size(u(size))
        .line_height(u(size * 1.5))
        .child(content.into())
}

pub fn muted(size: f32, content: impl Into<SharedString>, cx: &App) -> Div {
    text(size, content).text_color(cx.theme().muted)
}

/// A Tab stop for a row that is pressed like a button, and whether its ring
/// shows. Enter and Space then press it.
pub fn stop(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> (FocusHandle, bool) {
    let held = window.use_keyed_state(id.into(), cx, |_, cx| cx.focus_handle().tab_stop(true));
    let handle = held.read(cx).clone();
    let ringed = ui::focus_visible(&handle, window);
    (handle, ringed)
}

/// Marks an element with the name captures and tests find it by.
pub fn named(name: impl Into<String>, child: impl IntoElement) -> Div {
    let name = name.into();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .debug_selector(move || name.clone())
        .child(child)
}

/// `.field-card`.
pub fn field_card(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(u(11.0))
        .px(u(16.0))
        .py(u(14.0))
        .border(u(1.0))
        .border_color(cx.theme().hair)
        .rounded(u(12.0))
}

pub fn head(content: impl Into<SharedString>) -> Div {
    text(13.0, content).medium()
}

/// A heading on the left and something on the right of it.
pub fn head_row(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(u(14.0))
        .child(left)
        .child(right)
}

/// A title over one line of help, taking the room that is left.
pub fn titled(title: Div, sub: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .gap(u(1.75))
        .child(title)
        .child(sub)
}

/// A label over a control, with help under it.
pub fn labeled(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    hint: Option<SharedString>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w(px(0.0))
        .gap(u(5.25))
        .child(Label::new(label.into()))
        .child(control)
        .when_some(hint, |d, hint| d.child(muted(11.5, hint, cx)))
}

/// Equal columns, `columns` to a row.
pub fn grid(columns: usize, cells: Vec<Div>) -> Div {
    spaced_grid(columns, 10.5, cells)
}

/// A grid with `gap` both ways.
pub fn spaced_grid(columns: usize, gap: f32, cells: Vec<Div>) -> Div {
    let mut out = div().flex().flex_col().gap(u(gap));
    let mut cells = cells.into_iter().peekable();
    while cells.peek().is_some() {
        let mut row = div().flex().gap(u(gap));
        for _ in 0..columns {
            let cell = cells.next().unwrap_or_else(div);
            row = row.child(cell.flex_1().flex_basis(px(0.0)).min_w(px(0.0)));
        }
        out = out.child(row);
    }
    out
}

/// The record's title bar.
pub fn detail_head(title: impl Into<SharedString>, sub: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(u(1.75))
        .px(u(21.0))
        .pt(u(14.0))
        .pr(u(49.0))
        .pb(u(12.25))
        .border_b(u(1.0))
        .border_color(t.hair)
        .child(text(17.0, title).medium().truncate())
        .child(muted(12.0, sub, cx).truncate())
}

/// The scrolling middle of a record.
pub fn detail_body(
    id: &'static str,
    scroll: &ScrollHandle,
    cards: Vec<AnyElement>,
    cx: &App,
) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .gap(u(12.25))
                .px(u(21.0))
                .pt(u(14.0))
                .pb(u(21.0))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .children(cards),
        )
        .child(scrollbar(scroll, false, cx))
}

pub fn footer(narrow: bool, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .gap(u(8.75))
        .px(u(if narrow { 16.0 } else { 21.0 }))
        .py(u(10.5))
        .border_t(u(1.0))
        .border_color(t.hair)
        .bg(t.panel)
        .when(narrow, |d| d.flex_wrap())
}

/// A spinner and what it is waiting for.
pub fn waiting(id: &'static str, content: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(u(7.0))
        .child(Spinner::new(id))
        .child(muted(12.0, content, cx))
}

/// The window is narrow enough for a split dialog to show one pane.
pub fn narrow(window: &Window, cx: &App) -> bool {
    window.viewport_size().width <= theme::zoomed(720.0, cx)
}
