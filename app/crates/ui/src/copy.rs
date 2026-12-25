//! A button that copies and shows a tick.

use std::time::Instant;

use gpui::{App, ClipboardItem, ElementId, IntoElement, RenderOnce, SharedString, Window};
use theme::motion::COPIED;

use crate::{Icon, IconButton};

#[derive(IntoElement)]
pub struct CopyButton {
    id: ElementId,
    text: SharedString,
    label: SharedString,
}

impl CopyButton {
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            label: label.into(),
        }
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "copied".into()),
            cx,
            |_, _| None::<Instant>,
        );
        let copied = state.read(cx).is_some();
        let text = self.text;
        IconButton::new(
            self.id,
            if copied { Icon::Check } else { Icon::Copy },
            self.label,
        )
        .copied(copied)
        .no_tooltip()
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            let at = Instant::now();
            state.update(cx, |s, cx| {
                *s = Some(at);
                cx.notify();
            });
            let state = state.downgrade();
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(COPIED).await;
                    // A later copy keeps the tick for its own time.
                    let _ = state.update(cx, |s, cx| {
                        if *s == Some(at) {
                            *s = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
        })
    }
}
