//! The row under the field: the add menu, work mode, permissions and the agent
//! with its thinking level. Picking an agent sends nothing that loads a model.

use gpui::prelude::*;
use gpui::{Context, SharedString, Window, div};
use state::client::TurnStatus;
use state::client::protocol::{Effort, PermMode, SearchPatch, WorkMode};
use state::format::{effort_choices, effort_label, effort_note, probe_message};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{Align, Button, Icon, IconButton, IconStyle, MenuRow, Placement, Popover, Variant};

use crate::{Composer, MAX_FILES};

/// Below these widths the box spares the effort word, then the agent's name.
pub(crate) const NARROW: f32 = 582.0;
pub(crate) const NARROWEST: f32 = 422.0;

/// The menu open over the row.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Menu {
    Add,
    Mode,
    Permissions,
    Agent,
    Agents,
    Efforts,
}

const MODES: [(WorkMode, &str, &str, &str, Icon); 2] = [
    (
        WorkMode::Plan,
        "plan",
        "Plan",
        "Reads, then proposes a plan.",
        Icon::ListChecks,
    ),
    (
        WorkMode::Execute,
        "execute",
        "Execute",
        "Changes files and runs commands.",
        Icon::TerminalWindow,
    ),
];

const PERMISSIONS: [(PermMode, &str, &str, &str, Icon); 3] = [
    (
        PermMode::Ask,
        "ask",
        "Ask before commands",
        "Every command waits for approval.",
        Icon::ShieldCheck,
    ),
    (
        PermMode::Allowlist,
        "allowlist",
        "Auto with allowlist",
        "Allowlisted commands run freely.",
        Icon::Lightning,
    ),
    (
        PermMode::Full,
        "full",
        "Full auto",
        "Everything runs, unreviewed.",
        Icon::RocketLaunch,
    ),
];

/// The word on the chip for a thinking level. Auto shows none.
fn short(effort: &str) -> Option<&'static str> {
    Some(match effort {
        "off" => "Off",
        "low" => "Low",
        "medium" => "Med",
        "high" => "High",
        "xhigh" => "Max",
        _ => return None,
    })
}

/// A selector around a control, for captures.
fn named(name: &'static str, child: impl IntoElement) -> gpui::Div {
    div()
        .flex_none()
        .debug_selector(move || name.into())
        .child(child)
}

