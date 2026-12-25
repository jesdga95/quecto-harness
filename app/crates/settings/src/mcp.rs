//! The MCP servers beside the one being edited. The list is written whole on
//! Save.

use client::protocol::{McpProbe, McpServer, McpServerRecord, McpState, McpTool};
use gpui::{
    AnyElement, Context, ElementId, IntoElement, ParentElement, Render, ScrollHandle, Styled,
    Subscription, Window, div, point, prelude::FluentBuilder, px,
};
use state::{Store, drafts};
use theme::{ActiveTheme, FontExt, u};
use ui::{
    Button, Choose, EmptyState, Icon, IconButton, OptionPicker, RailRow, SplitDialog, Switch,
    TextField, Variant,
};

use crate::fields::{Area, Line, Typed};
use crate::{css, leave};

#[derive(Clone, Copy)]
enum Field {
    Name,
    Command,
    Args,
    Cwd,
    Env,
    Url,
    Headers,
    Timeout,
    Paste,
    Filter,
}

struct Form {
    name: Line,
    command: Line,
    args: Area,
    cwd: Line,
    env: Area,
    url: Line,
    headers: Area,
    timeout: Line,
    paste: Area,
    filter: Line,
}

fn pairs(map: &std::collections::BTreeMap<String, String>, sep: &str) -> String {
    let lines: Vec<String> = map.iter().map(|(k, v)| format!("{k}{sep}{v}")).collect();
    lines.join("\n")
}

fn blank() -> McpServerRecord {
    McpServerRecord {
        enabled: Some(true),
        transport: "stdio".into(),
        ..Default::default()
    }
}

