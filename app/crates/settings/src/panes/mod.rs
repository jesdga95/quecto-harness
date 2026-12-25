//! The settings dialog: one draft across six panes, written on Save.

mod general;
mod memory;
mod permissions;
mod projects;
mod search;
mod tools;

use client::protocol::{SearchAccountPatch, SearchPatch};
use client::{Config, SearchConfig};
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    Styled, Subscription, Window, div, point, px,
};
use state::{Store, drafts};
use ui::{Button, Icon, RailGroup, RailRow, SplitDialog, Variant};

use crate::{css, leave};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pane {
    General,
    Memory,
    Permissions,
    Tools,
    Search,
    Projects,
}

impl Pane {
    /// The list's order, grouped as a narrow window labels it.
    const GROUPS: [(&str, &[Pane]); 2] = [
        (
            "Harness",
            &[Pane::General, Pane::Memory, Pane::Tools, Pane::Search],
        ),
        ("Access", &[Pane::Permissions, Pane::Projects]),
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Pane::General => "general",
            Pane::Memory => "memory",
            Pane::Permissions => "permissions",
            Pane::Tools => "tools",
            Pane::Search => "search",
            Pane::Projects => "projects",
        }
    }

    fn named(id: &str) -> Pane {
        Self::GROUPS
            .iter()
            .flat_map(|g| g.1)
            .copied()
            .find(|p| p.id() == id)
            .unwrap_or(Pane::General)
    }

    fn words(self) -> (&'static str, &'static str) {
        match self {
            Pane::General => (
                "General",
                "How the harness listens, runs commands and spends its context.",
            ),
            Pane::Memory => ("Memory", "Notes every new conversation starts with."),
            Pane::Permissions => ("Permissions", "What a tool call may do before it is shown."),
            Pane::Tools => (
                "Tools",
                "Which tools the model can reach for, in every session.",
            ),
            Pane::Search => ("Search", "Where a web search goes, and what it may cost."),
            Pane::Projects => ("Projects", "The folders the harness works in."),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Pane::General => Icon::Sliders,
            Pane::Memory => Icon::NotePencil,
            Pane::Permissions => Icon::ShieldCheck,
            Pane::Tools => Icon::Wrench,
            Pane::Search => Icon::MagnifyingGlass,
            Pane::Projects => Icon::FolderOpen,
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Draft {
    pub config: Config,
    pub search: SearchConfig,
}

/// The fields of the pane on screen, made afresh on each visit.
enum View {
    General(general::Fields),
    Memory(memory::View),
    Permissions,
    Tools(tools::View),
    Search(search::View),
    Projects,
}

pub struct SettingsDialog {
    store: Store,
    pane: Pane,
    /// A narrow window shows the list.
    listing: bool,
    view: Option<View>,
    draft: Draft,
    /// What the harness holds, as the dialog last knew it.
    stored: Draft,
    /// Read after the dialog opens.
    notes: Option<Vec<String>>,
    held: Option<Vec<String>>,
    /// Why memory.md could not be read. Saving then writes over it.
    problem: String,
    saving: bool,
    scroll: ScrollHandle,
    _app: Subscription,
}

fn seed(store: &Store, cx: &App) -> Draft {
    let app = store.app.read(cx);
    let config = app.config.clone().unwrap_or_else(|| Config {
        listen: String::new(),
        agent: String::new(),
        permissions: client::protocol::PermMode::Ask,
        toolset: client::protocol::Toolset::Full,
        tools: Vec::new(),
        compact_at: 0.8,
        max_tool_calls: 50,
        subagent_wait: false,
        shell: "/bin/sh".into(),
        command_timeout_s: 120,
        background_after_s: 30,
        output_limit_bytes: 16384,
        projects: Vec::new(),
    });
    let search = app.search.clone().unwrap_or_else(|| SearchConfig {
        provider: String::new(),
        paused: false,
        max_hits: 10,
        max_chars: 4000,
        timeout_s: 20,
        providers: Vec::new(),
        known: Vec::new(),
        ready: false,
    });
    Draft { config, search }
}

fn search_patch(s: &SearchConfig) -> SearchPatch {
    SearchPatch {
        provider: Some(s.provider.clone()),
        paused: Some(s.paused),
        max_hits: Some(s.max_hits),
        max_chars: Some(s.max_chars),
        timeout_s: Some(s.timeout_s),
        providers: Some(
            s.providers
                .iter()
                .map(|p| SearchAccountPatch {
                    name: Some(p.name.clone()),
                    url: Some(p.url.clone()),
                    key: Some(p.key.clone()),
                })
                .collect(),
        ),
    }
}

impl SettingsDialog {
    pub fn new(store: Store, pane: &str, cx: &mut Context<Self>) -> Self {
        let draft = seed(&store, cx);
        let app = cx.observe(&store.app, |_, _, cx| cx.notify());
        let memory = store.load_memory(cx);
        cx.spawn(async move |this, cx| {
            let got = memory.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                if let Some(memory) = got {
                    this.notes = Some(memory.notes.clone());
                    this.held = Some(memory.notes);
                    this.problem = memory.problem.unwrap_or_default();
                    // The pane on screen was made before the notes arrived.
                    if matches!(this.view, Some(View::Memory(_))) {
                        this.view = None;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        Self {
            store,
            pane: Pane::named(pane),
            listing: true,
            view: None,
            stored: draft.clone(),
            draft,
            notes: None,
            held: None,
            problem: String::new(),
            saving: false,
            scroll: ScrollHandle::new(),
            _app: app,
        }
    }

    fn notes_dirty(&self) -> bool {
        self.notes != self.held
    }

    fn dirty(&self) -> bool {
        self.notes_dirty() || self.draft != self.stored
    }

    /// Takes in what is typed but not yet part of the draft.
    fn flush(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_note(window, cx);
    }

    fn choose(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = false;
        if pane != self.pane {
            self.flush(window, cx);
            self.pane = pane;
            self.view = None;
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// Runs `then` once it is alright to leave with the draft as it stands.
    fn let_go(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.flush(window, cx);
        if !self.dirty() {
            return then(self, window, cx);
        }
        leave::ask(
            "Discard settings changes?",
            "What was typed is not saved.",
            "Discard",
            window,
            cx,
            then,
        );
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go(window, cx, |this, _, cx| {
            this.store.app.update(cx, |a, cx| {
                a.settings_at.clear();
                cx.notify();
            });
        });
    }

    /// Leaves for a dialog of records, which keeps its own drafts.
    pub(crate) fn manage(&mut self, mcp: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go(window, cx, move |this, _, cx| {
            let pane = this.pane.id();
            this.store.app.update(cx, |a, cx| {
                a.back_to_settings = pane.to_owned();
                if mcp {
                    a.mcp_open = true;
                } else {
                    a.agents_open = true;
                }
                a.settings_at.clear();
                cx.notify();
            });
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush(window, cx);
        if !self.dirty() || self.saving {
            return;
        }
        self.saving = true;
        let patch = drafts::config_patch(&self.draft.config, &self.stored.config);
        let config = (patch != Default::default()).then_some(patch);
        let search =
            (self.draft.search != self.stored.search).then(|| search_patch(&self.draft.search));
        let memory = self
            .notes_dirty()
            .then(|| self.held.clone().zip(self.notes.clone()))
            .flatten();
        let replace = !self.problem.is_empty();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            if let Some((held, notes)) = memory {
                let reply = cx.update(|cx| store.save_memory(held, notes, replace, cx));
                if let Ok(Ok(saved)) = reply.await {
                    let _ = this.update(cx, |this, cx| {
                        this.notes = Some(saved.clone());
                        this.held = Some(saved);
                        this.problem.clear();
                        this.view = None;
                        cx.notify();
                    });
                }
            }
            let (config, search) = cx.update(|cx| {
                (
                    config.map(|p| store.save_config(p, cx)),
                    search.map(|p| store.save_search(p, cx)),
                )
            });
            let mut written = true;
            if let Some(reply) = config {
                written &= matches!(reply.await, Ok(Ok(())));
            }
            if let Some(reply) = search {
                written &= matches!(reply.await, Ok(Ok(())));
            }
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                // The answer is what the harness holds now. A refused write
                // keeps the draft, so it can be saved again.
                let now = seed(&this.store, cx);
                if written {
                    this.draft = now.clone();
                    if matches!(this.pane, Pane::General | Pane::Search) {
                        this.view = None;
                    }
                }
                this.stored = now;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn make_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> View {
        match self.pane {
            Pane::General => View::General(general::Fields::new(&self.draft.config, window, cx)),
            Pane::Memory => View::Memory(memory::View::new(self.notes.as_deref(), window, cx)),
            Pane::Permissions => View::Permissions,
            Pane::Tools => View::Tools(tools::View::new(&self.store, cx)),
            Pane::Search => View::Search(search::View::new(&self.draft.search, window, cx)),
            Pane::Projects => View::Projects,
        }
    }

    fn groups(&self, cx: &mut Context<Self>) -> Vec<RailGroup> {
        Pane::GROUPS
            .iter()
            .map(|(name, panes)| {
                RailGroup::new()
                    .label(*name)
                    .children(panes.iter().map(|&pane| {
                        let (label, line) = pane.words();
                        let this = cx.weak_entity();
                        RailRow::new(pane.id(), label)
                            .subtitle(line)
                            .icon(pane.icon())
                            .warn(pane == Pane::Permissions)
                            .active(pane == self.pane)
                            .selector(format!("settings.pane:{}", pane.id()))
                            .on_click(move |window, cx| {
                                let _ = this.update(cx, |d, cx| d.choose(pane, window, cx));
                            })
                    }))
            })
            .collect()
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.view.is_none() {
            self.view = Some(self.make_view(window, cx));
        }
        self.follow_provider(window, cx);
        let narrow = css::narrow(window, cx);
        let (title, line) = self.pane.words();
        let body: AnyElement = match self.pane {
            Pane::Memory => self.memory_body(cx),
            pane => {
                let cards = match pane {
                    Pane::General => self.general_cards(cx),
                    Pane::Permissions => self.permission_cards(cx),
                    Pane::Tools => self.tool_cards(window, cx),
                    Pane::Search => self.search_cards(cx),
                    _ => self.project_cards(cx),
                };
                css::detail_body("settings-body", &self.scroll, cards, cx).into_any_element()
            }
        };
        let footer = css::footer(narrow, cx).child(css::named(
            "settings.save",
            Button::new("settings-save")
                .variant(Variant::Primary)
                .label(if self.saving { "Saving" } else { "Save" })
                .disabled(!self.dirty() || self.saving)
                .on_click(cx.listener(|d, _, w, cx| d.save(w, cx))),
        ));
        let detail = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .debug_selector(|| "settings.detail".into())
            .child(css::detail_head(title, line, cx))
            .child(body)
            .child(footer);

        let this = cx.weak_entity();
        let close = this.clone();
        let mut dialog =
            SplitDialog::new("settings", "Settings", "Settings", detail, move |w, cx| {
                let _ = close.update(cx, |d, cx| d.close(w, cx));
            })
            .listing(self.listing, move |_, cx| {
                let _ = this.update(cx, |d, cx| {
                    d.listing = true;
                    cx.notify();
                });
            });
        for group in self.groups(cx) {
            dialog = dialog.rail(group);
        }
        dialog
    }
}
