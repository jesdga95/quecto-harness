//! Shows what the store asks to have shown: its toasts and its question.

use std::collections::HashMap;

use gpui::{App, Window};
use state::Store;
use state::notices::{Answered, ToastKind};

/// The store's toasts on screen, by the store's id.
#[derive(Default)]
pub(crate) struct Toasts(HashMap<u64, usize>);

impl Toasts {
    pub fn sync(&mut self, store: &Store, cx: &mut App) {
        let items = store.toasts.read(cx).items.clone();
        self.0.retain(|id, shown| {
            let held = items.iter().any(|t| t.id == *id);
            if !held {
                ui::dismiss_toast(cx, *shown);
            }
            held
        });
        for item in items {
            self.0.entry(item.id).or_insert_with(|| {
                let kind = match item.kind {
                    ToastKind::Error => ui::ToastKind::Error,
                    ToastKind::Warn => ui::ToastKind::Warn,
                    ToastKind::Connection => ui::ToastKind::Connection,
                    ToastKind::Info => ui::ToastKind::Info,
                    ToastKind::Ok => ui::ToastKind::Ok,
                };
                ui::toast(cx, kind, item.text.clone(), item.sticky)
            });
        }
    }
}

/// Asks the store's question once. `asked` holds while it is up.
pub(crate) fn confirm(store: &Store, asked: &mut bool, window: &mut Window, cx: &mut App) {
    let Some(request) = store.confirm.read(cx).current.clone() else {
        *asked = false;
        return;
    };
    if std::mem::replace(asked, true) {
        return;
    }
    let request = ui::ConfirmRequest {
        title: request.title.into(),
        body: (!request.body.is_empty()).then(|| request.body.into()),
        confirm_label: (!request.confirm_label.is_empty()).then(|| request.confirm_label.into()),
        safe: !request.destructive,
        alternate_label: request.alternate_label.map(Into::into),
    };
    let store = store.clone();
    ui::confirm(request, window, cx, move |choice, _, cx| {
        let answer = match choice {
            ui::Choice::Confirm => Answered::Confirm,
            ui::Choice::Alternate => Answered::Alternate,
            ui::Choice::Cancel => Answered::Cancel,
        };
        store.answer_confirm(answer, cx);
    });
}