/// Where a server is: its address, or the command it is started with.
fn target(transport: &str, url: &str, command: &str, args: &[String]) -> String {
    if transport == "http" {
        url.to_owned()
    } else if command.is_empty() {
        String::new()
    } else {
        std::iter::once(command)
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The word on a server's row, for the states worth reading at a glance.
fn rail_word(s: &McpServer) -> &'static str {
    if !s.enabled.unwrap_or(true) {
        "Off"
    } else if !s.problem.is_empty() {
        "Cannot run"
    } else if s.state == McpState::Running {
        "Running"
    } else if s.state == McpState::Failed {
        "Failed"
    } else {
        ""
    }
}

fn state_line(s: Option<&McpServer>) -> String {
    let Some(s) = s else {
        return "Not saved".into();
    };
    if !s.enabled.unwrap_or(true) {
        return "Off".into();
    }
    if !s.problem.is_empty() {
        return "Cannot run".into();
    }
    match s.state {
        McpState::Running if s.running > 1 => format!("Running in {} projects", s.running),
        McpState::Running => "Running".into(),
        McpState::Starting => "Starting".into(),
        McpState::Failed => "Failed".into(),
        _ => "Starts with the next turn".into(),
    }
}

pub struct McpDialog {
    store: Store,
    /// The saved server on screen, by name.
    chosen: String,
    /// A new server that is not saved yet.
    fresh: bool,
    draft: Option<McpServerRecord>,
    form: Option<Form>,
    saving: bool,
    testing: bool,
    probe: Option<McpProbe>,
    paste_error: &'static str,
    /// A narrow window shows the list.
    listing: bool,
    scroll: ScrollHandle,
    _app: Subscription,
}

impl McpDialog {
    pub fn new(store: Store, cx: &mut Context<Self>) -> Self {
        let app = cx.observe(&store.app, |_, _, cx| cx.notify());
        store.load_mcp(cx);
        Self {
            store,
            chosen: String::new(),
            fresh: false,
            draft: None,
            form: None,
            saving: false,
            testing: false,
            probe: None,
            paste_error: "",
            listing: true,
            scroll: ScrollHandle::new(),
            _app: app,
        }
    }

    fn stored<'a>(&self, cx: &'a gpui::App) -> Option<&'a McpServer> {
        if self.fresh {
            return None;
        }
        let all = &self.store.app.read(cx).mcp;
        all.iter()
            .find(|s| s.name == self.chosen)
            .or_else(|| all.first())
    }

    pub(crate) fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn dirty(&self, cx: &gpui::App) -> bool {
        let Some(draft) = &self.draft else {
            return false;
        };
        if self.fresh {
            return *draft != blank();
        }
        self.stored(cx)
            .is_some_and(|s| *draft != drafts::mcp_record(s))
    }

    fn form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let mut line = |field: Field, hint: &str, window: &mut Window| {
            Line::new(
                hint,
                "",
                window,
                cx,
                move |this: &mut Self, what, text, window, cx| {
                    this.typed(field, what, &text, window, cx);
                },
            )
        };
        let name = line(Field::Name, "blender", window);
        let command = line(Field::Command, "uvx", window);
        let cwd = line(Field::Cwd, "The harness's own", window);
        let url = line(Field::Url, "http://127.0.0.1:3845/mcp", window);
        let timeout = line(Field::Timeout, "Command timeout", window);
        let filter = line(Field::Filter, "Filter tools", window);
        let mut area = |field: Field, hint: &str, rows: usize, window: &mut Window| {
            Area::new(
                hint,
                "",
                (rows, 8),
                false,
                window,
                cx,
                move |this: &mut Self, what, text, window, cx| {
                    this.typed(field, what, &text, window, cx);
                },
            )
        };
        Form {
            name,
            command,
            cwd,
            url,
            timeout,
            filter,
            args: area(Field::Args, "", 3, window),
            env: area(Field::Env, "TOKEN=…", 3, window),
            headers: area(Field::Headers, "Authorization: Bearer …", 3, window),
            paste: area(
                Field::Paste,
                "{ \"mcpServers\": { \"name\": { \"command\": \"…\", \"args\": [\"…\"] } } }",
                4,
                window,
            ),
        }
    }

    /// Fills the fields from a record. Typing never refills them.
    fn show(&mut self, record: McpServerRecord, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_none() {
            self.form = Some(self.form(window, cx));
        }
        if let Some(f) = &self.form {
            f.name.set(&record.name, window, cx);
            f.command.set(&record.command, window, cx);
            f.args.set(&record.args.join("\n"), window, cx);
            f.cwd.set(&record.cwd, window, cx);
            f.env.set(&pairs(&record.env, "="), window, cx);
            f.url.set(&record.url, window, cx);
            f.headers.set(&pairs(&record.headers, ": "), window, cx);
            let timeout = if record.timeout_s == 0 {
                String::new()
            } else {
                record.timeout_s.to_string()
            };
            f.timeout.set(&timeout, window, cx);
            f.paste.set("", window, cx);
            f.filter.set("", window, cx);
        }
        self.draft = Some(record);
        self.probe = None;
        self.paste_error = "";
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    /// The draft follows the list until a server is picked, made or pasted.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fresh || (self.draft.is_some() && !self.chosen.is_empty()) {
            return;
        }
        if let Some(s) = self.stored(cx) {
            let record = drafts::mcp_record(s);
            self.chosen.clone_from(&record.name);
            self.show(record, window, cx);
        }
    }

    /// An edit other than allow or offer marks makes the last test stale.
    fn edit(&mut self, change: impl FnOnce(&mut McpServerRecord), cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            change(draft);
            self.probe = None;
            cx.notify();
        }
    }

    fn typed(
        &mut self,
        field: Field,
        what: Typed,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if what != Typed::Change {
            return;
        }
        match field {
            Field::Name => self.edit(|d| d.name = text.trim().to_owned(), cx),
            Field::Command => self.edit(|d| d.command = text.trim().to_owned(), cx),
            Field::Args => self.edit(|d| d.args = drafts::parse_lines(text), cx),
            Field::Cwd => self.edit(|d| d.cwd = text.trim().to_owned(), cx),
            Field::Env => self.edit(|d| d.env = drafts::parse_pairs(text, '='), cx),
            Field::Url => self.edit(|d| d.url = text.trim().to_owned(), cx),
            Field::Headers => self.edit(|d| d.headers = drafts::parse_pairs(text, ':'), cx),
            Field::Timeout => {
                let seconds = drafts::clamped(text, drafts::MCP_TIMEOUT).unwrap_or(0);
                self.edit(|d| d.timeout_s = seconds, cx);
            }
            Field::Paste => self.pasted(text, window, cx),
            Field::Filter => cx.notify(),
        }
    }

    /// One server fills the form; several are saved together.
    fn pasted(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_error = "";
        cx.notify();
        if text.trim().is_empty() {
            return;
        }
        let mut found = match drafts::pasted_servers(text) {
            Ok(found) => found,
            Err(why) => {
                self.paste_error = why;
                return;
            }
        };
        if found.len() == 1 {
            self.show(found.remove(0), window, cx);
            return;
        }
        let first = found[0].name.clone();
        let mut list: Vec<McpServerRecord> = self
            .store
            .app
            .read(cx)
            .mcp
            .iter()
            .filter(|s| !found.iter().any(|f| f.name == s.name))
            .map(drafts::mcp_record)
            .collect();
        list.extend(found);
        self.write(list, first, window, cx);
    }

    /// Writes the whole list and then shows `name`.
    fn write(
        &mut self,
        list: Vec<McpServerRecord>,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saving = true;
        let reply = self.store.save_mcp(list, cx);
        cx.spawn_in(window, async move |this, cx| {
            let saved = reply.await.ok().and_then(Result::ok);
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                if let Some(saved) = saved {
                    this.fresh = false;
                    this.chosen.clone_from(&name);
                    this.draft = None;
                    if let Some(back) = saved.iter().find(|s| s.name == name) {
                        this.show(drafts::mcp_record(back), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
        let title = if self.fresh {
            "Discard the new server?".to_owned()
        } else {
            let name = self.stored(cx).map(|s| s.name.as_str()).unwrap_or_default();
            format!("Discard changes to {name}?")
        };
        leave::ask(
            title,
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
                a.mcp_open = false;
                cx.notify();
            });
        });
    }

    fn select(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = false;
        if !self.fresh && self.stored(cx).is_some_and(|s| s.name == name) {
            cx.notify();
            return;
        }
        self.let_go(window, cx, move |this, window, cx| {
            let found = this.store.app.read(cx).mcp.iter().find(|s| s.name == name);
            if let Some(record) = found.map(drafts::mcp_record) {
                this.fresh = false;
                this.chosen = name;
                this.show(record, window, cx);
            }
        });
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = false;
        cx.notify();
        if self.fresh {
            return;
        }
        self.let_go(window, cx, |this, window, cx| {
            this.fresh = true;
            this.show(blank(), window, cx);
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mine) = self.draft.clone() else {
            return;
        };
        if self.saving || !drafts::can_save_mcp(&mine) {
            return;
        }
        let old = self.stored(cx).map(|s| s.name.clone());
        let mut list: Vec<McpServerRecord> = self
            .store
            .app
            .read(cx)
            .mcp
            .iter()
            .filter(|s| Some(&s.name) != old.as_ref())
            .map(drafts::mcp_record)
            .collect();
        let name = mine.name.clone();
        list.push(mine);
        self.write(list, name, window, cx);
    }

    /// Delete for a saved server, discard for a new one.
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fresh {
            self.let_go(window, cx, |this, _, cx| {
                this.fresh = false;
                this.chosen.clear();
                this.draft = None;
                cx.notify();
            });
            return;
        }
        let Some(gone) = self.stored(cx).map(|s| s.name.clone()) else {
            return;
        };
        leave::ask(
            format!("Delete {gone}?"),
            "Its tools leave every turn, and a running instance stops.",
            "Delete",
            window,
            cx,
            move |this, _, cx| {
                let list = this
                    .store
                    .app
                    .read(cx)
                    .mcp
                    .iter()
                    .filter(|s| s.name != gone)
                    .map(drafts::mcp_record)
                    .collect();
                let reply = this.store.save_mcp(list, cx);
                cx.spawn(async move |this, cx| {
                    if matches!(reply.await, Ok(Ok(_))) {
                        let _ = this.update(cx, |this, cx| {
                            this.chosen.clear();
                            this.draft = None;
                            cx.notify();
                        });
                    }
                })
                .detach();
            },
        );
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.clone() else {
            return;
        };
        if self.testing {
            return;
        }
        self.testing = true;
        self.probe = None;
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        let reply = self.store.probe_mcp(draft, cx);
        cx.spawn(async move |this, cx| {
            let got = reply.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                this.testing = false;
                this.probe = Some(got.unwrap_or_else(|| McpProbe {
                    ok: false,
                    error: "The test did not run.".into(),
                    ..Default::default()
                }));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn status_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stored = self.stored(cx);
        let problem = stored.map(|s| s.problem.clone()).unwrap_or_default();
        let error = stored.map(|s| s.error.clone()).unwrap_or_default();
        if problem.is_empty() && !self.testing && self.probe.is_none() && error.is_empty() {
            return None;
        }
        let t = cx.theme();
        let (crit, ok, muted) = (t.crit, t.ok, t.muted);
        let line = |text: String, color| css::text(12.0, text).text_color(color);
        let mut card = css::field_card(cx).gap(u(5.25));
        if !problem.is_empty() {
            card = card.child(line(problem, crit));
        }
        if self.testing {
            card = card.child(css::waiting("mcp-test", "Starting the server", cx));
        } else if let Some(probe) = &self.probe {
            if probe.ok {
                let server = probe.server.as_ref();
                let mut name = server.map(|s| s.name.clone()).unwrap_or_default();
                if name.is_empty() {
                    name = self
                        .draft
                        .as_ref()
                        .map(|d| d.name.clone())
                        .unwrap_or_default();
                }
                let version = server.map(|s| s.version.clone()).unwrap_or_default();
                if !version.is_empty() {
                    name = format!("{name} {version}");
                }
                let n = probe.tools.as_ref().map_or(0, Vec::len);
                let s = if n == 1 { "" } else { "s" };
                card = card.child(line(format!("Started {name}, {n} tool{s}."), ok));
                for note in probe.notes.iter().flatten() {
                    card = card.child(line(note.clone(), muted));
                }
            } else {
                card = card.child(line(probe.error.clone(), crit));
            }
        } else if !error.is_empty() {
            card = card.child(line(error, crit));
        }
        Some(card.into_any_element())
    }

    fn switch_row(
        id: &'static str,
        title: &'static str,
        sub: &'static str,
        on: bool,
        change: impl Fn(&mut McpServerRecord, bool) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let this = cx.weak_entity();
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
                let change = change.clone();
                let _ = this.update(cx, |d, cx| d.edit(|r| change(r, v), cx));
            }))
    }

    fn settings_card(
        &self,
        draft: &McpServerRecord,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(f) = &self.form else {
            return div().into_any_element();
        };
        let hint = |s: &'static str| Some(s.into());
        let line = |name: &'static str, line: &Line| css::named(name, TextField::new(&line.state));
        let enabled = Self::switch_row(
            "mcp-enabled",
            "Enabled",
            "A disabled server keeps its settings and offers no tools.",
            draft.enabled.unwrap_or(true),
            |d, v| d.enabled = Some(v),
            cx,
        );
        let this = cx.weak_entity();
        let http = draft.transport == "http";
        let picker = OptionPicker::new(
            "mcp-transport",
            "Transport",
            vec![
                Choose::new("Stdio")
                    .hint("The harness starts the command and talks to it over stdin and stdout."),
                Choose::new("HTTP")
                    .hint("The harness reaches a server that is already running at an address."),
            ],
            usize::from(http),
        )
        .on_pick(move |i, _, cx| {
            let _ = this.update(cx, |d, cx| {
                d.edit(
                    |r| r.transport = if i == 1 { "http" } else { "stdio" }.into(),
                    cx,
                );
            });
        });
        let mut card = css::field_card(cx).child(enabled).child(css::grid(
            2,
            vec![
                css::labeled(
                    "Name",
                    line("mcp.name", &f.name),
                    hint("Letters, digits, - and _. Tools are sent as mcp__name__tool."),
                    cx,
                ),
                css::labeled("Transport", picker, None, cx),
            ],
        ));
        let area = |name: &'static str, area: &Area, cx: &mut Context<Self>| {
            css::named(name, area.boxed(false, 19.5, window, cx))
        };
        if http {
            let headers = area("mcp.headers", &f.headers, cx);
            card = card
                .child(css::labeled("Address", line("mcp.url", &f.url), None, cx))
                .child(css::labeled(
                    "Headers",
                    headers,
                    hint("One per line, as Name: value. Sent with every request."),
                    cx,
                ));
        } else {
            let args = area("mcp.args", &f.args, cx);
            let env = area("mcp.env", &f.env, cx);
            card = card
                .child(css::labeled(
                    "Command",
                    line("mcp.command", &f.command),
                    hint("A full path is safest: a harness started as a service has a short PATH."),
                    cx,
                ))
                .child(css::labeled(
                    "Arguments",
                    args,
                    hint("One per line. {project} becomes the project's folder."),
                    cx,
                ))
                .child(css::grid(
                    2,
                    vec![
                        css::labeled(
                            "Environment",
                            env,
                            hint("One per line, as NAME=value, added to the harness's own."),
                            cx,
                        ),
                        css::labeled(
                            "Working folder",
                            line("mcp.cwd", &f.cwd),
                            hint(
                                "A server whose arguments, environment or folder name {project} \
                                 runs once per project.",
                            ),
                            cx,
                        ),
                    ],
                ));
        }
        let read_only = Self::switch_row(
            "mcp-read-only",
            "Read only",
            "You state that no tool here changes anything. Its tools then run in plan mode and \
             beside other reads.",
            draft.read_only,
            |d, v| d.read_only = v,
            cx,
        );
        card.child(css::grid(
            2,
            vec![
                css::labeled(
                    "Timeout",
                    line("mcp.timeout", &f.timeout),
                    hint("Seconds one tool call may take, 1 to 3600."),
                    cx,
                ),
                div()
                    .flex()
                    .flex_col()
                    .pt(u(17.5))
                    .child(read_only.items_start()),
            ],
        ))
        .into_any_element()
    }

    /// What the last test listed, else what the server listed when it last
    /// ran, then the tools the draft names that neither did.
    fn tool_list(&self, draft: &McpServerRecord, cx: &gpui::App) -> Vec<McpTool> {
        let mut tools: Vec<McpTool> = match &self.probe {
            Some(McpProbe {
                ok: true,
                tools: Some(tools),
                ..
            }) => tools.clone(),
            _ => self.stored(cx).map_or_else(Vec::new, |s| {
                s.tools
                    .iter()
                    .map(|t| McpTool {
                        name: t.clone(),
                        description: s.descriptions.get(t).cloned().unwrap_or_default(),
                    })
                    .collect()
            }),
        };
        for name in draft.allow.iter().chain(&draft.disabled_tools) {
            if !tools.iter().any(|t| &t.name == name) {
                tools.push(McpTool {
                    name: name.clone(),
                    description: String::new(),
                });
            }
        }
        tools
    }

    fn mark_tools(&mut self, change: impl FnOnce(&mut McpServerRecord), cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            change(draft);
            cx.notify();
        }
    }

    fn tools_card(&self, draft: &McpServerRecord, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.form else {
            return div().into_any_element();
        };
        let rows = self.tool_list(draft, cx);
        let off = |name: &String| draft.disabled_tools.contains(name);
        let offered = rows.iter().filter(|t| !off(&t.name)).count();
        let unasked = rows
            .iter()
            .filter(|t| !off(&t.name) && draft.allow.contains(&t.name))
            .count();
        let count = (!rows.is_empty()).then(|| {
            let runs = if unasked == 1 { "runs" } else { "run" };
            format!(
                "{offered} of {} offered, {unasked} {runs} without asking",
                rows.len()
            )
        });
        let mut card = css::field_card(cx).child(css::head_row(
            css::head("Tools"),
            css::muted(12.0, count.unwrap_or_default(), cx),
        ));
        if rows.is_empty() {
            return card
                .child(css::muted(
                    12.0,
                    "Press Test, or send a message, to list what this server offers.",
                    cx,
                ))
                .into_any_element();
        }
        card = card.child(css::muted(
            11.5,
            "Switch: offered to the model. Shield: runs without asking in allowlist mode.",
            cx,
        ));
        let needle = f.filter.text(cx).trim().to_lowercase();
        let shown: Vec<McpTool> = rows
            .iter()
            .filter(|t| {
                format!("{} {}", t.name, t.description)
                    .to_lowercase()
                    .contains(&needle)
            })
            .cloned()
            .collect();
        let names: Vec<String> = rows.iter().map(|t| t.name.clone()).collect();
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(u(7.0))
                .child(div().flex_1().min_w(px(0.0)).child(css::named(
                    "mcp.filter",
                    TextField::new(&f.filter.state).row(),
                )))
                .child(
                    Button::new("mcp-all")
                        .variant(Variant::Plain)
                        .label("All")
                        .on_click(cx.listener(|d, _, _, cx| {
                            d.mark_tools(|r| r.disabled_tools.clear(), cx);
                        })),
                )
                .child(
                    Button::new("mcp-none")
                        .variant(Variant::Plain)
                        .label("None")
                        .on_click(cx.listener(move |d, _, _, cx| {
                            let mut all = names.clone();
                            all.sort();
                            d.mark_tools(|r| r.disabled_tools = all, cx);
                        })),
                ),
        );
        let t = cx.theme();
        let (hair, muted) = (t.hair, t.muted);
        let mut list = div().flex().flex_col().flex_shrink_0();
        for (i, tool) in shown.iter().enumerate() {
            let unasked = draft.allow.contains(&tool.name);
            let on = !off(&tool.name);
            let name = tool.name.clone();
            let switched = tool.name.clone();
            let this = cx.weak_entity();
            let about = if unasked {
                "Runs without asking"
            } else {
                "Asks first"
            };
            list = list.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(u(10.5))
                    .min_h(u(38.5))
                    .py(u(4.75))
                    .when(i > 0, |d| d.border_t(u(1.0)).border_color(hair))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                css::text(12.0, tool.name.clone())
                                    .truncate()
                                    .when(!on, |d| d.opacity(0.5)),
                            )
                            .when(!tool.description.is_empty(), |d| {
                                d.child(
                                    css::text(11.5, tool.description.clone())
                                        .text_color(muted)
                                        .truncate(),
                                )
                            }),
                    )
                    .when(on, |d| {
                        d.child(
                            IconButton::new(
                                ElementId::Name(format!("mcp-shield-{}", tool.name).into()),
                                if unasked {
                                    Icon::ShieldCheck
                                } else {
                                    Icon::Shield
                                },
                                about,
                            )
                            .active(unasked)
                            .size(28.0)
                            .icon_size(15.0)
                            .on_click(cx.listener(
                                move |d, _, _, cx| {
                                    let name = name.clone();
                                    d.mark_tools(|r| toggle(&mut r.allow, name), cx);
                                },
                            )),
                        )
                    })
                    .child(
                        Switch::new(
                            ElementId::Name(format!("mcp-offer-{}", tool.name).into()),
                            on,
                            format!("Offer {}", tool.name),
                        )
                        .on_change(move |_, _, cx| {
                            let name = switched.clone();
                            let _ = this.update(cx, |d, cx| {
                                d.mark_tools(|r| toggle(&mut r.disabled_tools, name), cx);
                            });
                        }),
                    ),
            );
        }
        if shown.is_empty() {
            list = list.child(css::muted(12.0, "No tool matches the filter.", cx).py(u(5.25)));
        }
        card.child(list).into_any_element()
    }

    fn paste_card(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.form.as_ref()?;
        let crit = cx.theme().crit;
        let mut card = css::field_card(cx)
            .child(css::titled(
                css::head("Server JSON"),
                css::muted(
                    12.0,
                    "The server's MCP configuration, including any tokens it needs.",
                    cx,
                ),
            ))
            .child(css::named(
                "mcp.paste",
                f.paste.boxed(false, 19.5, window, cx),
            ));
        if !self.paste_error.is_empty() {
            card = card.child(css::text(12.0, self.paste_error).text_color(crit));
        }
        Some(card.into_any_element())
    }

    fn detail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.clone() else {
            return EmptyState::new(
                Icon::Plug,
                "No MCP servers",
                "Add one to offer its tools to every agent.",
            )
            .into_any_element();
        };
        let narrow = css::narrow(window, cx);
        let dirty = self.dirty(cx);
        let title = if draft.name.is_empty() {
            "New server".to_owned()
        } else {
            draft.name.clone()
        };
        let mut sub = state_line(self.stored(cx));
        let at = target(&draft.transport, &draft.url, &draft.command, &draft.args);
        if !at.is_empty() {
            sub = format!("{sub} · {at}");
        }
        let mut cards = Vec::new();
        cards.extend(self.status_card(cx));
        if self.fresh && !dirty {
            cards.extend(self.paste_card(window, cx));
        }
        cards.push(self.settings_card(&draft, window, cx));
        cards.push(self.tools_card(&draft, cx));
        let footer = css::footer(narrow, cx)
            .child(css::named(
                "mcp.delete",
                Button::new("mcp-delete")
                    .variant(Variant::Danger)
                    .label(if self.fresh { "Discard" } else { "Delete" })
                    .on_click(cx.listener(|d, _, w, cx| d.remove(w, cx))),
            ))
            .child(css::named(
                "mcp.test",
                Button::new("mcp-test")
                    .variant(Variant::Plain)
                    .label(if self.testing { "Testing" } else { "Test" })
                    .disabled(self.testing)
                    .on_click(cx.listener(|d, _, _, cx| d.test(cx))),
            ))
            .child(css::named(
                "mcp.save",
                Button::new("mcp-save")
                    .variant(Variant::Primary)
                    .label(if self.saving { "Saving" } else { "Save" })
                    .disabled(
                        (!dirty && !self.fresh) || !drafts::can_save_mcp(&draft) || self.saving,
                    )
                    .on_click(cx.listener(|d, _, w, cx| d.save(w, cx))),
            ));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(css::detail_head(title, sub, cx))
            .child(css::detail_body("mcp.body", &self.scroll, cards, cx))
            .child(footer)
            .into_any_element()
    }

    fn rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let shown = self.stored(cx).map(|s| s.name.clone());
        let muted = cx.theme().muted;
        let word = |s: &'static str| css::text(11.0, s).flex_shrink_0().text_color(muted);
        let all = self.store.app.read(cx).mcp.clone();
        let mut rows: Vec<AnyElement> = all
            .into_iter()
            .map(|s| {
                let at = target(
                    s.transport.as_deref().unwrap_or("stdio"),
                    &s.url,
                    &s.command,
                    &s.args,
                );
                let this = cx.weak_entity();
                let name = s.name.clone();
                let mut row = RailRow::new(
                    ElementId::Name(format!("mcp-{}", s.name).into()),
                    s.name.clone(),
                )
                .subtitle_element(div().mono(cx).truncate().child(at))
                .narrow_icon(Icon::Plug)
                .off(!s.enabled.unwrap_or(true))
                .active(shown.as_ref() == Some(&s.name))
                .selector(format!("mcp.row:{}", s.name))
                .on_click(move |window, cx| {
                    let name = name.clone();
                    let _ = this.update(cx, |d, cx| d.select(name, window, cx));
                });
                let state = rail_word(&s);
                if !state.is_empty() {
                    row = row.meta(word(state));
                }
                row.into_any_element()
            })
            .collect();
        if self.fresh {
            let name = self
                .draft
                .as_ref()
                .map(|d| d.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "New server".into());
            let this = cx.weak_entity();
            rows.push(
                RailRow::new("mcp-fresh", name)
                    .active(true)
                    .meta(word("Not saved"))
                    .on_click(move |_, cx| {
                        let _ = this.update(cx, |d, cx| {
                            d.listing = false;
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            );
        }
        rows
    }

    fn summary(&self, cx: &gpui::App) -> String {
        let all = &self.store.app.read(cx).mcp;
        let on = all.iter().filter(|s| s.enabled.unwrap_or(true)).count();
        let count = if all.len() == 1 {
            "1 server".to_owned()
        } else {
            format!("{} servers", all.len())
        };
        format!("{count}, {on} enabled")
    }
}

fn toggle(list: &mut Vec<String>, name: String) {
    if let Some(at) = list.iter().position(|n| *n == name) {
        list.remove(at);
    } else {
        list.push(name);
        list.sort();
    }
}

impl Render for McpDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        let detail = self.detail(window, cx);
        let this = cx.weak_entity();
        let close = this.clone();
        let list = this.clone();
        let add = this.clone();
        let mut dialog =
            SplitDialog::new("mcp", "MCP servers", "MCP servers", detail, move |w, cx| {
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
                RailRow::add("mcp-add", "New server")
                    .selector("mcp.add")
                    .on_click(move |w, cx| {
                        let _ = add.update(cx, |d, cx| d.create(w, cx));
                    }),
            )
    }
}
