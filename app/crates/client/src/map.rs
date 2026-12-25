//! Turns what the server sent into what the screens read.

use crate::js::{round as js_round, trim as js_trim};
use crate::model::*;
use crate::partial::{Arguments, parse_args};
use crate::plan::to_plan;
use crate::transcript::{apply_event, thought_tokens, unique_ids};
use crate::{HarnessEvent as E, TranscriptItem as Item, tools};
use protocol as p;
use protocol::{
    AttachmentKind, Effort, EntryKind, ErrorKind, Event, FileKind, PermMode, ProcessStatus,
    ServerMode, TodoStatus, Toolset, TurnState, WorkMode,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const EFFORTS: [&str; 6] = ["auto", "off", "low", "medium", "high", "xhigh"];

/// Context numbers the server stated rather than worked out from launch arguments.
const MEASURED_CTX: [&str; 3] = ["props", "meta", "models"];

pub fn base_name(path: &str) -> String {
    path.rsplit('/')
        .find(|p| !p.is_empty())
        .unwrap_or(path)
        .to_owned()
}

pub fn projects(paths: &[String]) -> Vec<Project> {
    paths
        .iter()
        .map(|p| Project {
            path: p.clone(),
            name: base_name(p),
        })
        .collect()
}

fn effort(value: &str) -> Option<Effort> {
    EFFORTS.contains(&value).then(|| Effort::from(value))
}

pub fn model(m: p::Model) -> Model {
    let status = match m.status {
        p::ModelStatus::Other(_) => p::ModelStatus::Unloaded,
        s => s,
    };
    Model {
        id: m.id,
        status,
        vision: m.modalities.iter().any(|m| m == "image"),
        ctx: m.ctx_hint,
        ctx_is_hint: !MEASURED_CTX.contains(&m.ctx_source.as_str()),
        efforts: m.efforts.map(|have| {
            EFFORTS
                .iter()
                .filter(|e| have.iter().any(|h| h == *e))
                .map(|e| Effort::from(*e))
                .collect()
        }),
    }
}

pub fn agent(a: p::Agent) -> Agent {
    Agent {
        id: a.id,
        name: if a.name.is_empty() {
            "Agent".into()
        } else {
            a.name
        },
        enabled: a.enabled.unwrap_or(true),
        calls: a.calls,
        url: a.url,
        key: a.key,
        protocol: a.protocol,
        model: a.model,
        effort: effort(&a.effort).unwrap_or(Effort::Medium),
        preserve_reasoning: a.preserve_reasoning.unwrap_or(true),
        temperature: a.temperature,
        top_p: a.top_p,
        top_k: a.top_k,
        repeat_penalty: a.repeat_penalty,
        max_tokens: a.max_tokens,
        max_context: a.max_context,
        seed: a.seed,
        concurrency: a.concurrency.unwrap_or(1),
        description: a.description,
        instructions: a.instructions,
    }
}

fn server_mode(mode: ServerMode) -> ServerMode {
    match mode {
        ServerMode::Other(_) => ServerMode::Unknown,
        m => m,
    }
}

pub fn probe(p: p::AgentProbe) -> Probe {
    Probe {
        mode: server_mode(p.mode),
        models: p.models.into_iter().map(model).collect(),
        detect_error: p.detect_error,
        detect_kind: kind(p.detect_kind),
        models_error: p.models_error,
        models_kind: kind(p.models_kind),
    }
}

fn kind(k: ErrorKind) -> String {
    k.as_str().to_owned()
}

/// An unreadable policy reads as ask.
pub fn perm_mode(m: &PermMode) -> PermMode {
    match m {
        PermMode::Other(_) => PermMode::Ask,
        m => m.clone(),
    }
}

/// An unreadable toolset reads as full, the harness's own default.
pub fn toolset(t: Toolset) -> Toolset {
    match t {
        Toolset::Other(_) => Toolset::Full,
        t => t,
    }
}

pub fn config(c: p::Config, projects: &[String]) -> Config {
    Config {
        listen: c.listen,
        agent: c.agent,
        permissions: perm_mode(&c.permissions),
        toolset: toolset(c.toolset),
        tools: c.tools,
        compact_at: c.compact_at.unwrap_or(0.8),
        max_tool_calls: c.max_tool_calls.unwrap_or(50),
        subagent_wait: c.subagent_wait,
        shell: c.shell.unwrap_or_else(|| "/bin/sh".into()),
        command_timeout_s: c.command_timeout_s.unwrap_or(120),
        background_after_s: c.background_after_s.unwrap_or(30),
        output_limit_bytes: c.output_limit_bytes.unwrap_or(16384),
        projects: projects.to_vec(),
    }
}

pub fn search(s: p::Search) -> SearchConfig {
    SearchConfig {
        provider: s.provider,
        paused: s.paused,
        max_hits: s.max_hits.unwrap_or(10),
        max_chars: s.max_chars.unwrap_or(4000),
        timeout_s: s.timeout_s.unwrap_or(20),
        providers: s.providers,
        known: s.known,
        ready: s.ready,
    }
}

pub fn state(s: p::State) -> State {
    let detect_error = if s.detect_error.is_empty() {
        s.models_error.clone()
    } else {
        s.detect_error
    };
    State {
        mode: server_mode(s.mode),
        detect_error,
        detect_kind: kind(s.detect_kind),
        models_error: s.models_error,
        models_kind: kind(s.models_kind),
        config: config(s.config, &s.projects),
        search: search(s.search),
        agents: s.agents.into_iter().map(agent).collect(),
        projects: projects(&s.projects),
        models: s.models.into_iter().map(model).collect(),
        protocols: s
            .protocols
            .into_iter()
            .map(|p| ProtocolInfo {
                label: if p.label.is_empty() {
                    p.name.clone()
                } else {
                    p.label
                },
                name: p.name,
                hint: p.hint,
                sampling: p.sampling,
                default: p.default,
            })
            .collect(),
    }
}

/// The server's turn states are finer than the ones the interface draws.
/// Anything terminal or unknown reads as idle.
pub fn status(state: &TurnState) -> TurnStatus {
    match state {
        TurnState::Loading => TurnStatus::Loading,
        TurnState::Preflight => TurnStatus::Thinking,
        TurnState::Compacting => TurnStatus::Compacting,
        TurnState::Streaming | TurnState::Final => TurnStatus::Streaming,
        TurnState::Deciding => TurnStatus::Waiting,
        TurnState::Executing => TurnStatus::Running,
        TurnState::Idle | TurnState::Stopped | TurnState::Failed | TurnState::Other(_) => {
            TurnStatus::Idle
        }
    }
}

/// The time a missing `updated` reads as.
fn now_iso() -> String {
    let ms = crate::clock::now_ms();
    let t = p::Timestamp::from_unix(ms.div_euclid(1000), 0, 0).0;
    format!("{}.{:03}Z", t.trim_end_matches('Z'), ms.rem_euclid(1000))
}

fn updated(t: &p::Timestamp) -> Option<String> {
    (*t != p::Timestamp::default()).then(|| t.0.clone())
}

pub fn summary(
    id: String,
    project: String,
    model: String,
    title: String,
    time: &p::Timestamp,
    parent: String,
) -> Session {
    Session {
        id,
        project,
        model,
        title: if title.is_empty() {
            "New session".into()
        } else {
            title
        },
        updated: updated(time).unwrap_or_else(now_iso),
        parent,
        children: Vec::new(),
    }
}

/// A status outside the three the schema names reads as a step not started.
pub fn todos(wire: Vec<p::Todo>) -> Vec<Todo> {
    wire.into_iter()
        .filter(|t| !t.content.is_empty())
        .map(|t| Todo {
            content: t.content,
            status: match t.status {
                TodoStatus::Other(_) => TodoStatus::Pending,
                s => s,
            },
        })
        .collect()
}

pub fn attached_kind(kind: &AttachmentKind) -> AttachmentKind {
    match kind {
        AttachmentKind::Other(_) => AttachmentKind::Text,
        k => k.clone(),
    }
}

fn some(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

pub fn attached(wire: Vec<p::Attachment>) -> Vec<Attached> {
    wire.into_iter()
        .map(|a| Attached {
            path: a.path,
            kind: attached_kind(&a.kind),
            bytes: a.bytes,
            file: a.file.filter(|f| !f.is_empty()),
            content: some(a.content),
            refused: some(a.refused),
        })
        .collect()
}

pub fn steers(wire: Vec<p::Steer>) -> Vec<Steer> {
    wire.into_iter()
        .map(|s| Steer {
            id: s.id,
            text: s.text,
            from: s.from,
            files: attached(s.attachments),
        })
        .collect()
}

pub fn process(w: p::Process) -> Process {
    Process {
        id: w.id,
        call: w.call,
        command: w.command,
        pid: w.pid,
        status: match w.status {
            ProcessStatus::Done => ProcessStatus::Done,
            ProcessStatus::Stopped => ProcessStatus::Stopped,
            _ => ProcessStatus::Running,
        },
        started_at: w.started_at,
        ended_at: (w.ended_at != 0).then_some(w.ended_at),
        exit_code: w.exit_code,
        bytes: w.bytes,
        tail: w.tail,
        tail_cut: w.truncated,
        spill: w.spill,
    }
}

fn ended(status: &str) -> ProcessStatus {
    if status == "stopped" {
        ProcessStatus::Stopped
    } else {
        ProcessStatus::Done
    }
}

pub fn file_kind(kind: FileKind) -> FileKind {
    match kind {
        FileKind::Other(_) => FileKind::Text,
        k => k,
    }
}

pub fn git_file(mut f: p::GitFile) -> p::GitFile {
    if f.state == p::GitState::default() {
        f.state = p::GitState::Changed;
    }
    f.hunks.get_or_insert_default();
    f
}

pub fn mcp(mut s: p::McpServer) -> p::McpServer {
    s.enabled.get_or_insert(true);
    s.transport.get_or_insert_with(|| "stdio".into());
    if s.state == p::McpState::default() {
        s.state = p::McpState::Idle;
    }
    s
}

pub fn routine(mut r: p::Routine) -> p::Routine {
    if r.repeat == p::Repeat::default() {
        r.repeat = p::Repeat::Daily;
    }
    if r.mode == PermMode::default() {
        r.mode = PermMode::Ask;
    }
    r
}

pub fn work_mode(value: &str) -> WorkMode {
    if value == "plan" {
        WorkMode::Plan
    } else {
        WorkMode::Execute
    }
}

fn str_of<'a>(o: &'a Map<String, Value>, key: &str) -> &'a str {
    o.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(o: &Map<String, Value>, key: &str) -> Option<i64> {
    o.get(key).and_then(Value::as_f64).map(|f| f as i64)
}

pub fn proc_notices(raw: Option<&Value>) -> Vec<ProcNotice> {
    let Some(Value::Array(a)) = raw else {
        return Vec::new();
    };
    a.iter()
        .filter_map(Value::as_object)
        .filter(|p| !str_of(p, "id").is_empty())
        .map(|p| ProcNotice {
            id: str_of(p, "id").to_owned(),
            status: ended(str_of(p, "status")),
            exit_code: number(p, "exit_code"),
            tail: p
                .get("tail")
                .and_then(Value::as_array)
                .map(|t| {
                    t.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

pub fn report_notices(raw: Option<&Value>) -> Vec<ReportNotice> {
    let Some(Value::Array(a)) = raw else {
        return Vec::new();
    };
    a.iter()
        .filter_map(Value::as_object)
        .filter(|r| !str_of(r, "session").is_empty())
        .map(|r| ReportNotice {
            session: str_of(r, "session").to_owned(),
            agent: str_of(r, "agent").to_owned(),
            title: str_of(r, "title").to_owned(),
            text: str_of(r, "text").to_owned(),
        })
        .collect()
}

/// The turn cost, from a done event or the meta of the entry that ended the turn.
pub fn cost(f: &Map<String, Value>) -> Option<TurnCost> {
    let text = |k: &str| some(str_of(f, k).to_owned());
    Some(TurnCost {
        tokens: number(f, "tokens")?,
        ms: number(f, "ms")?,
        tok_per_s: f.get("tok_per_s").and_then(Value::as_f64).unwrap_or(0.0),
        requests: number(f, "requests").unwrap_or(0),
        input: number(f, "input_tokens"),
        window: number(f, "window_tokens"),
        cached: number(f, "cached_tokens"),
        unrecorded: number(f, "unrecorded"),
        stopped: number(f, "stopped"),
        llm_ms: number(f, "llm_ms"),
        gen_ms: number(f, "gen_ms"),
        first_ms: number(f, "first_ms"),
        tool_ms: number(f, "tool_ms"),
        agent: text("agent"),
        model: text("model"),
        per_request: f
            .get("per_request")
            .and_then(Value::as_array)
            .map(|rows| requests(rows)),
    })
}

/// A row without its counts is dropped, unless it is a summary.
fn requests(rows: &[Value]) -> Vec<RequestCost> {
    rows.iter()
        .filter_map(Value::as_object)
        .filter_map(|r| {
            let tokens = number(r, "tokens");
            let compacted = match (number(r, "before"), number(r, "after")) {
                (Some(before), Some(after)) => Some(Compacted {
                    before,
                    after,
                    seq: number(r, "seq"),
                }),
                _ => None,
            };
            (tokens.is_some() || compacted.is_some()).then(|| RequestCost {
                window: number(r, "window_tokens"),
                tokens,
                first_ms: number(r, "first_ms").unwrap_or(0),
                gen_ms: number(r, "gen_ms").unwrap_or(0),
                compacted,
            })
        })
        .collect()
}

/// A stored time, or nothing where the entry has none.
fn to_time(at: &p::Timestamp) -> Option<i64> {
    at.millis().filter(|t| *t > 0)
}

fn child_ref(meta: &Map<String, Value>) -> Option<ChildRef> {
    let session = str_of(meta, "session");
    (!session.is_empty()).then(|| ChildRef {
        session: session.to_owned(),
        agent: str_of(meta, "agent").to_owned(),
        status: TurnStatus::Idle,
    })
}

/// What an answered card says, matching what the live stream writes.
pub fn outcome_of(decision: &str, prefix: &str, reason: &str) -> String {
    match decision {
        "once" => "Allowed once".into(),
        "always" => format!("Always allowed: {prefix}"),
        "stopped" => "Stopped".into(),
        _ if reason.is_empty() => "Denied".into(),
        _ => format!("Denied: {reason}"),
    }
}

fn first_of<'a>(values: &[&'a str]) -> &'a str {
    values.iter().find(|v| !v.is_empty()).copied().unwrap_or("")
}

/// One stored entry can hold a thought, a reply and several calls, so it expands
/// into as many rows as it carries. A tool entry fills the card its call opened.
fn add_entry(items: &mut Vec<Item>, e: &p::Entry) {
    let seq = e.seq;
    let meta: Map<String, Value> = e.meta.clone().into_iter().collect();
    match e.kind {
        EntryKind::User => {
            let procs = proc_notices(meta.get("procs"));
            let reports = report_notices(meta.get("reports"));
            if !procs.is_empty() || !reports.is_empty() {
                let at = to_time(&e.at);
                for (i, p) in procs.into_iter().enumerate() {
                    items.push(Item::Proc(ProcItem {
                        id: format!("p{seq}-{i}"),
                        seq,
                        proc: p.id,
                        status: p.status,
                        exit_code: p.exit_code,
                        tail: p.tail,
                        at,
                    }));
                }
                for (i, r) in reports.into_iter().enumerate() {
                    items.push(Item::Report(ReportItem {
                        id: format!("r{seq}-{i}"),
                        seq,
                        session: r.session,
                        agent: r.agent,
                        title: r.title,
                        text: r.text,
                        at,
                    }));
                }
                return;
            }
            let files = attached(e.attachments.clone());
            if !e.content.is_empty() || !files.is_empty() {
                items.push(Item::User(UserItem {
                    id: format!("u{seq}"),
                    seq,
                    text: e.content.clone(),
                    files,
                    edited: e.edited,
                    from: e.from.clone(),
                    at: to_time(&e.at),
                    steer: meta.get("steer") == Some(&Value::Bool(true)),
                }));
            }
        }
        EntryKind::Assistant => {
            if !e.reasoning.is_empty() {
                items.push(Item::Reasoning(ReasoningItem {
                    id: format!("r{seq}"),
                    text: e.reasoning.clone(),
                    tokens: thought_tokens(&e.reasoning),
                    open: false,
                }));
            }
            // The entry that ends a turn carries its cost, and keeps its row
            // when the model ended it with no text.
            let cost = cost(&meta);
            if !e.content.is_empty() || (cost.is_some() && e.tool_calls.is_empty()) {
                items.push(Item::Assistant(AssistantItem {
                    id: format!("a{seq}"),
                    text: e.content.clone(),
                    streaming: false,
                    cost,
                    at: to_time(&e.at),
                }));
            }
            for (i, c) in e.tool_calls.iter().enumerate() {
                items.push(Item::Tool(ToolItem {
                    id: if c.id.is_empty() {
                        format!("call_{i}")
                    } else {
                        c.id.clone()
                    },
                    name: if c.function.name.is_empty() {
                        "tool".into()
                    } else {
                        c.function.name.clone()
                    },
                    args: parse_args(&c.function.arguments).unwrap_or_default(),
                    running: true,
                    ..Default::default()
                }));
            }
        }
        EntryKind::Tool => {
            if let Some(perm) = &e.permission {
                // auto and full were never put to the user, so they draw no row.
                if !matches!(perm.decision.as_str(), "" | "auto" | "full") {
                    items.push(Item::Permission(PermissionItem {
                        id: if perm.id.is_empty() {
                            format!("perm{seq}")
                        } else {
                            perm.id.clone()
                        },
                        tool: perm.tool.clone(),
                        command: first_of(&[&perm.command, &perm.path]).to_owned(),
                        prefix: perm.prefix.clone(),
                        description: String::new(),
                        outcome: Some(outcome_of(&perm.decision, &perm.prefix, &perm.reason)),
                        agent: String::new(),
                    }));
                }
            }
            let child = child_ref(&meta);
            let meta = (!meta.is_empty()).then_some(meta);
            let card = items.iter_mut().find_map(|i| match i {
                Item::Tool(t) if t.id == e.tool_call_id => Some(t),
                _ => None,
            });
            if let Some(card) = card {
                card.output = e.content.clone();
                card.exit_code = e.exit_code;
                card.truncated = e.truncated;
                card.running = false;
                card.child = child;
                card.meta = meta;
                return;
            }
            items.push(Item::Tool(ToolItem {
                id: if e.tool_call_id.is_empty() {
                    format!("t{seq}")
                } else {
                    e.tool_call_id.clone()
                },
                name: if e.tool_name.is_empty() {
                    "tool".into()
                } else {
                    e.tool_name.clone()
                },
                output: e.content.clone(),
                exit_code: e.exit_code,
                truncated: e.truncated,
                child,
                meta,
                ..Default::default()
            }));
        }
        EntryKind::Compaction => items.push(Item::Compaction(CompactionItem {
            id: format!("c{seq}"),
            before: number(&meta, "before").unwrap_or(0),
            after: number(&meta, "after").unwrap_or(0),
            summary: e.content.clone(),
            seq: Some(e.seq),
        })),
        EntryKind::Status if meta.contains_key("error") => items.push(Item::Error(ErrorItem {
            id: format!("e{seq}"),
            message: e.content.clone(),
        })),
        EntryKind::Status => items.push(Item::Status(StatusItem {
            id: format!("s{seq}"),
            text: e.content.clone(),
        })),
        EntryKind::Other(_) => {}
    }
}

/// A divider where the mode changes, before the message sent in the new one.
fn mode_divider(items: &mut Vec<Item>, e: &p::Entry, last: Option<WorkMode>) -> Option<WorkMode> {
    if e.kind != EntryKind::User {
        return last;
    }
    let mode = work_mode(e.meta.get("mode").and_then(Value::as_str).unwrap_or(""));
    let id = format!("m{}", e.seq);
    if e.meta.get("kickoff") == Some(&Value::Bool(true)) {
        // The plan's title is what the message quotes.
        let line = e.content.lines().find_map(|l| {
            let (first, rest) = (l.find('"')?, l.rfind('"')?);
            (rest > first).then(|| l[first + 1..rest].to_owned())
        });
        items.push(Item::Mode(ModeItem {
            id,
            mode: mode.clone(),
            kickoff: true,
            title: line.unwrap_or_default(),
        }));
        return Some(mode);
    }
    if mode != last.clone().unwrap_or(WorkMode::Execute) {
        items.push(Item::Mode(ModeItem {
            id,
            mode: mode.clone(),
            kickoff: false,
            title: String::new(),
        }));
    }
    Some(mode)
}

/// The first user line, for a session with no title.
fn title_of(entries: &[p::Entry]) -> String {
    let first = entries
        .iter()
        .find(|e| e.kind == EntryKind::User && !e.content.is_empty());
    let text = first.map(|e| e.content.as_str()).unwrap_or("");
    let text = js_trim(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return "New session".into();
    }
    let units: Vec<u16> = text.encode_utf16().take(60).collect();
    String::from_utf16_lossy(&units)
}

/// A tool call as far as its fragments have arrived.
#[derive(Debug, Clone)]
pub struct OpenCall {
    pub id: String,
    pub name: String,
    args: Arguments,
    /// Fragments have arrived since the arguments were last reported.
    dirty: bool,
}

/// Argument fragments join on index, since the id is empty until the call is
/// nearly complete.
pub type OpenCalls = BTreeMap<i64, OpenCall>;

fn call_id(index: i64) -> String {
    format!("call_{index}")
}

/// Reports the arguments of each call that grew, once however much arrived.
pub fn flush(calls: &mut OpenCalls) -> impl Iterator<Item = E> + '_ {
    calls.values_mut().filter_map(|open| {
        if !std::mem::take(&mut open.dirty) {
            return None;
        }
        // A file being written or a command being typed is drawn as it arrives.
        let (args, partial) = open.args.read_as(&open.name)?;
        Some(E::ToolArgs {
            id: open.id.clone(),
            name: open.name.clone(),
            args,
            partial,
        })
    })
}

/// The events one frame means to the screens.
pub fn event(seq: i64, ev: Event, calls: &mut OpenCalls) -> Vec<E> {
    let mut out = fold(seq, ev, calls);
    out.extend(flush(calls));
    out
}

/// Like [`event`], leaving argument fragments unreported until [`flush`].
pub fn fold(seq: i64, ev: Event, calls: &mut OpenCalls) -> Vec<E> {
    let one = match ev {
        Event::Status(e) => E::Status {
            status: status(&e.state),
        },
        Event::Mode(e) => E::Mode {
            mode: work_mode(e.mode.as_str()),
            kickoff: e.kickoff,
            seq,
            title: e.title,
        },
        Event::PlanDraft(e) => {
            let plan = e
                .plan
                .and_then(|p| serde_json::to_value(p).ok())
                .and_then(|v| to_plan(&v));
            return plan.map(|plan| E::PlanDraft { plan }).into_iter().collect();
        }
        Event::Delta(e) => E::Delta { text: e.text },
        Event::Reasoning(e) => E::Reasoning { text: e.text },
        Event::AnswerNow(e) => E::AnswerNow {
            available: e.available,
        },
        Event::ToolCall(e) => {
            let mut out = Vec::new();
            let open = calls.entry(e.index).or_insert_with(|| {
                let id = if e.id.is_empty() {
                    call_id(e.index)
                } else {
                    e.id.clone()
                };
                let name = if e.name.is_empty() {
                    "tool".to_owned()
                } else {
                    e.name.clone()
                };
                out.push(E::ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    args: Map::new(),
                });
                OpenCall {
                    id,
                    name,
                    args: Arguments::default(),
                    dirty: false,
                }
            });
            if !e.name.is_empty() {
                open.name = e.name;
            }
            open.args.push(&e.arguments);
            open.dirty = true;
            return out;
        }
        Event::ToolStart(e) => {
            let open = calls.get(&e.index);
            let id = open.map(|o| o.id.clone()).unwrap_or_else(|| {
                if e.id.is_empty() {
                    call_id(e.index)
                } else {
                    e.id
                }
            });
            let name = Some(e.name)
                .filter(|n| !n.is_empty())
                .or_else(|| open.map(|o| o.name.clone()))
                .unwrap_or_else(|| "tool".into());
            E::ToolStart {
                id,
                name,
                timeout_s: e.timeout_s,
            }
        }
        Event::ToolOutput(e) => {
            let open = calls.remove(&e.index);
            let id = open.map(|o| o.id).unwrap_or_else(|| {
                if e.id.is_empty() {
                    call_id(e.index)
                } else {
                    e.id
                }
            });
            let meta = e.meta.value().map(|m| m.clone().into_iter().collect());
            E::ToolOutput {
                id,
                output: e.output,
                exit_code: e.exit_code,
                truncated: e.truncated,
                meta,
            }
        }
        Event::Permission(e) => E::Permission {
            command: first_of(&[&e.command, &e.path, &e.args]).to_owned(),
            id: e.id,
            tool: e.tool,
            prefix: e.prefix,
            description: e.description,
            agent: e.agent,
        },
        Event::PermissionDone(e) => E::PermissionDone {
            outcome: outcome_of(&e.decision, &e.prefix, &e.reason),
            id: e.id,
        },
        Event::Question(e) => E::Question {
            id: e.id,
            ask: e.ask,
            index: e.index.unwrap_or(0),
        },
        Event::Usage(e) => {
            let cached = e.cached_tokens.unwrap_or(0);
            E::Usage(Usage {
                prompt_tokens: e.prompt_tokens,
                completion_tokens: e.completion_tokens,
                fill: e.fill,
                n_ctx: e.n_ctx,
                tok_per_s: None,
                cached_pct: (e.prompt_tokens > 0)
                    .then(|| js_round(cached as f64 / e.prompt_tokens as f64 * 100.0)),
                breakdown: breakdown(e.breakdown.as_ref()),
                compactable: Some(e.compactable),
            })
        }
        Event::StatusEntry(e) => E::StatusEntry { text: e.content },
        Event::Title(e) => {
            return some(e.title)
                .map(|title| E::Title { title })
                .into_iter()
                .collect();
        }
        Event::Todos(e) => E::Todos {
            todos: todos(e.todos),
        },
        Event::Compacted(e) => E::Compacted {
            before: e.before,
            after: e.after,
            summary: e.summary,
            seq: e.entry,
        },
        Event::Queued(e) => E::Queued {
            steers: steers(e.steers),
        },
        Event::Message(e) => E::Message {
            seq: e.entry,
            text: e.text,
            from: e.from,
            files: attached(e.attachments),
            steer: e.steer,
            procs: proc_notices(e.procs.as_ref()),
            reports: report_notices(e.reports.as_ref()),
        },
        Event::Changed => E::Changed,
        Event::Child(e) => E::Child {
            session: e.session,
            status: status(&e.state),
            call_id: e.call_id,
            agent: e.agent,
            title: e.title,
            fill: e.fill.filter(|f| *f > 0),
        },
        Event::ProcStart(e) => E::ProcStart {
            proc: process(p::Process {
                id: e.id,
                call: e.call,
                command: e.command,
                pid: e.pid,
                started_at: e.started_at,
                spill: e.spill,
                ..Default::default()
            }),
        },
        Event::ProcOutput(e) => E::ProcOutput {
            id: e.id,
            lines: e.lines,
            bytes: e.bytes,
            truncated: e.truncated,
        },
        Event::ProcEnd(e) => E::ProcEnd {
            id: e.id,
            status: ended(e.status.as_str()),
            exit_code: e.exit_code,
            bytes: e.bytes,
            ended_at: e.ended_at,
        },
        Event::Error(e) => E::Error {
            message: e.message.unwrap_or_else(|| "The turn failed".into()),
        },
        Event::Done(e) => {
            let fields = match serde_json::to_value(e) {
                Ok(Value::Object(m)) => m,
                _ => Map::new(),
            };
            E::Done {
                cost: cost(&fields),
            }
        }
        Event::Resync | Event::Unknown { .. } => return Vec::new(),
    };
    vec![one]
}

/// Dropped unless all four parts are present.
pub fn breakdown(wire: Option<&p::Breakdown>) -> Option<BreakdownParts> {
    let w = wire?;
    Some(BreakdownParts {
        system: w.system?,
        rules: w.rules?,
        tools: w.tools?,
        messages: w.messages?,
    })
}

/// A snapshot as the screens read it, with the calls its streaming reply left open.
pub fn transcript(snap: p::SessionSnapshot, known: Option<&Session>) -> (Transcript, OpenCalls) {
    let entries: Vec<p::Entry> = snap.entries;
    let visible: Vec<p::Entry> = entries
        .into_iter()
        .filter(|e| e.visible != Some(false))
        .collect();
    let mut items = Vec::new();
    let mut last_mode = None;
    for e in &visible {
        last_mode = mode_divider(&mut items, e, last_mode);
        if e.kind == EntryKind::User && e.meta.get("kickoff") == Some(&Value::Bool(true)) {
            continue;
        }
        add_entry(&mut items, e);
    }

    // The reply still streaming is in no entry yet, so it is drawn the way its
    // stream would have drawn it.
    let mut opened = OpenCalls::new();
    let mut replying = false;
    let mut sent = None;
    let mut answer_now = false;
    if let Some(reply) = snap.reply {
        let mut frames = Vec::new();
        if !reply.reasoning.is_empty() {
            frames.push(Event::Reasoning(p::TextEvent {
                text: reply.reasoning,
            }));
        }
        if !reply.content.is_empty() {
            frames.push(Event::Delta(p::TextEvent {
                text: reply.content.clone(),
            }));
        }
        for c in reply.tool_calls.unwrap_or_default() {
            frames.push(Event::ToolCall(p::ToolCallEvent {
                index: c.index,
                id: c.id,
                name: c.name,
                arguments: c.arguments,
            }));
        }
        replying = !frames.is_empty();
        for frame in frames {
            for ev in event(0, frame, &mut opened) {
                apply_event(&mut items, &ev);
            }
        }
        sent = to_time(&reply.since);
        answer_now = reply.answer_now && reply.content.is_empty();
    }

    // An unanswered request has no entry yet, so its card comes from the pending list.
    for p in snap.pending {
        if !items
            .iter()
            .any(|i| matches!(i, Item::Permission(c) if c.id == p.id))
        {
            items.push(Item::Permission(PermissionItem {
                command: first_of(&[&p.command, &p.path, &p.args]).to_owned(),
                id: p.id,
                tool: p.tool,
                prefix: p.prefix,
                description: p.description,
                outcome: None,
                agent: p.agent,
            }));
        }
    }

    // The question is on the row its call drew; what is missing is its id.
    if let Some(asked) = snap.question.filter(|q| !q.id.is_empty()) {
        let row = items.iter_mut().rev().find_map(|i| match i {
            Item::Tool(t)
                if t.running
                    && (t.name == tools::ASK_USER_QUESTION || t.name == tools::EXIT_PLAN_MODE) =>
            {
                Some(t)
            }
            _ => None,
        });
        if let Some(row) = row {
            row.ask_id = Some(asked.id);
            row.ask_index = Some(asked.index);
        }
    }

    unique_ids(&mut items);

    let known_of = |f: fn(&Session) -> &String| known.map(f).cloned().unwrap_or_default();
    let or = |a: String, b: String| if a.is_empty() { b } else { a };
    let title =
        some(snap.title).or_else(|| known.map(|k| k.title.clone()).filter(|t| !t.is_empty()));
    let session = Session {
        id: snap.id,
        project: or(snap.project, known_of(|s| &s.project)),
        model: or(snap.model, known_of(|s| &s.model)),
        title: title.unwrap_or_else(|| title_of(&visible)),
        updated: updated(&snap.updated)
            .or_else(|| known.map(|k| k.updated.clone()))
            .unwrap_or_else(now_iso),
        parent: or(snap.parent, known_of(|s| &s.parent)),
        children: snap
            .children
            .into_iter()
            .map(|c| Child {
                id: c.id,
                title: c.title,
                agent: c.agent,
                status: status(&c.state),
                fill: c.fill.filter(|f| *f > 0),
            })
            .collect(),
    };

    // The rate shown is the last turn's, which is on the entry that ended it.
    let last = items.iter().rev().find_map(|i| match i {
        Item::Assistant(a) => a.cost.as_ref(),
        _ => None,
    });
    let usage = Usage {
        prompt_tokens: snap.fill.unwrap_or(0),
        completion_tokens: last.map_or(0, |c| c.tokens),
        fill: snap.fill,
        n_ctx: snap.n_ctx,
        tok_per_s: last
            .filter(|c| c.tok_per_s > 0.0)
            .map(|c| js_round(c.tok_per_s)),
        cached_pct: None,
        breakdown: breakdown(snap.breakdown.as_ref()),
        compactable: Some(snap.compactable),
    };

    let t = Transcript {
        session,
        items,
        usage,
        todos: todos(snap.todos),
        steers: steers(snap.steers),
        status: status(&snap.state),
        replying,
        answer_now,
        waiting_since: sent,
        mode: work_mode(snap.mode.as_str()),
        effort: effort(snap.effort.as_str()),
        routine_mode: matches!(
            snap.routine_mode,
            PermMode::Ask | PermMode::Allowlist | PermMode::Full
        )
        .then_some(snap.routine_mode),
        toolset: toolset(snap.toolset),
        tools: snap.tools,
        draft: snap
            .draft
            .and_then(|p| serde_json::to_value(p).ok())
            .and_then(|v| to_plan(&v)),
    };
    (t, opened)
}