impl Composer {
    fn toggle(&mut self, menu: Menu, cx: &mut Context<Self>) {
        let open = match self.menu {
            Some(Menu::Agents | Menu::Efforts) => menu == Menu::Agent,
            current => current == Some(menu),
        };
        self.menu = (!open).then_some(menu);
        if self.menu == Some(Menu::Add) {
            self.store.load_mcp(cx);
        }
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn popover(
        &self,
        id: &'static str,
        open: bool,
        anchor: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Popover {
        let this = cx.entity().downgrade();
        Popover::new(id, anchor)
            .open(open)
            .placement(Placement::Up)
            .on_close(move |_, cx| {
                this.update(cx, |this, cx| this.close_menu(cx)).ok();
            })
    }

    pub(crate) fn add_menu(
        &mut self,
        disabled: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Popover {
        let open = self.menu == Some(Menu::Add);
        let button = named(
            "composer.add",
            IconButton::new("add", Icon::Plus, "Add")
                .style(IconStyle::Composer)
                .no_tooltip()
                .on_click(cx.listener(|this, _, _, cx| this.toggle(Menu::Add, cx))),
        );
        let popover = self.popover("add-menu", open, button, cx).width(300.0);
        if !open {
            return popover;
        }
        let app = self.store.app.read(cx);
        let search = app.search.as_ref();
        let search_set = search.is_some_and(|s| !s.provider.is_empty());
        let search_on = search_set && !search.is_some_and(|s| s.paused);
        let search_note = if !search_set {
            "Choose a provider in Settings"
        } else if search.is_some_and(|s| s.ready || s.paused) {
            "Search and read web pages"
        } else {
            "Add a key in Settings to use it"
        };
        let on: Vec<_> = app.mcp.iter().filter(|s| s.enabled == Some(true)).collect();
        let tools: usize = on.iter().map(|s| s.tools.len()).sum();
        let mcp_note = if app.mcp.is_empty() {
            "None added yet".to_owned()
        } else {
            let word = if tools == 1 { "tool" } else { "tools" };
            format!("{} of {} on, {tools} {word}", on.len(), app.mcp.len())
        };
        let can_attach = !disabled && self.files.len() < MAX_FILES;

        popover
            .child(ui::Label::popover_head("Message"))
            .child(
                MenuRow::new("attach", "Attach a file")
                    .selector("popover.item:attach")
                    .tile(Icon::Paperclip)
                    .hint("Up to 5 files, images or video")
                    .disabled(!can_attach)
                    .meta(
                        div()
                            .flex()
                            .flex_none()
                            .gap(u(2.0))
                            .child(ui::key_cap("⌘", cx))
                            .child(ui::key_cap("U", cx)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_menu(cx);
                        this.pick_files(cx);
                    })),
            )
            .child(ui::separator(cx))
            .child(ui::Label::popover_head("Tools"))
            .child(
                MenuRow::new("web-search", "Web search")
                    .selector("popover.item:web_search")
                    .tile(Icon::Globe)
                    .hint(search_note)
                    .checked(search_on)
                    .check_color(cx.theme().muted)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if search_set {
                            let patch = SearchPatch {
                                paused: Some(search_on),
                                ..Default::default()
                            };
                            // A failure shows in the error bar.
                            drop(this.store.save_search(patch, cx));
                        } else {
                            this.close_menu(cx);
                            this.store.app.update(cx, |a, cx| {
                                a.settings_at = "search".into();
                                cx.notify();
                            });
                        }
                    })),
            )
            .child(
                MenuRow::new("mcp", "MCP servers")
                    .selector("popover.item:mcp")
                    .tile(Icon::PlugsConnected)
                    .hint(mcp_note)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_menu(cx);
                        this.store.app.update(cx, |a, cx| {
                            a.mcp_open = true;
                            cx.notify();
                        });
                    })),
            )
    }

    pub(crate) fn mode_chip(&mut self, cx: &mut Context<Self>) -> Popover {
        let open = self.menu == Some(Menu::Mode);
        let plan = self.shown.mode == WorkMode::Plan;
        let (label, icon) = if plan {
            ("Plan", Icon::ListChecks)
        } else {
            ("Execute", Icon::TerminalWindow)
        };
        let mut chip = Button::new("mode")
            .variant(Variant::ChipBare)
            .icon(icon)
            .when(!open, |c| {
                c.tooltip(format!("Mode: {label}. Switch with Shift+Tab"))
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle(Menu::Mode, cx)));
        if plan {
            chip = chip.in_mode();
        }
        let popover = self
            .popover("mode-menu", open, named("composer.mode", chip), cx)
            .width(300.0);
        if !open {
            return popover;
        }
        let current = self.shown.mode.clone();
        let mode_ink = cx.theme().mode;
        popover.children(MODES.map(|(mode, key, label, hint, icon)| {
            MenuRow::new(key, label)
                .selector(format!("popover.item:{key}"))
                .tile(icon)
                .hint(hint)
                .when(mode == current, |r| r.ink(mode_ink))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_menu(cx);
                    this.store.set_work_mode(mode.clone(), cx);
                }))
        }))
    }

    pub(crate) fn permission_chip(&mut self, cx: &mut Context<Self>) -> Popover {
        let open = self.menu == Some(Menu::Permissions);
        let current = self.shown.perm.clone();
        let (_, _, label, _, icon) = PERMISSIONS
            .iter()
            .find(|p| p.0 == current)
            .unwrap_or(&PERMISSIONS[0]);
        let chip = Button::new("permissions")
            .variant(Variant::ChipBare)
            .icon(*icon)
            .when(!open, |c| c.tooltip(format!("Permissions: {label}")))
            .on_click(cx.listener(|this, _, _, cx| this.toggle(Menu::Permissions, cx)));
        let popover = self
            .popover(
                "permission-menu",
                open,
                named("composer.permissions", chip),
                cx,
            )
            .width(300.0);
        if !open {
            return popover;
        }
        let mode_ink = cx.theme().mode;
        popover.children(PERMISSIONS.map(|(mode, key, label, hint, icon)| {
            MenuRow::new(key, label)
                .selector(format!("popover.item:{key}"))
                .tile(icon)
                .hint(hint)
                .when(mode == current, |r| r.ink(mode_ink))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_menu(cx);
                    this.store.set_perm_mode(mode.clone(), cx);
                }))
        }))
    }

    pub(crate) fn agent_chip(&mut self, cx: &mut Context<Self>) -> Popover {
        let open = matches!(self.menu, Some(Menu::Agent | Menu::Agents | Menu::Efforts));
        let app = self.store.app.read(cx);
        let current = app.active_agent().cloned();
        let any = !app.agents.is_empty();
        let problem = if app.agent_ready() || app.unheard() {
            String::new()
        } else {
            probe_message(
                app.models.len(),
                &app.detect_kind,
                &app.detect_error,
                &app.models_kind,
                &app.models_error,
                current.as_ref().is_some_and(|a| !a.key.is_empty()),
            )
        };
        let effort = self
            .shown
            .effort
            .clone()
            .or_else(|| current.as_ref().map(|a| a.effort.clone()))
            .map(|e| e.as_str().to_owned())
            .unwrap_or_default();
        let overridden = self.shown.effort.is_some();
        let width = self.width.get();
        let t = cx.theme();
        let (muted, mode, crit, warn) = (t.muted, t.mode, t.crit, t.warn);

        let mut chip = Button::new("agent")
            .variant(Variant::ChipBare)
            .on_click(cx.listener(|this, _, _, cx| this.toggle(Menu::Agent, cx)));
        match &current {
            Some(agent) => {
                let tone = if !problem.is_empty() {
                    Some(crit)
                } else if self.shown.status == TurnStatus::Loading {
                    Some(warn)
                } else {
                    (width <= NARROWEST).then_some(muted)
                };
                if let Some(tone) = tone {
                    chip = chip.icon(Icon::Robot).icon_color(tone);
                }
                let word = short(&effort).filter(|_| width > NARROW);
                let summary = if effort.is_empty() {
                    format!("{} · {}", agent.name, agent.model)
                } else {
                    format!(
                        "{} · {} · Effort: {}",
                        agent.name,
                        agent.model,
                        effort_label(&effort)
                    )
                };
                chip = chip.when(!open, |c| c.tooltip(summary)).child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(u(5.25))
                        .when(width > NARROWEST, |d| {
                            d.child(
                                div()
                                    .max_w(u(190.0))
                                    .truncate()
                                    .child(SharedString::from(agent.name.clone())),
                            )
                        })
                        .when_some(word, |d, word| {
                            d.child(
                                div()
                                    .sans()
                                    .text_size(u(12.0))
                                    .text_color(if overridden { mode } else { muted })
                                    .child(word),
                            )
                        }),
                );
            }
            None => {
                chip = chip.icon(Icon::Robot);
                if any {
                    chip = chip.icon_color(crit);
                }
                chip = chip.label(if any {
                    "No agent is enabled"
                } else {
                    "Add an agent"
                });
            }
        }
        let popover = self
            .popover("agent-menu", open, named("composer.agent", chip), cx)
            .width(250.0)
            .align(Align::Right);
        if !open {
            return popover;
        }
        match self.menu {
            Some(view @ (Menu::Agents | Menu::Efforts)) => {
                let title = if view == Menu::Agents {
                    "Agent"
                } else {
                    "Effort for this session"
                };
                let back = div()
                    .flex()
                    .flex_col()
                    .child(
                        MenuRow::new("back", title)
                            .ink(cx.theme().text_2)
                            .icon(Icon::CaretLeft)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.menu = Some(Menu::Agent);
                                cx.notify();
                            })),
                    )
                    .child(ui::separator(cx));
                let popover = popover.header(back);
                if view == Menu::Agents {
                    self.agent_rows(popover, current.map(|a| a.id), cx)
                } else {
                    self.effort_rows(popover, current, &effort, cx)
                }
            }
            _ => {
                let ink_2 = cx.theme().text_2;
                let value = |text: SharedString, color: gpui::Hsla| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(u(8.0))
                        .child(
                            div()
                                .max_w(u(140.0))
                                .truncate()
                                .text_color(color)
                                .child(text),
                        )
                        .child(Icon::CaretRight.size(15.0).color(muted))
                };
                let name = current
                    .as_ref()
                    .map_or("None".into(), |a| SharedString::from(a.name.clone()));
                let level = if effort.is_empty() {
                    "None"
                } else {
                    effort_label(&effort)
                };
                popover
                    .when(!problem.is_empty(), |p| {
                        p.child(
                            div()
                                .px(u(9.0))
                                .py(u(5.25))
                                .text_size(u(12.0))
                                .line_height(u(18.0))
                                .text_color(crit)
                                .child(problem),
                        )
                    })
                    .child(
                        MenuRow::new("agent-row", "Agent")
                            .selector("popover.item:agent")
                            .meta(value(name, muted))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.menu = Some(Menu::Agents);
                                cx.notify();
                            })),
                    )
                    .child(
                        MenuRow::new("effort-row", "Effort")
                            .selector("popover.item:effort")
                            .disabled(current.is_none())
                            .meta(value(level.into(), if overridden { mode } else { muted }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.menu = Some(Menu::Efforts);
                                cx.notify();
                            })),
                    )
                    .when(overridden, |p| {
                        p.child(
                            MenuRow::new("reset", "Reset to the agent's effort")
                                .ink(ink_2)
                                .meta(Icon::ArrowCounterClockwise.size(15.0).color(muted))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.store.set_effort(None, cx)),
                                ),
                        )
                    })
                    .child(ui::separator(cx))
                    .child(
                        MenuRow::new("manage", "Manage agents")
                            .ink(ink_2)
                            .selector("popover.item:manage")
                            .meta(Icon::Sliders.size(15.0).color(muted))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_menu(cx);
                                this.store.app.update(cx, |a, cx| {
                                    a.agents_open = true;
                                    cx.notify();
                                });
                            })),
                    )
            }
        }
    }

    /// Only an enabled agent can be picked.
    fn agent_rows(
        &self,
        popover: Popover,
        current: Option<String>,
        cx: &mut Context<Self>,
    ) -> Popover {
        let choices: Vec<_> = self
            .store
            .app
            .read(cx)
            .agents
            .iter()
            .filter(|a| a.enabled)
            .cloned()
            .collect();
        popover.children(choices.into_iter().enumerate().map(|(i, agent)| {
            let id = agent.id.clone();
            let model = if agent.model.is_empty() {
                "No model chosen".to_owned()
            } else {
                agent.model
            };
            MenuRow::new(("agent-choice", i), SharedString::from(agent.name))
                .selector(format!("popover.item:{id}"))
                .hint(model)
                .checked(current.as_ref() == Some(&id))
                .check_color(cx.theme().muted)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_menu(cx);
                    this.store.set_active_agent(id.clone(), cx);
                }))
        }))
    }

    fn effort_rows(
        &self,
        popover: Popover,
        current: Option<state::client::Agent>,
        chosen: &str,
        cx: &mut Context<Self>,
    ) -> Popover {
        let app = self.store.app.read(cx);
        let model = current
            .as_ref()
            .and_then(|a| app.models.iter().find(|m| m.id == a.model))
            .cloned();
        let own = current
            .map(|a| a.effort.as_str().to_owned())
            .unwrap_or_default();
        let choices: Vec<Effort> = effort_choices(model.as_ref(), chosen);
        let muted = cx.theme().muted;
        popover.children(choices.into_iter().enumerate().map(|(i, effort)| {
            let value = effort.as_str().to_owned();
            let row = MenuRow::new(("effort-choice", i), effort_label(&value))
                .selector(format!("popover.item:{value}"))
                .hint(effort_note(model.as_ref(), &value))
                .checked(value == chosen)
                .check_color(muted)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_menu(cx);
                    this.store.set_effort(Some(effort.clone()), cx);
                }));
            row.when(value == own, |r| r.note("Default"))
        }))
    }
}
