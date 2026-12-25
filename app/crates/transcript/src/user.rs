//! A message that was sent: its bubble, the line under it and the box that
//! rewrites it.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, SharedString, Subscription, TextRun, Window, div, px};
use state::client::{Attached, UserItem};
use state::quote::{Quote, split_quotes};
use text::{Prose, Variant};
use theme::{ActiveTheme as _, FontExt as _, u, zoomed};
use ui::input::{AreaState, InputEvent};
use ui::{Button, CopyButton, Icon, IconButton, TextField, Tooltip, composer_surface};

use crate::document::text_id;
use crate::quote_text::QuoteText;
use crate::view::{MAX_WIDTH, SIDE, TranscriptView, order};
use crate::{rows, time};

/// The message being rewritten.
pub struct Editing {
    pub id: String,
    seq: i64,
    files: Vec<Attached>,
    draft: Entity<AreaState>,
    _events: Subscription,
}

/// The bubble's share of the column.
const BUBBLE: f32 = 0.8;
const PAD: f32 = 14.0;

impl TranscriptView {
    /// The quotes a message opens with, then its own words.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn message(
        &mut self,
        id: &str,
        slot: &str,
        i: usize,
        text: &str,
        ink: gpui::Hsla,
        width: Option<f32>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (quotes, body) = split_quotes(text);
        let body = (!body.is_empty()).then(|| {
            let row = text_id(id);
            let state = self.prose(
                format!("{slot}:{id}").into(),
                &body,
                false,
                order(i, 2),
                |s| {
                    s.set_id(row);
                    s.set_plain();
                    s.set_variant(Variant::Message);
                },
                cx,
            );
            Prose::new(&state).on_action(self.on_action())
        });
        div()
            .flex()
            .flex_col()
            .text_color(ink)
            .text_size(u(14.0))
            .line_height(u(21.0))
            .map(|d| match width {
                Some(w) => d.w(px(w)),
                None => d.w_full(),
            })
            .when(!quotes.is_empty(), |d| {
                d.child(quote_blocks(id, &quotes, cx).when(body.is_some(), |d| d.mb(u(8.0))))
            })
            .children(body)
            .into_any_element()
    }

    /// The width that fits a message's words, up to `max` window px.
    fn fitted(&self, text: &str, max: f32, cx: &mut Context<Self>) -> f32 {
        let (quotes, body) = split_quotes(text);
        let theme = cx.theme();
        let params = text::Params {
            width: max,
            zoom: theme.zoom(),
            mono: theme.mono(),
            variant: Variant::Message,
        };
        // Text that has to wrap takes the whole width.
        let unwrapped = text::Params {
            width: f32::MAX / 4.0,
            ..params
        };
        let mut width = text::prepare_plain(cx.text_system(), &body, true, unwrapped).text_width();
        let font = gpui::font(theme::SANS);
        let size = zoomed(12.5, cx);
        for line in quotes
            .iter()
            .flat_map(|q| q.text.lines().chain(q.note.lines()))
        {
            let run = TextRun {
                len: line.len(),
                font: font.clone(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = cx.text_system().clone();
            let shaped = gpui::WindowTextSystem::new(shaped).shape_line(
                line.to_owned().into(),
                size,
                &[run],
                None,
            );
            width = width.max(f32::from(shaped.width) + f32::from(zoomed(22.0, cx)));
        }
        // The slack keeps the last word from wrapping on rounding.
        (width + 0.05).ceil().min(max)
    }

    pub(crate) fn user(
        &mut self,
        i: usize,
        user: &UserItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = user.id.clone();
        if self.editing.as_ref().is_some_and(|e| e.id == id) {
            return self.edit_box(window, cx);
        }
        let zoom = cx.theme().zoom();
        let view = f32::from(self.list.viewport().size.width);
        let column = view.min(MAX_WIDTH * zoom) - 2.0 * SIDE * zoom;
        let max = (column * BUBBLE - 2.0 * PAD * zoom).max(40.0);
        let tiles = (!user.files.is_empty()).then(|| self.tiles(Some(&id), &user.files, cx));
        let mut width = self.fitted(&user.text, max, cx);
        if !user.files.is_empty() {
            let each = user.files.len() as f32;
            width = width.max(((each * 120.0 - 8.0) * zoom).min(max));
        }
        let ink = cx.theme().text;
        let body = (!user.text.is_empty())
            .then(|| self.message(&id, "user", i, &user.text, ink, Some(width), window, cx));
        let can = self.store.session.read(cx).can_resend(&id);
        let t = cx.theme();
        let (bubble, muted) = (t.mode_bg, t.muted);
        let has_tiles = tiles.is_some();
        let selector = format!("transcript.item:{id}");

        let footer = {
            let small = |text: String| {
                div()
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(muted)
                    .child(text)
            };
            let edit_selector = format!("transcript.edit:{id}");
            let resend_selector = format!("transcript.resend:{id}");
            let copy_selector = format!("transcript.copy:{id}");
            let edit_id = id.clone();
            let (seq, files, text) = (user.seq, user.files.clone(), user.text.clone());
            let store = self.store.clone();
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(u(3.5))
                .when(user.edited, |d| d.child(small("Edited".into()).mr(u(3.5))))
                .when_some(user.at, |d, at| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("at:{id}")))
                            .tooltip(Tooltip::text(time::full_stamp(at)))
                            .mono(cx)
                            .text_size(u(12.0))
                            .line_height(u(18.0))
                            .text_color(muted)
                            .mr(u(4.0))
                            .child(time::time_of(at)),
                    )
                })
                .when(!user.text.is_empty() && user.from.is_empty(), |d| {
                    d.child(div().debug_selector(move || copy_selector.clone()).child(
                        CopyButton::new(
                            SharedString::from(format!("copy:{id}")),
                            user.text.clone(),
                            "Copy message",
                        ),
                    ))
                })
                .when(can, |d| {
                    d.child(
                        div().debug_selector(move || edit_selector.clone()).child(
                            IconButton::new(
                                SharedString::from(format!("edit:{edit_id}")),
                                Icon::PencilSimple,
                                "Edit message",
                            )
                            .on_click(cx.listener(
                                move |v, _, window, cx| {
                                    v.edit(edit_id.clone(), seq, files.clone(), &text, window, cx);
                                },
                            )),
                        ),
                    )
                    .child(
                        div().debug_selector(move || resend_selector.clone()).child(
                            IconButton::new(
                                SharedString::from(format!("resend:{id}")),
                                Icon::ArrowClockwise,
                                "Send again",
                            )
                            .on_click(move |_, _, cx| store.resend(seq, None, cx)),
                        ),
                    )
                })
        };

        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(u(3.5))
            .mt(u(14.0))
            .when(!user.from.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(6.0))
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(muted)
                        .child(Icon::Robot.size(13.0))
                        .child(user.from.clone()),
                )
            })
            .child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .flex_col()
                    .rounded(u(16.0))
                    .bg(bubble)
                    .map(|d| {
                        if has_tiles {
                            d.p(u(8.0))
                        } else {
                            d.px(u(PAD)).py(u(10.0))
                        }
                    })
                    .children(tiles.map(|tiles| div().w(px(width)).child(tiles)))
                    .children(body.map(|body| {
                        div()
                            .when(has_tiles, |d| d.px(u(6.0)).pt(u(10.0)).pb(u(4.0)))
                            .child(body)
                    })),
            )
            .child(footer)
            .into_any_element()
    }

    fn edit(
        &mut self,
        id: String,
        seq: i64,
        files: Vec<Attached>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = ui::input::area_state("", 1, 12, window, cx);
        draft.update(cx, |state, cx| {
            state.set_submit_on_enter(true, cx);
            state.set_value(text.to_owned(), window, cx);
            state.set_selected_range(text.len()..text.len(), cx);
            state.focus(window, cx);
        });
        let events = cx.subscribe_in(
            &draft,
            window,
            |v, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => v.send_edit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        self.editing = Some(Editing {
            id,
            seq,
            files,
            draft,
            _events: events,
        });
        self.changed(cx);
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.changed(cx);
    }

    /// Whether the draft can replace the message now.
    fn sendable(&self, cx: &gpui::App) -> Option<(i64, String)> {
        let editing = self.editing.as_ref()?;
        let text = editing.draft.read(cx).value().trim().to_owned();
        let can = self.store.session.read(cx).can_resend(&editing.id);
        (can && (!text.is_empty() || !editing.files.is_empty())).then_some((editing.seq, text))
    }

    fn send_edit(&mut self, cx: &mut Context<Self>) {
        if let Some((seq, text)) = self.sendable(cx) {
            self.store.resend(seq, Some(text), cx);
            self.cancel_edit(cx);
        }
    }

    fn edit_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(editing) = self.editing.as_ref() else {
            return div().into_any_element();
        };
        let (draft, files) = (editing.draft.clone(), editing.files.clone());
        let focused = gpui::Focusable::focus_handle(draft.read(cx), cx).is_focused(window);
        let sendable = self.sendable(cx).is_some();
        let selector = format!("transcript.item:{}", editing.id);
        let tiles = (!files.is_empty()).then(|| self.tiles(None, &files, cx));
        let muted = cx.theme().muted;
        composer_surface("transcript-edit", focused, window, cx)
            .debug_selector(move || selector.clone())
            .w_full()
            .mt(u(14.0))
            .px(u(10.5))
            .pt(u(10.5))
            .pb(u(rows::INNER + 1.0))
            .capture_key_down(cx.listener(|v, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    v.cancel_edit(cx);
                }
            }))
            .children(tiles.map(|tiles| div().mb(u(6.0)).child(tiles)))
            // The field's padding, and what its line box adds under it.
            .child(
                div()
                    .px(u(1.0))
                    .pt(u(4.0))
                    .pb(u(10.0))
                    .child(TextField::new(&draft).bare().leading(21.0)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(u(7.0))
                    .mt(u(7.0))
                    .when(!files.is_empty(), |d| {
                        d.child(
                            div()
                                .mr_auto()
                                .text_size(u(12.0))
                                .line_height(u(18.0))
                                .text_color(muted)
                                .child("The files stay as they are"),
                        )
                    })
                    .child(
                        Button::new("edit-cancel")
                            .variant(ui::Variant::Plain)
                            .child(div().text_color(cx.theme().text).child("Cancel"))
                            .on_click(cx.listener(|v, _, _, cx| v.cancel_edit(cx))),
                    )
                    .child(
                        Button::new("edit-send")
                            .variant(ui::Variant::Mode)
                            .label("Send")
                            .disabled(!sendable)
                            .on_click(cx.listener(|v, _, _, cx| v.send_edit(cx))),
                    ),
            )
            .into_any_element()
    }
}

