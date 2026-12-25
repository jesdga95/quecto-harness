//! A thin scrollbar in the muted colour over a transparent track.

use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    ScrollHandle, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use theme::{ActiveTheme, zoomed};

/// The thumb for a scroll handle, laid over its parent, which is relative.
pub fn scrollbar<H: ScrollbarHandle + Clone>(handle: &H, horizontal: bool, cx: &App) -> Scrollbar {
    let color = cx.theme().muted;
    let (width, radius, inset) = (zoomed(6.0, cx), zoomed(3.0, cx), zoomed(2.0, cx));
    let bar = if horizontal {
        Scrollbar::horizontal(handle)
    } else {
        Scrollbar::vertical(handle)
    };
    bar.mode(ScrollbarMode::Scrolling).styles(|styles| {
        let thumb = |t: gpui_base::ScrollbarThumbStyle| {
            t.bg(color).width(width).radius(radius).inset(inset)
        };
        styles
            .track(|t| {
                t.bg(gpui::transparent_black())
                    .border_color(gpui::transparent_black())
            })
            .thumb(thumb)
            .thumb_hover(thumb)
            .thumb_active(thumb)
    })
}

/// A vertically scrolling block with the thin scrollbar. It fills the height
/// its parent gives it.
#[derive(IntoElement)]
pub struct Scroll {
    id: ElementId,
    handle: Option<ScrollHandle>,
    children: Vec<AnyElement>,
}

impl Scroll {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            handle: None,
            children: Vec::new(),
        }
    }

    /// For an owner that reads or sets the position.
    pub fn handle(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }
}

impl ParentElement for Scroll {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Scroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = self.handle.unwrap_or_else(|| {
            window
                .use_keyed_state(
                    ElementId::NamedChild(self.id.clone().into(), "scroll".into()),
                    cx,
                    |_, _| ScrollHandle::new(),
                )
                .read(cx)
                .clone()
        });
        let bar = scrollbar(&handle, false, cx);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.0))
            .child(
                div()
                    .id(self.id)
                    .flex()
                    .flex_col()
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .children(self.children),
            )
            .child(bar)
    }
}
