//! The list of agents beside the one being edited. Edits reach the harness on
//! Save.

use client::protocol::{AgentPatch, Maybe};
use client::{Agent, Probe};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, ScrollHandle,
    Styled, Subscription, Window, div, point, px,
};
use state::{Store, drafts};
use theme::{ActiveTheme, FontExt};
use ui::{Button, EmptyState, Icon, RailRow, SplitDialog, Variant};

use crate::agent_panel::{AgentPanel, probe_message};
use crate::{css, leave};

struct Verdict {
    text: String,
    bad: bool,
    muted: bool,
}

pub struct AgentsDialog {
    store: Store,
    chosen: String,
    panel: Option<Entity<AgentPanel>>,
    saving: bool,
    /// The fields the last Test was pressed with.
    asked: String,
    /// A narrow window shows the list.
    listing: bool,
    scroll: ScrollHandle,
    panel_seen: Option<Subscription>,
    _app: Subscription,
}

fn copy_of(a: &Agent, name: String) -> AgentPatch {
    let maybe = |v: Option<f64>| v.map_or(Maybe::Null, Maybe::Value);
    let count = |v: Option<i64>| v.map_or(Maybe::Null, Maybe::Value);
    AgentPatch {
        name: Some(name),
        enabled: Some(a.enabled),
        calls: Maybe::Value(a.calls.clone()),
        url: Some(a.url.clone()),
        key: Some(a.key.clone()),
        protocol: Some(a.protocol.clone()),
        model: Some(a.model.clone()),
        effort: Some(a.effort.as_str().to_owned()),
        preserve_reasoning: Some(a.preserve_reasoning),
        temperature: maybe(a.temperature),
        top_p: maybe(a.top_p),
        top_k: count(a.top_k),
        repeat_penalty: maybe(a.repeat_penalty),
        max_tokens: count(a.max_tokens),
        max_context: count(a.max_context),
        seed: count(a.seed),
        concurrency: Some(a.concurrency),
        description: Some(a.description.clone()),
        instructions: Some(a.instructions.clone()),
    }
}

impl AgentsDialog {
    pub fn new(store: Store, cx: &mut Context<Self>) -> Self {
        let app = cx.observe(&store.app, |_, _, cx| cx.notify());
        Self {
            store,
            chosen: String::new(),
            panel: None,
            saving: false,
            asked: String::new(),
            listing: true,
            scroll: ScrollHandle::new(),
            panel_seen: None,
            _app: app,
        }
    }

