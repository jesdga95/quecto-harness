//! The forms of the dialogs: copies of server records that write back only
//! what changed, and the rules their fields are held to.

use client::protocol::{AgentPatch, ConfigPatch, Maybe, PermMode, Repeat};
use client::{Agent, Config, McpServer, McpServerRecord, Routine, RoutineDraft};
use serde_json::Value;
use std::collections::BTreeMap;

/// How many tasks one agent runs at once, and how long its description may be.
/// Both match the harness's ceilings.
pub const MAX_CONCURRENCY: i64 = 16;
pub const MAX_DESCRIPTION: usize = 200;
/// Lengths are counted in UTF-16 units.
pub const MAX_INSTRUCTIONS: usize = 4000;
/// Bytes of notes the harness keeps.
pub const MEMORY_LIMIT: usize = 4096;

/// The lowest and highest a whole-number field takes.
pub type Range = (i64, i64);
pub const CONCURRENCY: Range = (1, MAX_CONCURRENCY);
pub const COMMAND_TIMEOUT: Range = (1, 3600);
pub const BACKGROUND_AFTER: Range = (0, 3600);
pub const OUTPUT_LIMIT: Range = (1024, 4 * 1024 * 1024);
pub const MAX_TOOL_CALLS: Range = (0, 1000);
pub const SEARCH_HITS: Range = (1, 25);
pub const SEARCH_CHARS: Range = (500, 100_000);
pub const SEARCH_TIMEOUT: Range = (1, 120);
pub const MCP_TIMEOUT: Range = (1, 3600);

/// The whole number a field's text starts with, ignoring what follows.
pub fn parse_int(text: &str) -> Option<i64> {
    let text = text.trim();
    let sign = usize::from(text.starts_with(['-', '+']));
    let digits = text[sign..]
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len() - sign);
    if digits == 0 {
        return None;
    }
    let held = if text.starts_with('-') {
        i64::MIN
    } else {
        i64::MAX
    };
    Some(text[..sign + digits].parse().unwrap_or(held))
}

/// What typing in a number field saves: held to the range, None to save nothing.
pub fn clamped(text: &str, (min, max): Range) -> Option<i64> {
    parse_int(text).map(|n| n.clamp(min, max))
}

/// Whether a number field may keep its text on leaving it. One that may not
/// shows the saved value again.
pub fn in_range(text: &str, min: f64, max: f64) -> bool {
    let value: Option<f64> = text.trim().parse().ok();
    value.is_some_and(|v| v.is_finite() && v >= min && v <= max)
}

/// The share of the context at which a session compacts.
pub fn compact_at(text: &str) -> Option<f64> {
    in_range(text, 0.05, 0.95)
        .then(|| text.trim().parse().ok())
        .flatten()
}

/// The bytes a list of memory notes takes, against [`MEMORY_LIMIT`].
pub fn memory_bytes(notes: &[String]) -> usize {
    notes.iter().map(|n| n.len() + 1).sum()
}

/// Lines of `name<sep>value`; a line without a name is dropped.
pub fn parse_pairs(text: &str, sep: char) -> BTreeMap<String, String> {
    text.split('\n')
        .filter_map(|line| line.split_once(sep))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

/// One argument to a line, blank lines dropped.
pub fn parse_lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether a pasted value counts as given.
fn set(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn from_snippet(name: &str, value: &Value) -> McpServerRecord {
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let field = |k: &str| value[k].as_str().unwrap_or("").to_owned();
    let map = |k: &str| {
        value[k]
            .as_object()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), text(v))).collect())
            .unwrap_or_default()
    };
    let list = |k: &str| -> Vec<String> {
        value[k]
            .as_array()
            .map(|a| a.iter().map(text).collect())
            .unwrap_or_default()
    };
    let kind = field("type");
    let http = matches!(kind.as_str(), "http" | "streamable-http" | "streamableHttp")
        || (!set(&value["command"]) && set(&value["url"]));
    McpServerRecord {
        name: name.to_owned(),
        enabled: Some(value["enabled"] != Value::Bool(false)),
        transport: if http { "http" } else { "stdio" }.into(),
        command: field("command"),
        args: list("args"),
        env: map("env"),
        cwd: field("cwd"),
        url: field("url"),
        headers: map("headers"),
        timeout_s: value["timeout_s"].as_i64().unwrap_or(0),
        read_only: value["read_only"] == Value::Bool(true),
        allow: list("allow"),
        disabled_tools: list("disabled_tools"),
    }
}

/// The servers in pasted JSON: an `mcpServers` object or the servers inside one.
pub fn pasted_servers(text: &str) -> Result<Vec<McpServerRecord>, &'static str> {
    let raw: Value = serde_json::from_str(text).map_err(|_| "That is not valid JSON.")?;
    let root = raw
        .get("mcpServers")
        .filter(|r| !r.is_null())
        .unwrap_or(&raw);
    let Some(root) = root.as_object() else {
        return Err("Paste an mcpServers object, or the servers inside one.");
    };
    let found: Vec<McpServerRecord> = root
        .iter()
        .filter(|(_, v)| v.is_object() || v.is_array())
        .map(|(k, v)| from_snippet(k, v))
        .collect();
    if found.is_empty() {
        return Err("No server was found in that JSON.");
    }
    Ok(found)
}

