//! Transient messages at the bottom right. A state that persists, such as a
//! lost connection, stays until it clears.

use gpui::{
    App, Global, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px,
};
use theme::{ActiveTheme, motion, u, zoomed};

use crate::Icon;
use crate::floating::layer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Error,
    Warn,
    Connection,
    Info,
    Ok,
}

#[derive(Clone)]
pub struct Toast {
    pub id: usize,
    pub kind: ToastKind,
    pub text: SharedString,
}

#[derive(Default)]
struct Toasts {
    items: Vec<Toast>,
    next: usize,
}

impl Global for Toasts {}

/// Shows a message. One already on screen with the same text and kind is not
/// repeated. A sticky one stays until dismissed.
pub fn toast(cx: &mut App, kind: ToastKind, text: impl Into<SharedString>, sticky: bool) -> usize {
    let text: SharedString = text.into().trim().to_string().into();
    let toasts = cx.default_global::<Toasts>();
    if let Some(same) = toasts
        .items
        .iter()
        .find(|t| t.kind == kind && t.text == text)
    {
        return same.id;
    }
    toasts.next += 1;
    let id = toasts.next;
    toasts.items.push(Toast { id, kind, text });
    cx.refresh_windows();
    if !sticky {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(motion::TOAST).await;
            cx.update(|cx| dismiss_toast(cx, id));
        })
        .detach();
    }
    id
}

pub fn dismiss_toast(cx: &mut App, id: usize) {
    cx.default_global::<Toasts>().items.retain(|t| t.id != id);
    cx.refresh_windows();
}

/// Drops the warnings about a lost connection once it is back.
pub fn dismiss_connection_toasts(cx: &mut App) {
    cx.default_global::<Toasts>()
        .items
        .retain(|t| t.kind != ToastKind::Connection);
    cx.refresh_windows();
}

pub fn toasts(cx: &mut App) -> &[Toast] {
    &cx.default_global::<Toasts>().items
}

/// One toast's box.
#[derive(IntoElement)]
pub struct ToastCard {
    toast: Toast,
}

impl ToastCard {
    pub fn new(toast: Toast) -> Self {
        Self { toast }
    }
}

impl RenderOnce for ToastCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let Toast { id, kind, text } = self.toast;
        let (icon, color) = match kind {
            ToastKind::Connection => (Icon::WifiSlash, t.warn),
            ToastKind::Ok => (Icon::CheckCircle, t.ok),
            ToastKind::Info => (Icon::Info, t.muted),
            ToastKind::Warn => (Icon::Warning, t.warn),
            ToastKind::Error => (Icon::Warning, t.crit),
        };
        let (muted, ink) = (t.muted, t.text);
        div()
            .id(("toast", id))
            .flex()
            .items_start()
            .gap(u(9.0))
            .px(u(12.0))
            .py(u(11.0))
            .rounded(u(12.0))
            .border(u(1.0))
            .border_color(t.hair)
            .bg(t.surface)
            .shadow(t.box_shadow(t.shadow_toast))
            .text_size(u(13.0))
            .line_height(u(18.85))
            .text_color(ink)
            .occlude()
            .child(div().mt(u(1.0)).child(icon.size(16.0).color(color)))
            .child(div().flex_1().min_w(px(0.0)).child(text))
            .child(
                div()
                    .id("dismiss")
                    .flex_shrink_0()
                    .cursor_pointer()
                    .text_color(muted)
                    .hover(move |s| s.text_color(ink))
                    .aria_label("Dismiss")
                    .child(Icon::X.size(14.0))
                    .on_click(move |_, _, cx| dismiss_toast(cx, id)),
            )
    }
}

#[derive(IntoElement)]
pub(crate) struct ToastHost;

impl RenderOnce for ToastHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let items = toasts(cx).to_vec();
        if items.is_empty() {
            return div().into_any_element();
        }
        let view = window.viewport_size();
        let inset = zoomed(17.5, cx);
        deferred(
            anchored()
                .position(point(view.width - inset, view.height - inset))
                .anchor(gpui::Anchor::BottomRight)
                .child(div().flex().flex_col().gap(u(7.0)).w(u(380.0)).children(
                    items.into_iter().enumerate().map(|(i, toast)| {
                        div()
                            .debug_selector(move || format!("toast.item:{i}"))
                            .child(ToastCard::new(toast))
                    }),
                )),
        )
        .with_priority(layer::TOAST)
        .into_any_element()
    }
}