    /// The saved record on screen: the one picked, else the one answering,
    /// else the first.
    fn stored<'a>(&self, cx: &'a gpui::App) -> Option<&'a Agent> {
        let app = self.store.app.read(cx);
        let find = |id: &str| app.agents.iter().find(|a| a.id == id);
        find(&self.chosen)
            .or_else(|| find(app.config.as_ref().map_or("", |c| &c.agent)))
            .or_else(|| app.agents.first())
    }

    /// Makes the form for the record on screen, keeping the one in hand while
    /// it is still the same record.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stored = self.stored(cx).cloned();
        let held = self.panel.as_ref().map(|p| p.read(cx).draft().id.clone());
        if held.as_deref() == stored.as_ref().map(|a| a.id.as_str()) {
            return;
        }
        self.panel = stored.map(|agent| {
            let store = self.store.clone();
            cx.new(|cx| AgentPanel::new(store, agent, false, window, cx))
        });
        self.panel_seen = self
            .panel
            .as_ref()
            .map(|p| cx.observe(p, |_, _, cx| cx.notify()));
        self.asked.clear();
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    pub(crate) fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn dirty(&self, cx: &gpui::App) -> bool {
        match (&self.panel, self.stored(cx)) {
            (Some(panel), Some(stored)) => panel.read(cx).draft() != stored,
            _ => false,
        }
    }

    /// Runs `then` once it is alright to move off what is on screen.
    fn let_go(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.dirty(cx) {
            return then(self, window, cx);
        }
        let name = self.stored(cx).map(|a| a.name.clone()).unwrap_or_default();
        leave::ask(
            format!("Discard changes to {name}?"),
            "What was typed is not saved.",
            "Discard",
            window,
            cx,
            then,
        );
    }

    fn close(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go(window, cx, move |this, _, cx| {
            this.store.app.update(cx, |a, cx| {
                if back {
                    a.settings_at.clone_from(&a.back_to_settings);
                }
                a.back_to_settings.clear();
                a.agents_open = false;
                cx.notify();
            });
        });
    }

    fn select(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = false;
        if self.stored(cx).is_some_and(|a| a.id == id) {
            cx.notify();
            return;
        }
        self.let_go(window, cx, move |this, _, cx| {
            this.chosen = id;
            this.panel = None;
            cx.notify();
        });
    }

    /// Adds a record and shows it, once the harness has answered.
    fn add(&mut self, patch: AgentPatch, cx: &mut Context<Self>) {
        let reply = self.store.add_agent(patch, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(made)) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.chosen = made.id;
                    this.panel = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = false;
        self.let_go(window, cx, |this, _, cx| {
            let name = drafts::new_agent_name(&this.store.app.read(cx).agents);
            this.add(
                AgentPatch {
                    name: Some(name),
                    ..Default::default()
                },
                cx,
            );
        });
    }

    fn clone_stored(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go(window, cx, |this, _, cx| {
            let Some(from) = this.stored(cx).cloned() else {
                return;
            };
            let name = drafts::copy_name(&this.store.app.read(cx).agents, &from.name);
            this.add(copy_of(&from, name), cx);
        });
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gone) = self.stored(cx).cloned() else {
            return;
        };
        let app = self.store.app.read(cx);
        let answering = app.config.as_ref().is_some_and(|c| c.agent == gone.id);
        let next = app.agents.iter().find(|a| a.id != gone.id && a.enabled);
        let body = match next.filter(|_| answering) {
            Some(next) => format!(
                "It is the agent answering now, and {} takes over. Its address, key and settings \
                 are removed.",
                next.name
            ),
            None => "Its address, key and settings are removed. Sessions it ran are left alone."
                .to_owned(),
        };
        leave::ask(
            format!("Delete {}?", gone.name),
            body,
            "Delete",
            window,
            cx,
            move |this, _, cx| {
                this.panel = None;
                this.chosen.clear();
                drop(this.store.remove_agent(gone.id, cx));
                cx.notify();
            },
        );
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(panel), Some(stored)) = (self.panel.clone(), self.stored(cx).cloned()) else {
            return;
        };
        if self.saving {
            return;
        }
        let draft = panel.read(cx).draft().clone();
        let patch = drafts::agent_patch(&draft, &stored);
        self.saving = true;
        let reply = self.store.save_agent(stored.id, draft, patch, cx);
        cx.spawn_in_app(panel, reply);
        cx.notify();
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.panel.clone() else {
            return;
        };
        if panel.read(cx).checking() {
            return;
        }
        self.asked = panel.read(cx).test_key();
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        panel.update(cx, |p, cx| p.test(cx));
        cx.notify();
    }

    /// One line on the last reading. A good reading is only said after Test; a
    /// failure is said whenever it is seen.
    fn verdict(&self, probe: &Probe, draft: &Agent, test_key: &str) -> Option<Verdict> {
        if draft.url.is_empty() {
            return None;
        }
        let problem = probe_message(probe, !draft.key.is_empty());
        let say = |text: String, bad: bool, muted: bool| Some(Verdict { text, bad, muted });
        if !problem.is_empty() {
            return say(problem, true, false);
        }
        let model = &draft.model;
        let unlisted = !model.is_empty() && !probe.models.iter().any(|m| m.id == *model);
        if self.asked != test_key {
            return unlisted
                .then(|| {
                    say(
                        format!("{model} is not in the list, and it is sent as typed."),
                        false,
                        true,
                    )
                })
                .flatten();
        }
        let n = probe.models.len();
        let listed = format!(
            "The address answered and lists {n} {}.",
            if n == 1 { "model" } else { "models" }
        );
        if model.is_empty() {
            say(listed, false, false)
        } else if unlisted {
            say(format!("{listed} {model} is not one of them."), true, false)
        } else {
            say(format!("{listed} {model} is one of them."), false, false)
        }
    }

    fn summary(&self, cx: &gpui::App) -> String {
        let all = &self.store.app.read(cx).agents;
        let on: Vec<&Agent> = all.iter().filter(|a| a.enabled).collect();
        let working = all
            .iter()
            .filter(|a| on.iter().any(|x| x.calls.contains(&a.id)))
            .count();
        let count = if all.len() == 1 {
            "1 agent".to_owned()
        } else {
            format!("{} agents", all.len())
        };
        let takes = if working == 1 { "takes" } else { "take" };
        format!("{count}, {} enabled, {working} {takes} work", on.len())
    }

    fn rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let app = self.store.app.read(cx);
        let shown = self.stored(cx).map(|a| a.id.clone()).unwrap_or_default();
        let muted = cx.theme().muted;
        let rows: Vec<(Agent, bool)> = app
            .agents
            .iter()
            .map(|a| {
                let takes = app
                    .agents
                    .iter()
                    .any(|x| x.enabled && x.calls.contains(&a.id));
                (a.clone(), takes)
            })
            .collect();
        rows.into_iter()
            .map(|(agent, takes)| {
                let meta: AnyElement = if agent.enabled {
                    let mut marks = div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(theme::u(3.5))
                        .child(Icon::User.size(13.0).color(muted));
                    if takes {
                        marks = marks.child(Icon::Robot.size(13.0).color(muted));
                    }
                    marks.into_any_element()
                } else {
                    css::text(11.0, "Disabled")
                        .flex_shrink_0()
                        .text_color(muted)
                        .into_any_element()
                };
                let model = if agent.model.is_empty() {
                    "No model chosen"
                } else {
                    &agent.model
                };
                let address = agent
                    .url
                    .trim_start_matches("https://")
                    .trim_start_matches("http://");
                let lead = if agent.url.is_empty() {
                    model.to_owned()
                } else {
                    format!("{model} · ")
                };
                let sub = div()
                    .flex()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(lead)
                    .child(div().mono(cx).child(address.to_owned()));
                let this = cx.weak_entity();
                let id = agent.id.clone();
                RailRow::new(
                    gpui::ElementId::Name(format!("agent-{}", agent.id).into()),
                    agent.name.clone(),
                )
                .subtitle_element(sub)
                .narrow_icon(Icon::Robot)
                .off(!agent.enabled)
                .active(agent.id == shown)
                .meta(meta)
                .selector(format!("agents.row:{}", agent.id))
                .on_click(move |window, cx| {
                    let id = id.clone();
                    let _ = this.update(cx, |d, cx| d.select(id, window, cx));
                })
                .into_any_element()
            })
            .collect()
    }
}

