//! Pills, exit codes, field labels, group headings and key hints.

use gpui::{
    App, Div, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::{ActiveTheme, FontExt, u};

use crate::base::tracked;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Crit,
    Mute,
}

fn tones(tone: Tone, cx: &App) -> (gpui::Hsla, gpui::Hsla) {
    let t = cx.theme();
    match tone {
        Tone::Ok => (t.ok_bg, t.ok),
        Tone::Warn => (t.warn_bg, t.warn),
        Tone::Crit => (t.crit_bg, t.crit),
        Tone::Mute => (t.surface_2, t.muted),
    }
}

#[derive(IntoElement)]
pub struct Pill {
    tone: Tone,
    text: SharedString,
}

impl Pill {
    pub fn new(tone: Tone, text: impl Into<SharedString>) -> Self {
        Self {
            tone,
            text: text.into(),
        }
    }
}

impl RenderOnce for Pill {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (bg, fg) = tones(self.tone, cx);
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(5.0))
            .px(u(9.0))
            .py(u(2.0))
            .rounded_full()
            .bg(bg)
            .text_color(fg)
            .medium()
            .text_size(u(11.5))
            .line_height(u(17.25))
            .whitespace_nowrap()
            .child(self.text)
    }
}

/// One key of a shortcut.
pub fn key_cap(label: &'static str, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(u(20.0))
        .h(u(19.0))
        .px(u(5.0))
        .rounded(u(5.0))
        .border(u(1.0))
        .border_b(u(1.5))
        .border_color(t.hair)
        .bg(t.wash_4)
        .medium()
        .text_size(u(10.5))
        .line_height(u(10.5))
        .text_color(t.text_2)
        .child(label)
}

/// An exit code on its tint.
#[derive(IntoElement)]
pub struct CodeBadge {
    ok: bool,
    text: SharedString,
}

impl CodeBadge {
    pub fn new(ok: bool, text: impl Into<SharedString>) -> Self {
        Self {
            ok,
            text: text.into(),
        }
    }
}

impl RenderOnce for CodeBadge {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (bg, fg) = tones(if self.ok { Tone::Ok } else { Tone::Crit }, cx);
        div()
            .flex_shrink_0()
            .px(u(6.0))
            .py(u(1.0))
            .rounded_full()
            .bg(bg)
            .text_color(fg)
            .mono(cx)
            .text_size(u(12.0))
            .line_height(u(18.0))
            .child(self.text)
    }
}

/// The small tracked capitals over a field or a group. Write `text` in
/// sentence case; the capitals are the style's.
#[derive(IntoElement)]
pub struct Label {
    text: SharedString,
    popover: bool,
}

impl Label {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            popover: false,
        }
    }

    /// A heading inside a popover, with its padding.
    pub fn popover_head(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            popover: true,
        }
    }
}

impl RenderOnce for Label {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = if self.popover { 10.5 } else { 11.0 };
        div()
            .flex_shrink_0()
            .medium()
            .text_size(u(size))
            .line_height(u(size * theme::LINE_HEIGHT))
            .text_color(cx.theme().muted)
            .when(self.popover, |d| d.pt(u(7.0)).px(u(9.0)).pb(u(3.0)))
            .child(tracked(self.text.to_uppercase(), size, 0.08, cx))
    }
}
