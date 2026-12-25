//! The questions a dialog asks before it drops or deletes something.

use gpui::{Context, SharedString, Window};
use state::notices::full_auto_question;
use ui::{Choice, ConfirmRequest};

/// Asks, and runs `then` only when the answer is to go ahead.
pub fn ask<T: 'static>(
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    label: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, &mut Window, &mut Context<T>) + 'static,
) {
    let request = ConfirmRequest {
        title: title.into(),
        body: Some(body.into()),
        confirm_label: Some(label.into()),
        ..Default::default()
    };
    let this = cx.weak_entity();
    ui::confirm(request, window, cx, move |choice, window, cx| {
        if choice == Choice::Confirm {
            let _ = this.update(cx, |owner, cx| then(owner, window, cx));
        }
    });
}

/// The warning shown when full auto is picked, `scope` saying how long it lasts.
pub fn ask_full_auto<T: 'static>(
    scope: &str,
    window: &mut Window,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, &mut Window, &mut Context<T>) + 'static,
) {
    let question = full_auto_question(scope);
    ask(
        question.title,
        question.body,
        question.confirm_label,
        window,
        cx,
        then,
    );
}
