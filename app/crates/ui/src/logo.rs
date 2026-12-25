//! The two-colour mark and the wordmark beside it.

use gpui::{
    App, Div, IntoElement, ParentElement, RenderOnce, Styled, Window, div, prelude::FluentBuilder,
};
use theme::{ActiveTheme, FontExt, hex, u};

use crate::assets::{BRACES, BRACES_BARE};
use crate::base::tracked;
use crate::icon::IconElement;

/// The brand's own colours, the same in both schemes.
const PLATE: u32 = 0x0d9488;
const AMBER: u32 = 0xfcd34d;

#[derive(IntoElement)]
pub struct Logo {
    size: f32,
    wordmark: bool,
    panel: bool,
    text: Option<f32>,
}

impl Logo {
    pub fn new(size: f32) -> Self {
        Self {
            size,
            wordmark: true,
            panel: false,
            text: None,
        }
    }

    pub fn wordmark(mut self, wordmark: bool) -> Self {
        self.wordmark = wordmark;
        self
    }

    /// The braces without their plate, for a dark panel.
    pub fn panel(mut self) -> Self {
        self.panel = true;
        self
    }

    /// The wordmark's size, when it does not follow the mark's.
    pub fn text(mut self, size: f32) -> Self {
        self.text = Some(size);
        self
    }
}

fn braces(path: &'static str, width: f32, height: f32) -> IconElement {
    let mut shape = crate::Icon::X.size(width);
    shape.path = path;
    shape.height = height;
    shape.color(hex(AMBER))
}

/// The mark's ground, with nothing on it.
pub fn plate(size: f32) -> Div {
    div()
        .flex_shrink_0()
        .size(u(size))
        .rounded(u(size * 24.0 / 104.0))
        .bg(hex(PLATE))
}

/// The left and right brace, each in its half of a [`plate`] of this size.
pub fn halves(size: f32) -> [Div; 2] {
    [0.0, size / 2.0].map(|left| {
        div()
            .absolute()
            .top_0()
            .left(u(left))
            .w(u(size / 2.0))
            .h(u(size))
            .overflow_hidden()
            .child(div().ml(u(-left)).child(braces(BRACES, size, size)))
    })
}

impl RenderOnce for Logo {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = self.size;
        let mark = if self.panel {
            let height = (size * 62.6 / 56.6).round();
            // The stroke art keeps its aspect inside the rounded height.
            braces(BRACES_BARE, size, height).into_any_element()
        } else {
            plate(size)
                .child(braces(BRACES, size, size))
                .into_any_element()
        };
        // The wordmark's size follows the mark's unless set.
        let text = self.text.unwrap_or((size * 4.7).round() / 10.0);
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u((size * 0.27).round()))
            .child(mark)
            .when(self.wordmark, |d| {
                d.child(
                    div()
                        .medium()
                        .text_size(u(text))
                        .line_height(u(text * theme::LINE_HEIGHT))
                        .text_color(cx.theme().text)
                        // The tracking after the last letter comes back off.
                        .mr(u(-0.18 * text))
                        .child(tracked("QUECTO", text, 0.18, cx)),
                )
            })
    }
}
