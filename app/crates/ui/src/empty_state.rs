//! What a section says when it holds nothing.

use gpui::{
    AnyElement, App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::{ActiveTheme, FontExt, u};

use crate::Icon;

#[derive(IntoElement)]
pub struct EmptyState {
    icon: Icon,
    title: SharedString,
    text: SharedString,
    compact: bool,
    children: Vec<AnyElement>,
}

impl EmptyState {
    pub fn new(icon: Icon, title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            icon,
            title: title.into(),
            text: text.into(),
            compact: false,
            children: Vec::new(),
        }
    }

    /// Inside a card, with less room around it.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

impl ParentElement for EmptyState {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let (fill, muted) = (t.surface_2, t.muted);
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(u(6.0))
            .text_center()
            .map(|d| {
                if self.compact {
                    d.pt(u(18.0)).px(u(20.0)).pb(u(14.0))
                } else {
                    d.flex_1().pt(u(32.0)).px(u(40.0)).pb(u(64.0))
                }
            })
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .size(u(44.0))
                    .mb(u(8.0))
                    .rounded(u(12.0))
                    .bg(fill)
                    .child(self.icon.size(21.0).color(muted)),
            )
            .child(
                div()
                    .medium()
                    .text_size(u(14.0))
                    .line_height(u(21.0))
                    .child(self.title),
            )
            .child(
                div()
                    .max_w(u(300.0))
                    .text_size(u(12.5))
                    .line_height(u(19.375))
                    .text_color(muted)
                    .child(self.text),
            )
            .children(self.children)
    }
}
