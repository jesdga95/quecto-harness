//! One question at a time, asked from code.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Global, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use theme::{ActiveTheme, FontExt, u};

use crate::button::{Button, Variant};
use crate::dialog::{card, scope, scrim};
use crate::floating::layer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Confirm,
    /// The second way to go ahead.
    Alternate,
    Cancel,
}

#[derive(Clone, Default)]
pub struct ConfirmRequest {
    pub title: SharedString,
    pub body: Option<SharedString>,
    /// "Confirm" when empty.
    pub confirm_label: Option<SharedString>,
    /// Drawn as danger unless this is set.
    pub safe: bool,
    pub alternate_label: Option<SharedString>,
}

type Answer = Box<dyn FnOnce(Choice, &mut Window, &mut App)>;

#[derive(Default)]
struct Pending {
    current: Option<(usize, ConfirmRequest, Answer)>,
    asked: usize,
}

impl Global for Pending {}

/// Asks. A second question replaces the first, which answers cancel.
pub fn confirm(
    request: ConfirmRequest,
    window: &mut Window,
    cx: &mut App,
    answer: impl FnOnce(Choice, &mut Window, &mut App) + 'static,
) {
    let pending = cx.default_global::<Pending>();
    pending.asked += 1;
    let id = pending.asked;
    let old = pending.current.replace((id, request, Box::new(answer)));
    if let Some((_, _, old)) = old {
        old(Choice::Cancel, window, cx);
    }
    window.refresh();
}

pub fn answer(choice: Choice, window: &mut Window, cx: &mut App) {
    if let Some((_, _, f)) = cx.default_global::<Pending>().current.take() {
        f(choice, window, cx);
        window.refresh();
    }
}

#[derive(IntoElement)]
pub(crate) struct ConfirmHost;

type Cancel = Rc<dyn Fn(&mut Window, &mut App)>;

impl RenderOnce for ConfirmHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some((id, request)) = cx
            .default_global::<Pending>()
            .current
            .as_ref()
            .map(|(id, request, _)| (*id, request.clone()))
        else {
            return div().into_any_element();
        };
        let cancel: Cancel = Rc::new(|w, cx| answer(Choice::Cancel, w, cx));
        let element_id = gpui::ElementId::named_usize("confirm", id);
        let (focus, handle) = scope(&element_id, cancel.clone(), window, cx);
        // The action is focused, so Enter answers and Escape cancels.
        let go = gpui::ElementId::named_usize("confirm-go", id);
        let go_focus = crate::base::focus_for(&go, window, cx);
        let first = window.use_keyed_state(
            gpui::ElementId::named_usize("confirm-focus", id),
            cx,
            |_, _| true,
        );
        if *first.read(cx) {
            first.update(cx, |v, _| *v = false);
            window.focus(&go_focus, cx);
        }
        let t = cx.theme();
        let body_ink = t.text_2;
        let choose = |choice| {
            move |_: &gpui::ClickEvent, w: &mut Window, cx: &mut App| answer(choice, w, cx)
        };
        let named = |name: &'static str, button: Button| {
            div().debug_selector(move || name.into()).child(button)
        };
        let buttons = div()
            .flex()
            .justify_end()
            .gap(u(7.0))
            .mt(u(17.5))
            .child(named(
                "confirm.cancel",
                Button::new("confirm-cancel")
                    .label("Cancel")
                    .on_click(choose(Choice::Cancel)),
            ))
            .when_some(request.alternate_label, |d, label| {
                d.child(named(
                    "confirm.alternate",
                    Button::new("confirm-alternate")
                        .label(label)
                        .on_click(choose(Choice::Alternate)),
                ))
            })
            .child(named(
                "confirm.confirm",
                Button::new(go)
                    .variant(if request.safe {
                        Variant::Primary
                    } else {
                        Variant::Danger
                    })
                    .label(request.confirm_label.unwrap_or("Confirm".into()))
                    .edged()
                    .on_click(choose(Choice::Confirm)),
            ));
        let card = card(cx)
            .debug_selector(|| "dialog.root".into())
            .id(element_id)
            .role(gpui::Role::AlertDialog)
            .aria_label(request.title.clone())
            .w_full()
            .max_w(u(400.0))
            .p(u(17.5))
            .text_color(cx.theme().text)
            .child(
                div()
                    .medium()
                    .text_size(u(15.0))
                    .line_height(u(22.5))
                    .child(request.title),
            )
            .when_some(request.body, |d, body| {
                d.child(
                    div()
                        .mt(u(5.25))
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .text_color(body_ink)
                        .child(body),
                )
            })
            .child(buttons);
        let element: AnyElement = scrim(card, &focus, handle, cancel, layer::CONFIRM, window, cx);
        element
    }
}
