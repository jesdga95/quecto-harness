//! The tooltip that stands for the browser's `title` attribute.

use gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div,
};
use theme::{ActiveTheme, FontExt, u};

pub struct Tooltip {
    text: SharedString,
}

impl Tooltip {
    /// A builder for `.tooltip(..)`. GPUI sets the delay and the position.
    pub fn text(
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text = text.into();
        move |_, cx| cx.new(|_| Tooltip { text: text.clone() }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        // The offset keeps the box clear of the pointer.
        div().pt(u(12.0)).child(
            div()
                .max_w(u(380.0))
                .px(u(8.0))
                .py(u(4.0))
                .rounded(u(6.0))
                .border(u(1.0))
                .border_color(t.border)
                .bg(t.surface)
                .shadow(t.box_shadow(t.shadow_toast))
                .sans()
                .text_size(u(12.0))
                .line_height(u(18.0))
                .text_color(t.text)
                .child(self.text.clone()),
        )
    }
}