pub fn can_save_mcp(server: &McpServerRecord) -> bool {
    !server.name.is_empty()
}

/// `pending_time` is true while the time field holds text that is not a time.
pub fn can_save_routine(draft: &RoutineDraft, pending_time: bool) -> bool {
    !draft.name.is_empty() && !draft.prompt.is_empty() && !pending_time
}

/// The name a new agent is made under.
pub fn new_agent_name(agents: &[Agent]) -> String {
    let base = "New agent";
    let taken = |name: &str| agents.iter().any(|a| a.name == name);
    if !taken(base) {
        return base.into();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// The name a copy of an agent is made under.
pub fn copy_name(agents: &[Agent], name: &str) -> String {
    let taken = |new: &str| {
        let new = new.to_lowercase();
        agents.iter().any(|a| a.name.to_lowercase() == new)
    };
    let base = format!("{name} copy");
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

fn changed<T: PartialEq + Clone>(now: &T, was: &T) -> Option<T> {
    (now != was).then(|| now.clone())
}

/// A sampling field: null when cleared, absent when untouched.
fn field<T: PartialEq + Clone>(now: &Option<T>, was: &Option<T>) -> Maybe<T> {
    match changed(now, was) {
        None => Maybe::Absent,
        Some(None) => Maybe::Null,
        Some(Some(v)) => Maybe::Value(v),
    }
}

pub fn agent_patch(now: &Agent, was: &Agent) -> AgentPatch {
    AgentPatch {
        name: changed(&now.name, &was.name),
        enabled: changed(&now.enabled, &was.enabled),
        calls: changed(&now.calls, &was.calls).map_or(Maybe::Absent, Maybe::Value),
        url: changed(&now.url, &was.url),
        key: changed(&now.key, &was.key),
        protocol: changed(&now.protocol, &was.protocol),
        model: changed(&now.model, &was.model),
        effort: changed(&now.effort, &was.effort).map(|e| e.as_str().to_owned()),
        preserve_reasoning: changed(&now.preserve_reasoning, &was.preserve_reasoning),
        temperature: field(&now.temperature, &was.temperature),
        top_p: field(&now.top_p, &was.top_p),
        top_k: field(&now.top_k, &was.top_k),
        repeat_penalty: field(&now.repeat_penalty, &was.repeat_penalty),
        max_tokens: field(&now.max_tokens, &was.max_tokens),
        max_context: field(&now.max_context, &was.max_context),
        seed: field(&now.seed, &was.seed),
        concurrency: changed(&now.concurrency, &was.concurrency),
        description: changed(&now.description, &was.description),
        instructions: changed(&now.instructions, &was.instructions),
    }
}

pub fn config_patch(now: &Config, was: &Config) -> ConfigPatch {
    ConfigPatch {
        agent: changed(&now.agent, &was.agent),
        permissions: changed(&now.permissions, &was.permissions).map(|p| p.as_str().to_owned()),
        toolset: changed(&now.toolset, &was.toolset).map(|t| t.as_str().to_owned()),
        tools: changed(&now.tools, &was.tools),
        compact_at: changed(&now.compact_at, &was.compact_at),
        shell: changed(&now.shell, &was.shell),
        command_timeout_s: changed(&now.command_timeout_s, &was.command_timeout_s),
        background_after_s: changed(&now.background_after_s, &was.background_after_s),
        output_limit_bytes: changed(&now.output_limit_bytes, &was.output_limit_bytes),
        max_tool_calls: changed(&now.max_tool_calls, &was.max_tool_calls),
        subagent_wait: changed(&now.subagent_wait, &was.subagent_wait),
        listen: changed(&now.listen, &was.listen),
    }
}

pub fn mcp_record(s: &McpServer) -> McpServerRecord {
    McpServerRecord {
        name: s.name.clone(),
        enabled: s.enabled,
        transport: s.transport.clone().unwrap_or_else(|| "stdio".into()),
        command: s.command.clone(),
        args: s.args.clone(),
        env: s.env.clone(),
        cwd: s.cwd.clone(),
        url: s.url.clone(),
        headers: s.headers.clone(),
        timeout_s: s.timeout_s,
        read_only: s.read_only,
        allow: s.allow.clone(),
        disabled_tools: s.disabled_tools.clone(),
    }
}

/// A new routine when None.
pub fn routine_draft(from: Option<&Routine>, project: &str) -> RoutineDraft {
    match from {
        Some(r) => RoutineDraft {
            name: r.name.clone(),
            project: r.project.clone(),
            prompt: r.prompt.clone(),
            repeat: r.repeat.clone(),
            time: r.time.clone(),
            day: r.day,
            date: r.date.clone(),
            zone: (!r.zone.is_empty()).then(|| r.zone.clone()),
            mode: r.mode.clone(),
            enabled: r.enabled,
            catch_up: r.catch_up,
        },
        None => RoutineDraft {
            project: project.to_owned(),
            repeat: Repeat::Daily,
            time: "09:00".into(),
            day: 1,
            mode: PermMode::Ask,
            enabled: true,
            catch_up: true,
            ..Default::default()
        },
    }
}
