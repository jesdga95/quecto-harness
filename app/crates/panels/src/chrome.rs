//! What the three sections share: the path row, list rows, their marks and the
//! small buttons over a chosen row.

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, Hsla, SharedString, Stateful, div};
use theme::{ActiveTheme as _, u};
use ui::{Icon, Mark, MarkKind};
pub(crate) use ui::{section, text};

/// The path row under the header. `lit` draws the label in the text colour.
pub(crate) fn path_row(label: impl Into<SharedString>, lit: bool, cx: &App) -> Div {
    let t = cx.theme();
    ui::path_row(cx).child(
        text(12.5)
            .flex_1()
            .min_w_0()
            .text_color(if lit { t.text } else { t.muted })
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(label.into()),
    )
}

/// A button over the chosen row: an icon and a word.
pub(crate) fn action(
    id: impl Into<ElementId>,
    icon: Icon,
    label: &'static str,
    danger: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = cx.theme();
    let (bg, fg) = if danger {
        (t.crit_bg, t.crit)
    } else {
        (t.surface_2, t.text)
    };
    text(12.0)
        .id(id.into())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(u(6.0))
        .h(u(26.0))
        .px(u(9.0))
        .rounded(u(7.0))
        .text_color(t.text_2)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(bg).text_color(fg))
        .child(icon.size(13.0))
        .child(label)
}

/// The list of runs or commands over the chosen one.
pub(crate) fn list_box(id: &'static str, rows: Vec<AnyElement>, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(u(3.0))
        .max_h(u(180.0))
        .overflow_y_scroll()
        .p(u(6.0))
        .border_b(u(1.0))
        .border_color(cx.theme().hair)
        .children(rows)
}

/// One run or command: its mark, a title over a note, and its state.
pub(crate) fn row(
    name: String,
    on: bool,
    mark: AnyElement,
    title: Div,
    sub: SharedString,
    side: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let t = cx.theme();
    let fill = t.surface_2;
    div()
        .id(SharedString::from(name.clone()))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(u(10.0))
        .min_h(u(40.0))
        .py(u(5.0))
        .pl(u(10.0))
        .pr(u(6.0))
        .rounded(u(8.0))
        .cursor_pointer()
        .when(on, |d| d.bg(fill))
        .hover(move |s| s.bg(fill))
        .child(mark)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(u(1.0))
                .debug_selector(move || name.clone())
                .child(title.whitespace_nowrap().overflow_hidden().text_ellipsis())
                .child(
                    text(11.5)
                        .text_color(t.muted)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(sub),
                ),
        )
        .children(side.map(|side| {
            text(11.5)
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(u(6.0))
                .text_color(t.muted)
                .child(side)
        }))
}

/// How a run or command stands, as the mark in its row.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stand {
    Rest,
    Working,
    Waiting,
    Background,
    Ok,
    Crit,
    Stopped,
}

pub(crate) fn mark(stand: Stand, cx: &App) -> AnyElement {
    let t = cx.theme();
    let still = |fill: Option<Hsla>, edge: Option<Hsla>| {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(u(12.0))
            .child(
                div()
                    .size(u(7.0))
                    .rounded(u(1.5))
                    .when_some(fill, |d, c| d.bg(c))
                    .when_some(edge, |d, c| d.border(u(1.5)).border_color(c)),
            )
            .into_any_element()
    };
    match stand {
        Stand::Rest => still(Some(t.border_2), None),
        Stand::Ok => still(Some(t.ok), None),
        Stand::Crit => still(Some(t.crit), None),
        Stand::Stopped => still(None, Some(t.border_2)),
        Stand::Working => Mark::new(MarkKind::Working).into_any_element(),
        Stand::Waiting => Mark::new(MarkKind::NeedsYou).into_any_element(),
        Stand::Background => Mark::new(MarkKind::Background).into_any_element(),
    }
}

/// The strip over what the chosen row holds: facts left, actions right.
pub(crate) fn detail_head(cx: &App) -> Div {
    text(11.5)
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(u(6.0))
        .min_h(u(36.0))
        .py(u(4.0))
        .pl(u(16.0))
        .pr(u(8.0))
        .text_color(cx.theme().muted)
        .whitespace_nowrap()
}

pub(crate) fn detail_meta() -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(u(10.0))
        .overflow_hidden()
}

/// A section that holds nothing.
pub(crate) fn empty(
    label: &'static str,
    icon: Icon,
    title: &'static str,
    note: &'static str,
    cx: &App,
) -> Div {
    section(cx)
        .child(path_row(label, false, cx))
        .child(ui::EmptyState::new(icon, title, note))
}