trait SaveReply {
    fn spawn_in_app(&mut self, panel: Entity<AgentPanel>, reply: state::Reply<Agent>);
}

impl SaveReply for Context<'_, AgentsDialog> {
    fn spawn_in_app(&mut self, panel: Entity<AgentPanel>, reply: state::Reply<Agent>) {
        let window = self.active_window();
        self.spawn(async move |this, cx| {
            let saved = reply.await.ok().and_then(Result::ok);
            if let (Some(saved), Some(window)) = (saved, window) {
                let _ = window.update(cx, |_, window, cx| {
                    panel.update(cx, |p, cx| p.replace(saved, window, cx));
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AgentsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        let narrow = css::narrow(window, cx);
        let dirty = self.dirty(cx);
        let detail: AnyElement = match self.panel.clone() {
            Some(panel) => {
                let (draft, probe, checking, test_key) = {
                    let p = panel.read(cx);
                    (
                        p.draft().clone(),
                        p.probe().cloned(),
                        p.checking(),
                        p.test_key(),
                    )
                };
                let title = if draft.name.is_empty() {
                    "Unnamed agent".to_owned()
                } else {
                    draft.name.clone()
                };
                let mut sub = String::new();
                if !draft.enabled {
                    sub.push_str("Disabled · ");
                }
                sub.push_str(if draft.model.is_empty() {
                    "No model chosen"
                } else {
                    &draft.model
                });
                if !draft.url.is_empty() {
                    sub.push_str(" · ");
                    sub.push_str(&draft.url);
                }
                let verdict = probe
                    .as_ref()
                    .and_then(|p| self.verdict(p, &draft, &test_key));
                let mut cards = Vec::new();
                if checking {
                    cards.push(
                        css::field_card(cx)
                            .child(css::waiting("agent-check", "Checking the address", cx))
                            .into_any_element(),
                    );
                } else if let Some(v) = verdict {
                    let t = cx.theme();
                    let color = if v.bad {
                        t.crit
                    } else if v.muted {
                        t.muted
                    } else {
                        t.ok
                    };
                    cards.push(
                        css::field_card(cx)
                            .child(css::text(12.0, v.text).text_color(color))
                            .into_any_element(),
                    );
                }
                cards.push(panel.into_any_element());
                let footer = css::footer(narrow, cx)
                    .child(css::named(
                        "agents.delete",
                        Button::new("agent-delete")
                            .variant(Variant::Danger)
                            .label("Delete")
                            .on_click(cx.listener(|d, _, w, cx| d.remove(w, cx))),
                    ))
                    .child(
                        Button::new("agent-clone")
                            .variant(Variant::Plain)
                            .label("Clone")
                            .on_click(cx.listener(|d, _, w, cx| d.clone_stored(w, cx))),
                    )
                    .child(css::named(
                        "agents.test",
                        Button::new("agent-test")
                            .variant(Variant::Plain)
                            .label(if checking { "Testing" } else { "Test" })
                            .disabled(checking)
                            .tooltip("Reads the address and its model list. No model is loaded.")
                            .on_click(cx.listener(|d, _, _, cx| d.test(cx))),
                    ))
                    .child(css::named(
                        "agents.save",
                        Button::new("agent-save")
                            .variant(Variant::Primary)
                            .label(if self.saving { "Saving" } else { "Save" })
                            .disabled(!dirty || self.saving)
                            .on_click(cx.listener(|d, _, _, cx| d.save(cx))),
                    ));
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(css::detail_head(title, sub, cx))
                    .child(css::detail_body("agents.body", &self.scroll, cards, cx))
                    .child(footer)
                    .into_any_element()
            }
            None => EmptyState::new(
                Icon::Robot,
                "No agents yet",
                "Add one to give the harness something to answer with.",
            )
            .into_any_element(),
        };

        let this = cx.weak_entity();
        let close = this.clone();
        let list = this.clone();
        let add = this.clone();
        let mut dialog = SplitDialog::new("agents", "Agents", "Agents", detail, move |w, cx| {
            let _ = close.update(cx, |d, cx| d.close(false, w, cx));
        })
        .summary(self.summary(cx))
        .listing(self.listing, move |_, cx| {
            let _ = list.update(cx, |d, cx| {
                d.listing = true;
                cx.notify();
            });
        });
        if !self.store.app.read(cx).back_to_settings.is_empty() {
            dialog = dialog.on_back(move |w, cx| {
                let _ = this.update(cx, |d, cx| d.close(true, w, cx));
            });
        }
        dialog
            .rail(ui::RailGroup::new().children(self.rows(cx)))
            .add(
                RailRow::add("agent-add", "New agent")
                    .selector("agents.add")
                    .on_click(move |w, cx| {
                        let _ = add.update(cx, |d, cx| d.create(w, cx));
                    }),
            )
    }
}
