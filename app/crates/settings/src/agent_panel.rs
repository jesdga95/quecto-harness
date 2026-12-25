//! One agent's form: the connection, and in the full form everything else an
//! agent holds. It owns the draft; the dialog that shows it saves it.

use client::protocol::Effort;
use client::protocol::{AgentPatch, AgentProbeRequest, Maybe};
use client::{Agent, Probe};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder, px,
};
use state::{Store, derived, drafts, format};
use theme::{ActiveTheme, FontExt, u};
use ui::{
    Choose, Icon, Label, MenuRow, OptionPicker, Picker, SamplingSlider, Slider, Switch, TextField,
    focus_ring, focus_visible,
};

use crate::css;
use crate::fields::{Area, Line, Typed};

/// How many rows of a model list are drawn.
const SHOWN: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sample {
    Temperature,
    TopP,
    TopK,
    RepeatPenalty,
}

impl Sample {
    fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Temperature => (
                "temperature",
                "Temperature",
                "Lower is steadier, higher is more inventive.",
            ),
            Self::TopP => ("top_p", "Top p", "Nucleus cutoff for candidate tokens."),
            Self::TopK => ("top_k", "Top k", "Candidates per step. Zero is no cap."),
            Self::RepeatPenalty => (
                "repeat_penalty",
                "Repeat penalty",
                "Discourages verbatim loops.",
            ),
        }
    }

    fn steps(self) -> Vec<Option<f64>> {
        match self {
            Self::Temperature => derived::temperature_steps(),
            Self::TopP => derived::top_p_steps(),
            Self::TopK => derived::top_k_steps(),
            Self::RepeatPenalty => derived::repeat_penalty_steps(),
        }
    }

    fn get(self, a: &Agent) -> Option<f64> {
        match self {
            Self::Temperature => a.temperature,
            Self::TopP => a.top_p,
            Self::TopK => a.top_k.map(|v| v as f64),
            Self::RepeatPenalty => a.repeat_penalty,
        }
    }

    fn put(self, a: &mut Agent, v: Option<f64>) {
        match self {
            Self::Temperature => a.temperature = v,
            Self::TopP => a.top_p = v,
            Self::TopK => a.top_k = v.map(|v| v as i64),
            Self::RepeatPenalty => a.repeat_penalty = v,
        }
    }
}

