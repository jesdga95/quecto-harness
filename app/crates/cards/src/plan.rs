//! The plan waiting for approval.

use gpui::prelude::*;
use gpui::{Context, Entity, Window, div, px};
use state::Store;
use state::client::ToolItem;
use state::client::protocol::Answer;
use state::dock::Section;
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::input::{InputEvent, LineState, line_state};
use ui::{Button, Icon, TextField, Variant};

pub struct PlanCard {
    store: Store,
    item: ToolItem,
    /// Keep planning opens a field for what to change.
    revising: bool,
    input: Entity<LineState>,
}

impl PlanCard {
    pub fn new(store: Store, item: ToolItem, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = line_state("Say what to change in the plan", window, cx);
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => this.revise(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        cx.observe(&store.session, |_, _, cx| cx.notify()).detach();
        PlanCard {
            store,
            item,
            revising: false,
            input,
        }
    }

    pub fn set(&mut self, item: &ToolItem, cx: &mut Context<Self>) {
        if *item != self.item {
            self.item = item.clone();
            cx.notify();
        }
    }

    fn answer(&mut self, option: i64, text: String, cx: &mut Context<Self>) {
        let answer = Answer {
            options: vec![option],
            text,
        };
        self.store.answer(self.item.id.clone(), answer, cx);
    }

    fn revise(&mut self, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_owned();
        if !typed.is_empty() {
            self.answer(1, typed, cx);
        }
    }
}

impl Render for PlanCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let plan = self.store.session.read(cx).draft.clone();
        let typed = !self.input.read(cx).value().trim().is_empty();
        let t = cx.theme();
        let (mode, mode_edge, muted, ink_2) = (t.mode, t.mode_edge, t.muted, t.text_2);
        let title = plan
            .as_ref()
            .map(|p| p.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Plan".into());

        let head = div()
            .flex()
            .items_center()
            .gap(u(7.0))
            .px(u(14.0))
            .pt(u(10.5))
            .text_size(u(13.0))
            .line_height(u(19.5))
            .child(Icon::ListChecks.size(15.0).color(mode))
            .child(div().medium().child(title))
            .when_some(plan.as_ref(), |d, p| {
                let n = p.steps.len();
                d.child(
                    div()
                        .ml_auto()
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(muted)
                        .child(format!("{n} {}", if n == 1 { "step" } else { "steps" })),
                )
            });

        let row = div()
            .flex()
            .items_center()
            .gap(u(8.0))
            .px(u(14.0))
            .py(u(10.5));
        let row = if self.revising {
            row.child(
                crate::named(
                    "plan.input",
                    div().w_full().child(TextField::new(&self.input).row()),
                )
                .flex_1()
                .min_w(px(0.0)),
            )
            .child(
                Button::new("plan-cancel")
                    .variant(Variant::Chip)
                    .tall()
                    .label("Cancel")
                    .on_click(cx.listener(|c, _, _, cx| {
                        c.revising = false;
                        cx.notify();
                    })),
            )
            .child(crate::named(
                "plan.submit",
                Button::new("plan-submit")
                    .variant(Variant::ChipBrand)
                    .in_mode()
                    .tall()
                    .label("Send")
                    .disabled(!typed)
                    .on_click(cx.listener(|c, _, _, cx| c.revise(cx))),
            ))
        } else {
            row.child(crate::named(
                "plan.approve",
                Button::new("plan-approve")
                    .variant(Variant::ChipBrand)
                    .in_mode()
                    .tall()
                    .label("Approve and execute")
                    .on_click(cx.listener(|c, _, _, cx| c.answer(0, String::new(), cx))),
            ))
            .child(crate::named(
                "plan.revise",
                Button::new("plan-revise")
                    .variant(Variant::Chip)
                    .tall()
                    .label("Keep planning")
                    .on_click(cx.listener(|c, _, window, cx| {
                        c.revising = true;
                        c.input.update(cx, |s, cx| s.focus(window, cx));
                        cx.notify();
                    })),
            ))
            .child(
                crate::named(
                    "plan.open",
                    Button::new("plan-open")
                        .variant(Variant::ChipPlain)
                        .tall()
                        .label("Open plan")
                        .on_click(cx.listener(|c, _, _, cx| {
                            c.store.show_section(Section::Plan, cx);
                        })),
                )
                .ml_auto(),
            )
        };

        crate::card(cx)
            .border_color(mode_edge)
            .child(head)
            .when_some(plan.filter(|p| !p.goal.is_empty()), |d, p| {
                d.child(
                    div()
                        .px(u(14.0))
                        .pt(u(7.0))
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .text_color(ink_2)
                        .child(p.goal),
                )
            })
            .child(row)
    }
}