/// The passages a message quotes.
fn quote_blocks(id: &str, quotes: &[Quote], cx: &gpui::App) -> gpui::Div {
    let t = cx.theme();
    let fill = if t.is_dark() { t.scrim_2 } else { t.veil };
    let (ink, muted) = (t.text_2, t.muted);
    div()
        .flex()
        .flex_col()
        .gap(u(6.0))
        .children(quotes.iter().enumerate().map(|(n, quote)| {
            // The row the selection copies holds the passage, then the note.
            let row = text_id(&format!("{id}#q{n}"));
            let selector = format!("transcript.quoted:{id}#{n}");
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .pt(u(7.0))
                .pb(u(7.0))
                .pl(u(12.0))
                .pr(u(10.0))
                .rounded(u(10.0))
                .bg(fill)
                .child(QuoteText {
                    row,
                    offset: 0,
                    text: quote.text.clone().into(),
                    size: 12.5,
                    line: 18.125,
                    color: ink,
                    clamp: Some(3),
                })
                .when(!quote.note.is_empty(), |d| {
                    d.child(QuoteText {
                        row,
                        offset: quote.text.len() + 1,
                        text: quote.note.clone().into(),
                        size: 11.5,
                        line: 17.25,
                        color: muted,
                        clamp: None,
                    })
                })
        }))
}