fn number(value: Option<i64>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

/// Cuts text to `limit` UTF-16 units, as an input's `maxlength` counts.
fn capped(text: &str, limit: usize) -> Option<String> {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > limit {
            return Some(text[..at].to_owned());
        }
    }
    None
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

struct Fields {
    name: Line,
    url: Line,
    key: Line,
    model: Line,
    concurrency: Line,
    seed: Line,
    max_tokens: Line,
    max_context: Line,
    description: Line,
    instructions: Area,
}

pub struct AgentPanel {
    store: Store,
    draft: Agent,
    compact: bool,
    fields: Fields,
    probe: Option<Probe>,
    checking: bool,
    /// The address, key and protocol of the reading in hand.
    probed_at: String,
    model_open: bool,
    /// The model field is being read as a search.
    searching: bool,
    /// The bar being dragged and where its thumb is.
    drag: Option<(Sample, usize)>,
    chips: Vec<(String, FocusHandle)>,
    _app: Subscription,
}

impl AgentPanel {
    pub fn new(
        store: Store,
        agent: Agent,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = Line::new("Local llama.cpp", &agent.name, window, cx, Self::name);
        let url = Line::new("http://127.0.0.1:8080", &agent.url, window, cx, Self::url);
        let key = Line::new(
            "Leave empty if the address takes none",
            &agent.key,
            window,
            cx,
            Self::key,
        );
        key.state.update(cx, |s, cx| s.set_masked(true, window, cx));
        let model = Line::new(
            "The model this agent answers with",
            &agent.model,
            window,
            cx,
            Self::model,
        );
        let concurrency = Line::new(
            "",
            &agent.concurrency.to_string(),
            window,
            cx,
            Self::concurrency,
        );
        let seed = Line::new(
            "Random",
            &number(agent.seed),
            window,
            cx,
            |this: &mut Self, what, text, _, cx| {
                this.count(what, &text, |a| &mut a.seed, cx);
            },
        );
        let max_tokens = Line::new(
            "Auto",
            &number(agent.max_tokens),
            window,
            cx,
            |this: &mut Self, what, text, _, cx| {
                this.count(what, &text, |a| &mut a.max_tokens, cx);
            },
        );
        let max_context = Line::new(
            "No limit",
            &number(agent.max_context),
            window,
            cx,
            |this: &mut Self, what, text, _, cx| {
                this.count(what, &text, |a| &mut a.max_context, cx);
            },
        );
        let description = Line::new(
            "Used when there is design work to do",
            &agent.description,
            window,
            cx,
            |this: &mut Self, what, text, window, cx| {
                if what != Typed::Change {
                    return;
                }
                let text = match capped(&text, drafts::MAX_DESCRIPTION) {
                    Some(cut) => {
                        this.fields.description.set(&cut, window, cx);
                        cut
                    }
                    None => text,
                };
                this.draft.description = text.trim().to_owned();
                cx.notify();
            },
        );
        let instructions = Area::new(
            "Anything this agent should always be told",
            &agent.instructions,
            (4, 4),
            true,
            window,
            cx,
            |this: &mut Self, what, text, window, cx| {
                if what != Typed::Change {
                    return;
                }
                let text = match capped(&text, drafts::MAX_INSTRUCTIONS) {
                    Some(cut) => {
                        this.fields.instructions.set(&cut, window, cx);
                        cut
                    }
                    None => text,
                };
                this.draft.instructions = text.trim().to_owned();
                cx.notify();
            },
        );
        let app = cx.observe(&store.app, |_, _, cx| cx.notify());
        Self {
            store,
            draft: agent,
            compact,
            fields: Fields {
                name,
                url,
                key,
                model,
                concurrency,
                seed,
                max_tokens,
                max_context,
                description,
                instructions,
            },
            probe: None,
            checking: false,
            probed_at: String::new(),
            model_open: false,
            searching: false,
            drag: None,
            chips: Vec::new(),
            _app: app,
        }
    }

    /// The connection fields alone, for making the first agent. Read what was
    /// typed with [`AgentPanel::patch`].
    pub fn compact(store: &Store, window: &mut Window, cx: &mut App) -> Entity<AgentPanel> {
        let blank = Agent {
            id: String::new(),
            name: String::new(),
            enabled: true,
            calls: Vec::new(),
            url: String::new(),
            key: String::new(),
            protocol: store.app.read(cx).default_protocol(),
            model: String::new(),
            effort: Effort::Medium,
            preserve_reasoning: true,
            temperature: None,
            top_p: None,
            top_k: None,
            repeat_penalty: None,
            max_tokens: None,
            max_context: None,
            seed: None,
            concurrency: 1,
            description: String::new(),
            instructions: String::new(),
        };
        let store = store.clone();
        cx.new(|cx| AgentPanel::new(store, blank, true, window, cx))
    }

    /// What creating this agent stores. `None` while it has no name.
    pub fn patch(&self, cx: &App) -> Option<AgentPatch> {
        let name = self.fields.name.text(cx).trim().to_owned();
        if name.is_empty() {
            return None;
        }
        let protocol = self.draft.protocol.clone();
        let chosen = !protocol.is_empty() && protocol != self.store.app.read(cx).default_protocol();
        Some(AgentPatch {
            name: Some(name),
            url: Some(self.draft.url.trim().to_owned()),
            key: Some(self.draft.key.clone()),
            model: Some(self.draft.model.trim().to_owned()),
            protocol: chosen.then_some(protocol),
            calls: Maybe::Absent,
            ..Default::default()
        })
    }

    pub(crate) fn draft(&self) -> &Agent {
        &self.draft
    }

    pub(crate) fn probe(&self) -> Option<&Probe> {
        self.probe.as_ref()
    }

    pub(crate) fn checking(&self) -> bool {
        self.checking
    }

    /// The fields that decide what a reading of the address would say.
    pub(crate) fn test_key(&self) -> String {
        let d = &self.draft;
        [&d.url, &d.key, &d.protocol, &d.model]
            .map(String::as_str)
            .join(" ")
    }

    /// Shows the record a save answered with.
    pub(crate) fn replace(&mut self, agent: Agent, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.fields;
        f.name.set(&agent.name, window, cx);
        f.url.set(&agent.url, window, cx);
        f.key.set(&agent.key, window, cx);
        f.model.set(&agent.model, window, cx);
        f.concurrency
            .set(&agent.concurrency.to_string(), window, cx);
        f.seed.set(&number(agent.seed), window, cx);
        f.max_tokens.set(&number(agent.max_tokens), window, cx);
        f.max_context.set(&number(agent.max_context), window, cx);
        f.description.set(&agent.description, window, cx);
        f.instructions.set(&agent.instructions, window, cx);
        self.draft = agent;
        cx.notify();
    }

    /// Reads the address again as it stands in the form.
    pub(crate) fn test(&mut self, cx: &mut Context<Self>) {
        self.look(true, cx);
    }

    /// Reads the address and its model list, once for each address, key and
    /// protocol unless `refresh`. Nothing is loaded by it.
    fn look(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let url = self.fields.url.text(cx).trim().to_owned();
        if url.is_empty() {
            return;
        }
        let key = self.fields.key.text(cx);
        let protocol = self.draft.protocol.clone();
        let asked = [url.as_str(), &key, &protocol].join(" ");
        if !refresh && asked == self.probed_at {
            return;
        }
        self.probed_at.clone_from(&asked);
        self.checking = true;
        let at = AgentProbeRequest {
            agent: Some(self.draft.id.clone()).filter(|id| !id.is_empty()),
            url: Some(url),
            key: Some(key),
            protocol: Some(protocol).filter(|p| !p.is_empty()),
        };
        let reply = self.store.probe_agent(at, refresh, cx);
        cx.spawn(async move |this, cx| {
            let got = reply.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                // A reading overtaken by a newer one is dropped.
                if asked == this.probed_at {
                    this.checking = false;
                    this.probe = got;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn name(&mut self, what: Typed, text: String, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            // A blank name is not committed, so there is one to go back to.
            Typed::Change if !text.trim().is_empty() => self.draft.name = text.trim().to_owned(),
            Typed::Blur if !self.compact && text.trim().is_empty() => {
                self.fields.name.set(&self.draft.name, window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn url(&mut self, what: Typed, text: String, _: &mut Window, cx: &mut Context<Self>) {
        match what {
            Typed::Change => self.draft.url = text.trim().to_owned(),
            Typed::Enter | Typed::Blur => self.look(false, cx),
        }
        cx.notify();
    }

    fn key(&mut self, what: Typed, text: String, _: &mut Window, cx: &mut Context<Self>) {
        match what {
            Typed::Change => self.draft.key = text,
            Typed::Enter | Typed::Blur => self.look(false, cx),
        }
        cx.notify();
    }

    fn model(&mut self, what: Typed, text: String, _: &mut Window, cx: &mut Context<Self>) {
        if what == Typed::Change {
            // A list is an assist: what was typed is what is sent.
            self.searching = true;
            self.draft.model = text.trim().to_owned();
            if !self.model_open {
                self.open_models(cx);
            }
            cx.notify();
        }
    }

    fn open_models(&mut self, cx: &mut Context<Self>) {
        self.model_open = true;
        self.look(false, cx);
        cx.notify();
    }

    fn close_models(&mut self, cx: &mut Context<Self>) {
        self.searching = false;
        self.model_open = false;
        cx.notify();
    }

    fn concurrency(
        &mut self,
        what: Typed,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match what {
            Typed::Change => {
                if let Some(n) = drafts::clamped(&text, drafts::CONCURRENCY) {
                    self.draft.concurrency = n;
                }
            }
            Typed::Enter | Typed::Blur => {
                let kept = self.draft.concurrency.to_string();
                self.fields.concurrency.set(&kept, window, cx);
            }
        }
        cx.notify();
    }

    /// A count field, where anything that is not a number is no value at all.
    fn count(
        &mut self,
        what: Typed,
        text: &str,
        field: fn(&mut Agent) -> &mut Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if what == Typed::Change {
            *field(&mut self.draft) = drafts::parse_int(text);
            cx.notify();
        }
    }

    fn pick_protocol(&mut self, protocol: String, cx: &mut Context<Self>) {
        if protocol == self.draft.protocol {
            return;
        }
        self.draft.protocol = protocol;
        self.look(false, cx);
        cx.notify();
    }

    fn pick_model(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.fields.model.set(&id, window, cx);
        self.draft.model = id;
        self.close_models(cx);
    }

    fn toggle_call(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.draft.calls.iter().position(|c| c == id) {
            Some(at) => {
                self.draft.calls.remove(at);
            }
            None => self.draft.calls.push(id.to_owned()),
        }
        cx.notify();
    }

    fn protocol_picker(&self, cx: &mut Context<Self>) -> OptionPicker {
        let protocols = &self.store.app.read(cx).protocols;
        let names: Vec<String> = protocols.iter().map(|p| p.name.clone()).collect();
        let current = if self.draft.protocol.is_empty() {
            self.store.app.read(cx).default_protocol()
        } else {
            self.draft.protocol.clone()
        };
        let selected = names.iter().position(|n| *n == current).unwrap_or(0);
        let options = protocols
            .iter()
            .map(|p| Choose::new(p.label.clone()).hint(p.hint.clone()))
            .collect();
        let panel = cx.weak_entity();
        OptionPicker::new("agent-protocol", "Protocol", options, selected).on_pick(
            move |i, _, cx| {
                if let Some(name) = names.get(i) {
                    let name = name.clone();
                    let _ = panel.update(cx, |p, cx| p.pick_protocol(name, cx));
                }
            },
        )
    }

    fn model_field(&self, quiet: bool, cx: &mut Context<Self>) -> gpui::Div {
        let t = cx.theme();
        let (muted, crit) = (t.muted, t.crit);
        let models = self.probe.as_ref().map_or(&[][..], |p| &p.models);
        let value = self.draft.model.as_str();
        let query = if self.searching {
            self.fields.model.text(cx).trim().to_lowercase()
        } else {
            String::new()
        };
        let hits: Vec<_> = models
            .iter()
            .filter(|m| query.is_empty() || m.id.to_lowercase().contains(&query))
            .collect();

        let mut rows = div()
            .id("model-rows")
            .flex()
            .flex_col()
            .max_h(u(248.0))
            .overflow_y_scroll();
        for (i, m) in hits.iter().take(SHOWN).enumerate() {
            let id = m.id.clone();
            let meta = div()
                .flex()
                .items_center()
                .gap(u(8.0))
                .when(m.vision, |d| d.child(Icon::Image.size(14.0).color(muted)))
                .when(m.ctx > 0, |d| {
                    d.child(css::text(12.0, format::k(m.ctx)).text_color(muted))
                });
            rows = rows.child(
                MenuRow::new(("model", i), m.id.clone())
                    .checked(m.id == value)
                    .meta(meta)
                    .on_click(cx.listener(move |p, _, window, cx| {
                        p.pick_model(id.clone(), window, cx);
                    })),
            );
        }
        if hits.is_empty() {
            let why = if !models.is_empty() {
                "Nothing in the list matches what you typed."
            } else if self.checking {
                "Checking the address"
            } else {
                "This address listed no models."
            };
            rows = rows.child(css::muted(12.0, why, cx).px(u(9.0)).py(u(5.25)));
        }
        let panel = cx.weak_entity();
        let picker = Picker::new("agent-model", "Choose from the models this address lists")
            .field(TextField::new(&self.fields.model.state))
            .open(self.model_open)
            .on_open(move |open, _, cx| {
                let _ = panel.update(cx, |p, cx| {
                    if open {
                        p.open_models(cx);
                    } else {
                        p.close_models(cx);
                    }
                });
            })
            .child(rows)
            .when(hits.len() > SHOWN, |p| {
                let more = format!(
                    "{} more. Keep typing to narrow the list.",
                    hits.len() - SHOWN
                );
                p.child(css::muted(12.0, more, cx).px(u(9.0)).py(u(5.25)))
            })
            .child(
                MenuRow::new("model-refresh", "Refresh list")
                    .icon(Icon::ArrowClockwise)
                    .on_click(cx.listener(|p, _, _, cx| p.look(true, cx))),
            );

        let note = |d: gpui::Div, text: String, color| {
            d.child(css::text(12.0, text).mt(u(5.25)).text_color(color))
        };
        let base = div().flex().flex_col().child(picker);
        if self.draft.url.is_empty() {
            return note(base, "Enter an address to list models.".into(), muted);
        }
        if quiet {
            return base;
        }
        if self.checking {
            return base.child(css::waiting("model-check", "Checking the address", cx).mt(u(5.25)));
        }
        let problem = self
            .probe
            .as_ref()
            .map(|p| probe_message(p, !self.draft.key.is_empty()))
            .unwrap_or_default();
        if !problem.is_empty() {
            return note(base, problem, crit);
        }
        if !value.is_empty() && !models.is_empty() && !models.iter().any(|m| m.id == value) {
            return note(
                base,
                "That id is not in the list, and it is sent as typed.".into(),
                muted,
            );
        }
        base
    }

    fn compact_form(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let labeled = |label: &'static str, field: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(u(5.25))
                .child(Label::new(label))
                .child(field)
        };
        let field = |name: &'static str, line: &Line| {
            css::named(name, TextField::new(&line.state)).into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(u(17.5))
            .child(labeled(
                "Name",
                field("agents.field:name", &self.fields.name),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(14.0))
                    .child(labeled(
                        "Address",
                        field("agents.field:url", &self.fields.url),
                    ))
                    .child(labeled(
                        "API key",
                        field("agents.field:key", &self.fields.key),
                    ))
                    .child(labeled(
                        "Protocol",
                        self.protocol_picker(cx).into_any_element(),
                    ))
                    .child(labeled(
                        "Model",
                        self.model_field(false, cx).into_any_element(),
                    )),
            )
    }

    fn switch_row(
        &self,
        id: &'static str,
        title: &'static str,
        sub: &'static str,
        on: bool,
        set: fn(&mut Agent, bool),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let panel = cx.weak_entity();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(u(21.0))
            .child(css::titled(
                css::text(13.0, title),
                css::muted(12.0, sub, cx),
            ))
            .child(Switch::new(id, on, title).on_change(move |v, _, cx| {
                let _ = panel.update(cx, |p, cx| {
                    set(&mut p.draft, v);
                    cx.notify();
                });
            }))
    }

    fn delegation(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let agents: Vec<(String, String, bool)> = self
            .store
            .app
            .read(cx)
            .agents
            .iter()
            .map(|a| (a.id.clone(), a.name.clone(), a.enabled))
            .collect();
        self.chips.retain(|c| agents.iter().any(|a| a.0 == c.0));
        for (id, _, _) in &agents {
            if !self.chips.iter().any(|c| &c.0 == id) {
                self.chips
                    .push((id.clone(), cx.focus_handle().tab_stop(true)));
            }
        }
        let t = cx.theme();
        let (brand, on_dark, line, surface, ink, accent) =
            (t.brand, t.on_dark, t.border, t.surface, t.text_2, t.accent);
        let enabled = self.draft.enabled;
        let count = self.draft.calls.len();
        let summary = match count {
            0 => "Answers the person only".to_owned(),
            1 => "Can hand work to 1 agent".to_owned(),
            n => format!("Can hand work to {n} agents"),
        };
        let cells = agents
            .into_iter()
            .map(|(id, name, other)| {
                let on = self.draft.calls.contains(&id);
                let focus = self
                    .chips
                    .iter()
                    .find(|c| c.0 == id)
                    .map(|c| c.1.clone())
                    .unwrap_or_else(|| cx.focus_handle());
                let live = enabled && other;
                let ringed = focus_visible(&focus, window);
                let chip = div()
                    .id(gpui::ElementId::Name(format!("call-{id}").into()))
                    .relative()
                    .px(u(10.5))
                    .py(u(5.25))
                    .rounded_full()
                    .border(u(1.0))
                    .border_color(if on { brand } else { line })
                    .bg(if on { brand } else { surface })
                    .text_color(if on { on_dark } else { ink })
                    .when(!other, |d| d.group_opacity(0.45))
                    .child(css::text(12.0, name).truncate())
                    .when(live, |d| {
                        d.track_focus(&focus)
                            .cursor_pointer()
                            .on_click(cx.listener(move |p, _, _, cx| p.toggle_call(&id, cx)))
                    })
                    .when(ringed, |d| d.child(focus_ring(accent, 14.0, 1.0)));
                div().child(chip)
            })
            .collect();
        css::field_card(cx)
            .when(!enabled, |d| d.group_opacity(0.45))
            .child(css::head_row(
                css::head("Delegation"),
                css::muted(12.0, summary, cx),
            ))
            .child(css::spaced_grid(4, 7.0, cells))
    }

    fn slider(&self, sample: Sample, cx: &mut Context<Self>) -> SamplingSlider {
        let (field, label, hint) = sample.words();
        let steps = sample.steps();
        let index = match self.drag {
            Some((s, i)) if s == sample => i,
            _ => derived::step_index(&steps, sample.get(&self.draft)),
        };
        let shown = steps.get(index).copied().flatten();
        let value = match shown {
            None => "Auto".to_owned(),
            Some(v) if v.fract() == 0.0 => format!("{v:.0}"),
            Some(v) => format!("{v:.2}"),
        };
        let (moved, let_go) = (cx.weak_entity(), cx.weak_entity());
        let slider = Slider::new(field, steps.len(), index, label)
            .on_change(move |i, _, cx| {
                let _ = moved.update(cx, |p, cx| {
                    p.drag = Some((sample, i));
                    cx.notify();
                });
            })
            .on_commit(move |i, _, cx| {
                let v = steps.get(i).copied().flatten();
                let _ = let_go.update(cx, |p, cx| {
                    p.drag = None;
                    sample.put(&mut p.draft, v);
                    cx.notify();
                });
            });
        SamplingSlider::new(slider, label, value, hint)
    }

    fn sampling(&self, cx: &mut Context<Self>) -> gpui::Div {
        let sent: Vec<String> = self
            .store
            .app
            .read(cx)
            .protocols
            .iter()
            .find(|p| p.name == self.draft.protocol)
            .map(|p| p.sampling.clone())
            .unwrap_or_default();
        let takes = |field: &str| sent.iter().any(|s| s == field);
        let hair = cx.theme().hair;
        let note = if sent.is_empty() {
            "Not supported by this protocol"
        } else {
            "Auto leaves the value to the model server"
        };
        let bars: Vec<gpui::Div> = [
            Sample::Temperature,
            Sample::TopP,
            Sample::TopK,
            Sample::RepeatPenalty,
        ]
        .into_iter()
        .filter(|s| takes(s.words().0))
        .map(|s| div().child(self.slider(s, cx)))
        .collect();
        css::field_card(cx)
            .child(css::head_row(
                css::head("Sampling"),
                css::muted(12.0, note, cx),
            ))
            .when(!bars.is_empty(), |d| {
                let mut rows = div()
                    .flex()
                    .flex_col()
                    .gap(u(14.0))
                    .pt(u(10.5))
                    .border_t(u(1.0))
                    .border_color(hair);
                let mut bars = bars.into_iter().peekable();
                while bars.peek().is_some() {
                    let cell = |d: Option<gpui::Div>| {
                        d.unwrap_or_else(div)
                            .flex_1()
                            .flex_basis(px(0.0))
                            .min_w(px(0.0))
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .gap(u(21.0))
                            .child(cell(bars.next()))
                            .child(cell(bars.next())),
                    );
                }
                d.child(rows)
            })
            .when(takes("seed"), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(u(21.0))
                        .pt(u(10.5))
                        .border_t(u(1.0))
                        .border_color(hair)
                        .child(css::titled(
                            css::text(13.0, "Seed"),
                            css::muted(12.0, "The same seed repeats the same reply.", cx),
                        ))
                        .child(
                            div()
                                .w(u(168.0))
                                .flex_shrink_0()
                                .child(TextField::new(&self.fields.seed.state)),
                        ),
                )
            })
    }

    fn full_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let hair = cx.theme().hair;
        let muted = cx.theme().muted;
        let enabled = css::field_card(cx).child(self.switch_row(
            "agent-enabled",
            "Enabled",
            "A disabled agent keeps its settings but does not answer or take work.",
            self.draft.enabled,
            |a, v| a.enabled = v,
            cx,
        ));
        let delegation = self.delegation(window, cx);

        let connection = css::field_card(cx)
            .child(css::head("Connection"))
            .child(css::labeled(
                "Name",
                css::named("agents.field:name", TextField::new(&self.fields.name.state)),
                None,
                cx,
            ))
            .child(css::grid(
                2,
                vec![
                    css::labeled(
                        "Address",
                        css::named("agents.field:url", TextField::new(&self.fields.url.state)),
                        None,
                        cx,
                    ),
                    css::labeled(
                        "API key",
                        css::named("agents.field:key", TextField::new(&self.fields.key.state)),
                        None,
                        cx,
                    ),
                ],
            ))
            .child(css::labeled("Protocol", self.protocol_picker(cx), None, cx))
            .child(css::labeled("Model", self.model_field(true, cx), None, cx));

        let model = self
            .probe
            .as_ref()
            .and_then(|p| p.models.iter().find(|m| m.id == self.draft.model));
        let efforts = format::effort_choices(model, self.draft.effort.as_str());
        let selected = efforts
            .iter()
            .position(|e| *e == self.draft.effort)
            .unwrap_or(0);
        let options = efforts
            .iter()
            .map(|e| {
                Choose::new(format::effort_label(e.as_str()))
                    .hint(format::effort_note(model, e.as_str()))
            })
            .collect();
        let reported = model.map_or(0, |m| m.ctx);
        let panel = cx.weak_entity();
        let effort = OptionPicker::new("agent-effort", "Effort", options, selected)
            .inline()
            .on_pick(move |i, _, cx| {
                if let Some(level) = efforts.get(i) {
                    let level = level.clone();
                    let _ = panel.update(cx, |p, cx| {
                        p.draft.effort = level;
                        cx.notify();
                    });
                }
            });
        let thinking = css::field_card(cx)
            .child(css::head_row(css::head("Thinking"), effort))
            .child(
                self.switch_row(
                    "agent-preserve",
                    "Preserve reasoning",
                    "Keep thinking from earlier turns in the prompt.",
                    self.draft.preserve_reasoning,
                    |a, v| a.preserve_reasoning = v,
                    cx,
                )
                .pt(u(10.5))
                .border_t(u(1.0))
                .border_color(hair),
            );

        let below = |d: gpui::Div| d.mt(u(-3.5));
        let concurrency = css::field_card(cx)
            .child(css::head_row(
                css::head("Concurrency"),
                div()
                    .w(u(168.0))
                    .flex_shrink_0()
                    .child(TextField::new(&self.fields.concurrency.state)),
            ))
            .child(below(css::muted(
                12.0,
                format!(
                    "How many tasks this agent runs at once, up to {}. Its own conversation \
                     counts, so an agent set to one never takes work from itself.",
                    drafts::MAX_CONCURRENCY
                ),
                cx,
            )));

        let window_hint = if reported > 0 {
            format::k(reported)
        } else {
            "No limit".to_owned()
        };
        self.fields
            .max_context
            .state
            .update(cx, |s, cx| s.set_placeholder(window_hint, window, cx));
        let limit = |label: &'static str, line: &Line| {
            div()
                .flex()
                .flex_col()
                .gap(u(5.25))
                .child(css::text(13.0, label))
                .child(TextField::new(&line.state))
        };
        let limits = css::field_card(cx)
            .child(css::head("Limits"))
            .child(css::grid(
                2,
                vec![
                    limit("Max output tokens", &self.fields.max_tokens),
                    limit("Max context", &self.fields.max_context),
                ],
            ))
            .child(below(css::muted(
                12.0,
                "Max context is what the meter and automatic compaction measure against. Empty \
                 takes what the model server reports, and a server that reports nothing has no \
                 limit.",
                cx,
            )));

        let counted = |title: &'static str, now: usize, limit: usize| {
            css::head_row(
                css::head(title),
                css::text(12.0, format!("{now} / {limit}"))
                    .text_color(muted)
                    .mono(cx),
            )
        };
        let purpose = css::field_card(cx)
            .gap(u(8.75))
            .child(counted(
                "What it is for",
                units(&self.fields.description.text(cx)),
                drafts::MAX_DESCRIPTION,
            ))
            .child(below(css::muted(
                12.0,
                "One line, read by the agents that may hand this one work. Empty takes the first \
                 line of the instructions below.",
                cx,
            )))
            .child(TextField::new(&self.fields.description.state));
        let extra = css::field_card(cx)
            .gap(u(8.75))
            .child(counted(
                "Extra instructions",
                units(&self.fields.instructions.text(cx)),
                drafts::MAX_INSTRUCTIONS,
            ))
            .child(below(css::muted(
                12.0,
                "Added to the end of the built-in system prompt.",
                cx,
            )))
            .child(
                self.fields
                    .instructions
                    .boxed(false, 20.8, window, cx)
                    .h(u(112.0)),
            );

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(u(12.25))
            .child(enabled)
            .child(delegation)
            .child(connection)
            .child(thinking)
            .child(concurrency)
            .child(self.sampling(cx))
            .child(limits)
            .child(purpose)
            .child(extra)
    }
}

/// What to say about a reading, empty when it lists models.
pub(crate) fn probe_message(p: &Probe, has_key: bool) -> String {
    format::probe_message(
        p.models.len(),
        &p.detect_kind,
        &p.detect_error,
        &p.models_kind,
        &p.models_error,
        has_key,
    )
}

impl Render for AgentPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.compact {
            self.compact_form(cx)
        } else {
            self.full_form(window, cx)
        }
    }
}
