//! A tool call waiting to be allowed.

use code::MonoBlock;
use gpui::prelude::*;
use gpui::{Context, Entity, SharedString, Window, div};
use serde_json::Value;
use state::Store;
use state::client::{PermissionDecision, PermissionItem, tools};
use state::steps::mcp_of;
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::input::{InputEvent, LineState, line_state};
use ui::{Button, Icon, TextField, Variant};

use crate::Arrival;

pub struct PermissionCard {
    store: Store,
    item: PermissionItem,
    /// Enter and Escape answer this card, so it says so.
    keys: bool,
    prefix: Entity<LineState>,
    reason: Entity<LineState>,
    asking: bool,
    pub(crate) arrival: Arrival,
}

impl PermissionCard {
    pub fn new(
        store: Store,
        item: PermissionItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefix = line_state("", window, cx);
        let start = item.prefix.clone();
        prefix.update(cx, |s, cx| s.set_value(start, window, cx));
        let reason = line_state("Reason, optional", window, cx);
        cx.subscribe(&reason, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.deny(cx);
            }
        })
        .detach();
        PermissionCard {
            store,
            item,
            keys: false,
            prefix,
            reason,
            asking: false,
            arrival: Arrival::default(),
        }
    }

    pub fn set(&mut self, item: &PermissionItem, keys: bool, cx: &mut Context<Self>) {
        if *item != self.item || keys != self.keys {
            self.item = item.clone();
            self.keys = keys;
            cx.notify();
        }
    }

    fn send(&mut self, decision: PermissionDecision, cx: &mut Context<Self>) {
        if self.arrival.recent(cx) {
            return;
        }
        // The store takes the first answer only, and reopens a refused card.
        self.store.decide(self.item.id.clone(), decision, cx);
    }

    pub fn allow_once(&mut self, cx: &mut Context<Self>) {
        self.send(PermissionDecision::Once, cx);
    }

    pub fn deny(&mut self, cx: &mut Context<Self>) {
        let reason = self.reason.read(cx).value().trim().to_owned();
        self.send(PermissionDecision::Deny { reason }, cx);
    }

    fn title(&self) -> String {
        let (tool, agent) = (self.item.tool.as_str(), self.item.agent.as_str());
        let who = |action: &str| {
            if agent.is_empty() {
                format!("Wants to {action}")
            } else {
                format!("{agent} wants to {action}")
            }
        };
        if let Some((server, call)) = mcp_of(tool, None) {
            return who(&format!("use {call} on {server}"));
        }
        match tool {
            tools::REMEMBER if self.forgets() => "Remove this note from memory?".into(),
            tools::REMEMBER => "Save this note to memory?".into(),
            tools::SCHEDULE => "Create this routine?".into(),
            tools::WEB_SEARCH => who("search the web"),
            tools::WRITE | tools::EDIT => who("change a file"),
            tools::READ | tools::READ_IMAGE => who("read a file outside the project"),
            tools::GREP => who("search outside the project"),
            _ => who("run a command"),
        }
    }

    fn forgets(&self) -> bool {
        self.item.command.starts_with("Forget: ")
    }

    /// An MCP call's arguments arrive as one JSON line, which is laid out.
    fn shown(&self) -> String {
        if mcp_of(&self.item.tool, None).is_some()
            && let Ok(value) = serde_json::from_str::<Value>(&self.item.command)
            && let Ok(pretty) = serde_json::to_string_pretty(&value)
        {
            return pretty;
        }
        self.item.command.clone()
    }
}

