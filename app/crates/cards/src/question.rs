//! The question a turn is open on. The transcript keeps only the call's row.

use gpui::prelude::*;
use gpui::{Context, Entity, SharedString, Window, div, px};
use state::Store;
use state::client::ToolItem;
use state::client::protocol::Answer;
use state::question::{Asked, asked};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::input::{InputEvent, LineState, line_state};
use ui::{Button, Icon, TextField, Variant, focus_ring, focus_visible};

use crate::Arrival;

pub struct QuestionCard {
    store: Store,
    item: ToolItem,
    chosen: Vec<usize>,
    input: Entity<LineState>,
    /// Set when a question opens, so the field takes a free keyboard.
    grab: bool,
    pub(crate) arrival: Arrival,
}

impl QuestionCard {
    pub fn new(store: Store, item: ToolItem, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = line_state("Or answer in your own words", window, cx);
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let chosen = this.chosen.clone();
                    this.send(chosen, window, cx);
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        QuestionCard {
            store,
            item,
            chosen: Vec::new(),
            input,
            grab: true,
            arrival: Arrival::default(),
        }
    }

    pub fn set(&mut self, item: &ToolItem, cx: &mut Context<Self>) {
        if *item != self.item {
            // The next question of a batch stands where the last one did.
            if item.ask_id.is_some() && item.ask_id != self.item.ask_id {
                self.arrival.mark(cx);
            }
            self.grab |= item.ask_id.is_some() && item.ask_id != self.item.ask_id;
            self.item = item.clone();
            cx.notify();
        }
    }

    fn send(&mut self, options: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_owned();
        if self.arrival.recent(cx)
            || self.item.ask_id.is_none()
            || (options.is_empty() && typed.is_empty())
        {
            return;
        }
        self.chosen.clear();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        let answer = Answer {
            options: options.into_iter().map(|i| i as i64).collect(),
            text: typed,
        };
        self.store.answer(self.item.id.clone(), answer, cx);
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        match self.chosen.iter().position(|n| *n == i) {
            Some(at) => {
                self.chosen.remove(at);
            }
            None => {
                self.chosen.push(i);
                self.chosen.sort_unstable();
            }
        }
        cx.notify();
    }
}

impl Render for QuestionCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let questions = asked(&self.item.args);
        let many = questions.len() > 1;
        let current = (self.item.ask_index.unwrap_or(0).max(0) as usize)
            .min(questions.len().saturating_sub(1));
        let question = questions.get(current).cloned().unwrap_or(Asked {
            question: String::new(),
            options: Vec::new(),
            multi: false,
        });
        let last = current + 1 >= questions.len();
        // Between one answer and the next question the call has no id.
        let open = self.item.ask_id.is_some();
        if open && std::mem::take(&mut self.grab) && window.focused(cx).is_none() {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
        let typed = !self.input.read(cx).value().trim().is_empty();

        let t = cx.theme();
        let (mode, muted, hair, strong, hover) = (t.mode, t.muted, t.hair, t.border_2, t.surface_2);
        let multi = question.multi;

        let options = question.options.iter().enumerate().map(|(i, option)| {
            let id = SharedString::from(format!("question-option:{i}"));
            let focus = window
                .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true))
                .read(cx)
                .clone();
            let ringed = focus_visible(&focus, window);
            let chosen = self.chosen.contains(&i);
            let selector = format!("question.option:{i}");
            div()
                .id(id)
                .debug_selector(move || selector.clone())
                .relative()
                .flex()
                .items_center()
                .gap(u(8.0))
                .w_full()
                .px(u(9.0))
                .py(u(7.0))
                .rounded(u(10.0))
                .text_size(u(13.0))
                .line_height(u(19.5))
                .when(open, |d| {
                    d.track_focus(&focus)
                        .cursor_pointer()
                        .hover(|s| s.bg(hover))
                        .on_click(cx.listener(move |c, _, window, cx| {
                            if multi {
                                c.toggle(i, cx);
                            } else {
                                c.send(vec![i], window, cx);
                            }
                        }))
                })
                .when(!open, |d| d.opacity(0.45).cursor_not_allowed())
                .when(multi, |d| {
                    d.child(if chosen {
                        Icon::CheckSquare.size(15.0).color(mode)
                    } else {
                        Icon::Square.size(15.0).color(muted)
                    })
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .child(div().child(option.label.clone()))
                        .when(!option.description.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(u(12.0))
                                    .line_height(u(18.0))
                                    .text_color(muted)
                                    .child(option.description.clone()),
                            )
                        }),
                )
                .when(ringed, |d| d.child(focus_ring(mode, 10.0, 0.0)))
        });
        let options: Vec<_> = options.collect();

        div()
            .flex()
            .flex_col()
            .w_full()
            .debug_selector(|| "question.card".into())
            .when(!open, |d| d.opacity(0.6))
            .when(many, |d| {
                let dots = (0..questions.len()).map(|i| {
                    div()
                        .h(u(5.25))
                        .w(u(if i == current { 14.0 } else { 5.25 }))
                        .rounded_full()
                        .bg(if i <= current { mode } else { strong })
                });
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(7.0))
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(muted)
                        .child(format!("Question {} of {}", current + 1, questions.len()))
                        .child(
                            div()
                                .ml_auto()
                                .flex()
                                .items_center()
                                .gap(u(3.5))
                                .children(dots),
                        ),
                )
            })
            .child(
                div()
                    .medium()
                    .text_size(u(15.0))
                    .line_height(u(22.5))
                    .when(many, |d| d.pt(u(3.5)))
                    .child(question.question.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .mx(u(-9.0))
                    .pt(u(5.25))
                    .children(options),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(7.0))
                    .mt(u(7.0))
                    .pt(u(10.5))
                    .border_t(u(1.0))
                    .border_color(hair)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .py(u(5.25))
                            .text_size(u(15.0))
                            .line_height(u(22.5))
                            .debug_selector(|| "question.input".into())
                            .child(
                                TextField::new(&self.input)
                                    .bare()
                                    .disabled(!open)
                                    .leading(22.5),
                            ),
                    )
                    .child(crate::named(
                        "question.send",
                        Button::new("question-send")
                            .variant(Variant::ChipBrand)
                            .in_mode()
                            .tall()
                            .label(if many && !last { "Next" } else { "Send" })
                            .disabled(!open || (self.chosen.is_empty() && !typed))
                            .on_click(cx.listener(|c, _, window, cx| {
                                let chosen = c.chosen.clone();
                                c.send(chosen, window, cx);
                            })),
                    )),
            )
    }
}
