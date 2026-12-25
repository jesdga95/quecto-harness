//! The popover over text selected in a reply: quote it with a note, or copy it.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, Bounds, ClipboardItem, Context, Entity, KeyDownEvent, Pixels, Subscription,
    Window, anchored, deferred, div, point, px,
};
use theme::{ActiveTheme as _, FontExt as _, u, zoomed};
use ui::input::{InputEvent, LineState};
use ui::{Icon, IconButton, TextField, layer, surface};

use crate::view::TranscriptView;

const GAP: f32 = 8.0;
const EDGE: f32 = 8.0;
/// The popover's height while it offers Quote and Copy, in CSS px.
const HEIGHT: f32 = 40.0;

struct Picked {
    text: String,
    first: Bounds<Pixels>,
    last: Bounds<Pixels>,
}

pub struct State {
    picked: Option<Picked>,
    noting: bool,
    copied: bool,
    note: Entity<LineState>,
    _events: Subscription,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<TranscriptView>) -> State {
        let note = ui::input::line_state("Add a note (optional)", window, cx);
        let events = cx.subscribe_in(&note, window, |v, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                v.add_quote(window, cx);
            }
        });
        State {
            picked: None,
            noting: false,
            copied: false,
            note,
            _events: events,
        }
    }
}

impl TranscriptView {
    /// Opens the popover for the selection as it now stands, or closes it.
    pub(crate) fn quote_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quote.noting {
            return;
        }
        let found = text::selection_anchor(window, cx)
            .filter(|s| s.replies == 1 && !s.text.trim().is_empty())
            .map(|s| Picked {
                text: s.text.trim().to_owned(),
                first: s.first,
                last: s.last,
            });
        if found.is_some() || self.quote.picked.is_some() {
            self.quote.copied = false;
            self.quote.picked = found;
            cx.notify();
        }
    }

    fn quote_close(&mut self, cx: &mut Context<Self>) {
        self.quote.picked = None;
        self.quote.noting = false;
        cx.notify();
    }

    fn start_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quote.noting = true;
        // The field has the keyboard now, and the passage is shown above it.
        text::clear_selection(window, cx);
        self.quote.note.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn add_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = &self.quote.picked else {
            return;
        };
        let text = picked.text.clone();
        let note = self.quote.note.read(cx).value().to_string();
        self.store.quotes.update(cx, |q, cx| {
            q.add(&text, &note);
            cx.notify();
        });
        text::clear_selection(window, cx);
        self.quote_close(cx);
    }

    fn copy_quote(&mut self, cx: &mut Context<Self>) {
        let Some(picked) = &self.quote.picked else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(picked.text.clone()));
        self.quote.copied = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |v, cx| {
                v.quote.copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Q quotes and Escape lets the selection go.
    pub(crate) fn quote_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let stroke = &event.keystroke;
        if self.quote.picked.is_none() || stroke.modifiers.modified() {
            return false;
        }
        match stroke.key.as_str() {
            "escape" => {
                text::clear_selection(window, cx);
                self.quote_close(cx);
                true
            }
            // Typing in a field keeps its letters.
            "q" if !self.quote.noting && self.focus.is_focused(window) => {
                self.start_note(window, cx);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn quote_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The selection moves with the scroll and can be dropped by a click.
        if self.quote.picked.is_some() && !self.quote.noting {
            match text::selection_anchor(window, cx) {
                Some(now) => {
                    let picked = self.quote.picked.as_mut()?;
                    (picked.first, picked.last) = (now.first, now.last);
                }
                None => {
                    self.quote.picked = None;
                }
            }
        }
        let picked = self.quote.picked.as_ref()?;
        let (first, last) = (picked.first, picked.last);
        let quoted = picked.text.replace('\n', " ");
        let gap = zoomed(GAP, cx);
        let above = first.top() - zoomed(HEIGHT, cx) - gap >= zoomed(EDGE, cx);
        let (at, anchor) = if above {
            (
                point(first.center().x, first.top() - gap),
                Anchor::BottomCenter,
            )
        } else {
            (
                point(last.center().x, last.bottom() + gap),
                Anchor::TopCenter,
            )
        };

        let t = cx.theme();
        let (mode, hover, hair, ink_2, muted) = (t.mode, t.surface_2, t.hair, t.text_2, t.muted);
        let button = |id: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(u(6.0))
                .h(u(30.0))
                .px(u(10.0))
                .rounded(u(8.0))
                .text_size(u(13.0))
                .line_height(u(19.5))
                .cursor_pointer()
                .hover(|s| s.bg(hover))
        };
        let card = if self.quote.noting {
            let room = window.viewport_size().width - zoomed(16.0, cx);
            surface(cx)
                .w(zoomed(360.0, cx).min(room))
                .px(u(14.0))
                .py(u(12.0))
                .gap(u(8.0))
                .child(
                    div()
                        .border_l(u(2.0))
                        .border_color(muted)
                        .pl(u(10.0))
                        .text_size(u(13.0))
                        .line_height(u(18.2))
                        .text_color(ink_2)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(quoted),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(TextField::new(&self.quote.note).bare().leading(24.0)),
                        )
                        .child(
                            div().debug_selector(|| "quote.add".into()).child(
                                IconButton::new("quote-add", Icon::ArrowRight, "Add quote")
                                    .size(26.0)
                                    .on_click(
                                        cx.listener(|v, _, window, cx| v.add_quote(window, cx)),
                                    ),
                            ),
                        ),
                )
        } else {
            let copied = self.quote.copied;
            surface(cx)
                .flex_row()
                .items_center()
                .p(u(4.0))
                .rounded(u(12.0))
                .child(
                    button("quote-start")
                        .debug_selector(|| "quote.reply".into())
                        .on_click(cx.listener(|v, _, window, cx| v.start_note(window, cx)))
                        .child(Icon::Quotes.size(14.0).color(mode))
                        .child("Quote")
                        .child(
                            div()
                                .mono(cx)
                                .px(u(4.0))
                                .rounded(u(4.0))
                                .border(u(1.0))
                                .border_color(hair)
                                .text_size(u(10.5))
                                .line_height(u(15.75))
                                .text_color(muted)
                                .child("Q"),
                        ),
                )
                .child(div().w(u(1.0)).h(u(16.0)).mx(u(2.0)).bg(hair))
                .child(
                    button("quote-copy")
                        .on_click(cx.listener(|v, _, _, cx| v.copy_quote(cx)))
                        .child(if copied { Icon::Check } else { Icon::Copy }.size(14.0))
                        .child(if copied { "Copied" } else { "Copy" }),
                )
        };
        Some(
            deferred(
                anchored()
                    .position(at)
                    .anchor(anchor)
                    .snap_to_window_with_margin(zoomed(EDGE, cx))
                    .child(
                        div()
                            .debug_selector(|| "transcript.quote".into())
                            .occlude()
                            // The press must not reach the text behind it.
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                                if v.quote.noting {
                                    v.quote_close(cx);
                                }
                            }))
                            .child(card),
                    ),
            )
            .with_priority(layer::POPOVER)
            .into_any_element(),
        )
    }
}