impl Render for PermissionCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (mode, muted) = (t.mode, t.muted);
        let id = self.item.id.clone();
        let name = |part: &str| format!("permission.{part}:{id}");
        let bash = self.item.tool == tools::BASH;
        let mcp = mcp_of(&self.item.tool, None).is_some();
        let allow = match self.item.tool.as_str() {
            tools::REMEMBER if self.forgets() => "Remove note",
            tools::REMEMBER => "Save note",
            tools::SCHEDULE => "Create routine",
            _ => "Allow once",
        };
        let button = |part: &'static str, variant, label: &'static str| {
            Button::new(SharedString::from(format!("{part}:{id}")))
                .variant(variant)
                .tall()
                .label(label)
        };
        let selector = name("card");

        let head = div()
            .flex()
            .items_center()
            .gap(u(7.0))
            .px(u(14.0))
            .pt(u(10.5))
            .text_size(u(13.0))
            .line_height(u(19.5))
            .child(Icon::ShieldCheck.size(15.0).color(mode))
            .child(div().medium().child(self.title()))
            .when(!self.item.agent.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(muted)
                        .child("Working for you"),
                )
            });

        let mut answers = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(u(8.0))
            .px(u(14.0))
            .py(u(10.5))
            .child(crate::named(
                name("allow"),
                button("allow", Variant::ChipBrand, allow)
                    .on_click(cx.listener(|c, _, _, cx| c.allow_once(cx))),
            ));
        if bash {
            answers = answers
                .child(crate::named(
                    name("always"),
                    button("always", Variant::Chip, "Allow always").on_click(cx.listener(
                        |c, _, _, cx| {
                            let prefix = c.prefix.read(cx).value().trim().to_owned();
                            c.send(PermissionDecision::Always { prefix }, cx);
                        },
                    )),
                ))
                .child(
                    crate::named(
                        name("prefix"),
                        div().w_full().child(TextField::new(&self.prefix).row()),
                    )
                    .w(u(180.0)),
                );
        } else if mcp {
            answers = answers.child(crate::named(
                name("always"),
                button("always", Variant::Chip, "Allow always").on_click(cx.listener(
                    |c, _, _, cx| {
                        c.send(
                            PermissionDecision::Always {
                                prefix: String::new(),
                            },
                            cx,
                        )
                    },
                )),
            ));
        }
        answers = answers.child(
            crate::named(
                name("deny"),
                Button::new(SharedString::from(format!("deny:{id}")))
                    .variant(Variant::ChipPlain)
                    .tall()
                    .child(div().text_color(muted).child("Deny"))
                    .on_click(cx.listener(|c, _, _, cx| {
                        if c.asking {
                            c.deny(cx);
                        } else {
                            c.asking = true;
                            cx.notify();
                        }
                    })),
            )
            .ml_auto(),
        );

        let hint = if bash {
            "Always adds the prefix to the allowlist for this project"
        } else if mcp {
            "Always lets this tool run without asking in allowlist mode, in every project"
        } else {
            ""
        };

        crate::card(cx)
            .debug_selector(move || selector.clone())
            .child(head)
            .when(!self.item.description.is_empty(), |d| {
                d.child(
                    div()
                        .mx(u(14.0))
                        .mt(u(5.25))
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .text_color(muted)
                        .child(self.item.description.clone()),
                )
            })
            .child(div().mx(u(14.0)).mt(u(8.75)).child(MonoBlock::new(
                SharedString::from(name("block")),
                self.shown(),
            )))
            .child(answers)
            .when(self.asking, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.0))
                        .px(u(14.0))
                        .pb(u(10.5))
                        .child(
                            crate::named(
                                name("reason"),
                                div().w_full().child(TextField::new(&self.reason).row()),
                            )
                            .flex_1(),
                        )
                        .child(
                            button("send-reason", Variant::Chip, "Send")
                                .on_click(cx.listener(|c, _, _, cx| c.deny(cx))),
                        ),
                )
            })
            .when(bash || mcp || self.keys, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(u(10.5))
                        .px(u(14.0))
                        .pb(u(10.5))
                        .text_size(u(11.5))
                        .line_height(u(17.25))
                        .text_color(muted)
                        .when(!hint.is_empty(), |d| d.child(div().child(hint)))
                        .when(self.keys, |d| {
                            d.child(div().ml_auto().child("Enter allows once, Escape denies"))
                        }),
                )
            })
    }
}
