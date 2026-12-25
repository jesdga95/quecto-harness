//! config.json as it is written, and the way to and from the resolved values.

use crate::address::{valid_address, valid_listen};
use crate::types::*;
use gostd::text::{float_g, quote, trim};
use gostd::{go_struct, path};
use std::collections::HashSet;
use std::time::Duration;

go_struct! {
    /// config.json. A field that is None is absent and takes the default. The
    /// lists are always written, so a saved file names every field.
    pub struct File {
        pub listen: Option<String> => "listen" omitempty,
        pub agents: Vec<FileAgent> => "agents",
        pub agent: Option<String> => "agent" omitempty,
        pub permissions: Option<String> => "permissions" omitempty,
        pub toolset: Option<String> => "toolset" omitempty,
        pub tools: Vec<String> => "tools" omitempty,
        pub compact_at: Option<f64> => "compact_at" omitempty,
        pub shell: Option<String> => "shell" omitempty,
        pub command_timeout_s: Option<i64> => "command_timeout_s" omitempty,
        pub background_after_s: Option<i64> => "background_after_s" omitempty,
        pub output_limit_bytes: Option<i64> => "output_limit_bytes" omitempty,
        pub max_tool_calls: Option<i64> => "max_tool_calls" omitempty,
        pub subagent_wait: Option<bool> => "subagent_wait" omitempty,
        pub search: Option<FileSearch> => "search" omitempty,
        pub projects: Vec<String> => "projects",
    }

    /// One entry of the agents list.
    pub struct FileAgent {
        pub id: Option<String> => "id" omitempty,
        pub name: Option<String> => "name" omitempty,
        pub enabled: Option<bool> => "enabled" omitempty,
        pub calls: Vec<String> => "calls" omitempty,
        pub url: Option<String> => "url" omitempty,
        pub key: Option<String> => "key" omitempty,
        pub protocol: Option<String> => "protocol" omitempty,
        pub model: Option<String> => "model" omitempty,
        pub effort: Option<String> => "effort" omitempty,
        pub preserve_reasoning: Option<bool> => "preserve_reasoning" omitempty,
        pub temperature: Option<f64> => "temperature" omitempty,
        pub top_p: Option<f64> => "top_p" omitempty,
        pub top_k: Option<i64> => "top_k" omitempty,
        pub repeat_penalty: Option<f64> => "repeat_penalty" omitempty,
        pub max_tokens: Option<i64> => "max_tokens" omitempty,
        pub max_context: Option<i64> => "max_context" omitempty,
        pub seed: Option<i64> => "seed" omitempty,
        pub concurrency: Option<i64> => "concurrency" omitempty,
        pub description: Option<String> => "description" omitempty,
        pub instructions: Option<String> => "instructions" omitempty,
    }

    /// The search block.
    pub struct FileSearch {
        pub provider: Option<String> => "provider" omitempty,
        pub paused: Option<bool> => "paused" omitempty,
        pub max_hits: Option<i64> => "max_hits" omitempty,
        pub max_chars: Option<i64> => "max_chars" omitempty,
        pub timeout_s: Option<i64> => "timeout_s" omitempty,
        pub providers: Vec<FileSearchAccount> => "providers",
    }

    /// One provider's address and credential.
    pub struct FileSearchAccount {
        pub name: Option<String> => "name" omitempty,
        pub url: Option<String> => "url" omitempty,
        pub key: Option<String> => "key" omitempty,
    }
}

type Notes = Vec<String>;

/// The value when it lies in the range, or None and a note.
fn in_range(
    value: Option<i64>,
    min: i64,
    max: i64,
    label: &str,
    tail: &str,
    notes: &mut Notes,
) -> Option<i64> {
    let n = value?;
    if (min..=max).contains(&n) {
        return Some(n);
    }
    notes.push(format!("{label} {n} is outside {min} to {max}, {tail}"));
    None
}

const TO_SERVER: &str = "leaving it to the model server";

fn seconds(n: i64) -> Duration {
    Duration::from_secs(n.unsigned_abs())
}

impl File {
    /// Folds the file over the defaults. A value out of range falls back and
    /// gives one note, so a file edited by hand does not fail startup.
    pub fn resolve(&self, d: &Config) -> (Config, Vec<String>) {
        let mut c = d.clone();
        let mut notes = Notes::new();

        if let Some(v) = &self.listen {
            if valid_listen(v) {
                c.listen.clone_from(v);
            } else {
                notes.push(format!(
                    "listen {} is not a host:port with a port from 1 to 65535, using {}",
                    quote(v),
                    d.listen
                ));
            }
        }
        c.agents = resolve_agents(&self.agents, &mut notes);
        if let Some(v) = &self.agent {
            c.agent_id.clone_from(v);
        }
        if c.agent().is_none() && !c.agent_id.is_empty() {
            notes.push(format!(
                "agent {} is not in the agent list",
                quote(&c.agent_id)
            ));
        }
        // The selection is an agent that can answer, and falls to the first that can.
        if !c.agent().is_some_and(|a| a.enabled) {
            c.select_first_enabled();
        }
        if let Some(v) = &self.permissions {
            if valid_mode(v) {
                c.mode = v.as_str().into();
            } else {
                notes.push(format!(
                    "permissions {} is not ask, allowlist or full, using ask",
                    quote(v)
                ));
            }
        }
        if let Some(v) = &self.toolset {
            if valid_toolset(v) {
                c.toolset = v.as_str().into();
            } else {
                notes.push(format!(
                    "toolset {} is not {TOOLSET_NAMES}, using full",
                    quote(v)
                ));
            }
        }
        c.tools.clone_from(&self.tools);
        if c.toolset == Toolset::Custom && c.tools.is_empty() {
            notes.push("toolset custom names no tools, using full".to_owned());
            c.toolset = Toolset::Full;
        }
        if let Some(v) = self.compact_at {
            if (0.05..=0.95).contains(&v) {
                c.compact_at = v;
            } else {
                notes.push(format!(
                    "compact_at {} is outside 0.05 to 0.95, using 0.8",
                    float_g(v)
                ));
            }
        }
        if let Some(v) = &self.shell {
            if path::is_abs(v) {
                c.shell.clone_from(v);
            } else {
                notes.push(format!(
                    "shell {} is not an absolute path, using /bin/sh",
                    quote(v)
                ));
                c.shell = "/bin/sh".to_owned();
            }
        }
        let n = &mut notes;
        if let Some(v) = in_range(
            self.command_timeout_s,
            1,
            3600,
            "command_timeout_s",
            "using 120",
            n,
        ) {
            c.command_timeout = seconds(v);
        }
        if let Some(v) = in_range(
            self.background_after_s,
            0,
            3600,
            "background_after_s",
            "using 30",
            n,
        ) {
            c.background_after = seconds(v);
        }
        if let Some(v) = in_range(
            self.output_limit_bytes,
            1024,
            4_194_304,
            "output_limit_bytes",
            "using 16384",
            n,
        ) {
            c.output_limit_bytes = v;
        }
        if let Some(v) = in_range(
            self.max_tool_calls,
            0,
            1000,
            "max_tool_calls",
            "using 50",
            n,
        ) {
            c.max_tool_calls = v;
        }
        c.subagent_wait = self.subagent_wait.unwrap_or(c.subagent_wait);
        if let Some(f) = &self.search {
            c.search = resolve_search(f, &d.search, &mut notes);
        }
        if !self.projects.is_empty() {
            c.projects = Vec::new();
        }
        for p in &self.projects {
            if !path::is_abs(p) {
                notes.push(format!(
                    "project {} is not an absolute path, dropped",
                    quote(p)
                ));
                continue;
            }
            let clean = path::clean(p);
            if !c.projects.contains(&clean) {
                c.projects.push(clean);
            }
        }
        (c, notes)
    }
}

/// Folds each entry over the agent defaults. A bad value falls back with one
/// note; only a repeated id costs the entry, since two agents that cannot be
/// told apart cannot both be selected.
fn resolve_agents(list: &[FileAgent], notes: &mut Notes) -> Vec<Agent> {
    let mut seen = HashSet::new();
    let mut out: Vec<Agent> = Vec::with_capacity(list.len());
    for f in list {
        let mut a = Agent {
            name: trim(f.name.as_deref().unwrap_or_default()).to_owned(),
            id: trim(f.id.as_deref().unwrap_or_default()).to_owned(),
            ..Agent::default()
        };
        if a.id.is_empty() {
            a.id = new_agent_id();
            notes.push(format!(
                "agent {} had no id, using {}",
                quote(&a.name),
                a.id
            ));
        }
        if !seen.insert(a.id.clone()) {
            notes.push(format!(
                "agent {} repeats id {}, dropped",
                quote(&a.name),
                a.id
            ));
            continue;
        }
        if a.name.is_empty() {
            a.name = "Agent".to_owned();
            notes.push(format!(
                "agent {} has no name, using {}",
                a.id,
                quote(&a.name)
            ));
        }
        fill_agent(&mut a, f, notes);
        out.push(a);
    }
    // A list written before an agent was removed does not count it.
    for a in &mut out {
        let name = quote(&a.name);
        a.calls.retain(|id| {
            let known = seen.contains(id);
            if !known {
                notes.push(format!("agent {name} calls unknown agent {id}, dropped"));
            }
            known
        });
    }
    out
}

fn fill_agent(a: &mut Agent, f: &FileAgent, notes: &mut Notes) {
    let who = format!("agent {}", quote(&a.name));
    a.enabled = f.enabled.unwrap_or(a.enabled);
    a.calls.clone_from(&f.calls);
    // A blank address is an agent still being filled in, not a bad value.
    if let Some(v) = f.url.as_deref().filter(|v| !trim(v).is_empty()) {
        match valid_address(v) {
            Some(url) => a.url = url,
            None => notes.push(format!(
                "{who} address {} is not an http or https URL with a host, clearing it",
                quote(v)
            )),
        }
    }
    a.key = f.key.clone().unwrap_or_default();
    if let Some(v) = &f.protocol {
        if llm::is_protocol(v) {
            a.protocol.clone_from(v);
        } else {
            notes.push(format!(
                "{who} protocol {} is not {}, using {}",
                quote(v),
                llm::protocol_names(),
                a.protocol
            ));
        }
    }
    a.model = f.model.clone().unwrap_or_default();
    if let Some(v) = &f.effort {
        if llm::valid_effort(v) {
            a.effort = v.as_str().into();
        } else {
            notes.push(format!(
                "{who} effort {} is not {EFFORT_NAMES}, using medium",
                quote(v)
            ));
        }
    }
    a.preserve_reasoning = f.preserve_reasoning.unwrap_or(a.preserve_reasoning);
    let mut float = |value: Option<f64>, max: f64, field: &str| {
        let v = value?;
        if (0.0..=max).contains(&v) {
            return Some(v);
        }
        notes.push(format!(
            "{who} {field} {} is outside 0 to {max}, {TO_SERVER}",
            float_g(v)
        ));
        None
    };
    a.temperature = float(f.temperature, 2.0, "temperature");
    a.top_p = float(f.top_p, 1.0, "top_p");
    a.top_k = in_range(f.top_k, 0, 1000, &format!("{who} top_k"), TO_SERVER, notes);
    if let Some(v) = f.repeat_penalty {
        if (0.0..=2.0).contains(&v) {
            a.repeat_penalty = Some(v);
        } else {
            notes.push(format!(
                "{who} repeat_penalty {} is outside 0 to 2, {TO_SERVER}",
                float_g(v)
            ));
        }
    }
    a.max_tokens = in_range(
        f.max_tokens,
        1,
        1_000_000,
        &format!("{who} max_tokens"),
        TO_SERVER,
        notes,
    );
    let label = format!("{who} max_context");
    a.max_context = in_range(
        f.max_context,
        CONTEXT_FLOOR,
        CONTEXT_CEILING,
        &label,
        "taking what the model server reports",
        notes,
    );
    a.seed = f.seed;
    let label = format!("{who} concurrency");
    let tail = format!("using {DEFAULT_CONCURRENCY}");
    if let Some(v) = in_range(f.concurrency, 1, MAX_CONCURRENCY, &label, &tail, notes) {
        a.concurrency = v;
    }
    a.description = cut_line(
        f.description.as_deref().unwrap_or_default(),
        MAX_DESCRIPTION,
    )
    .to_owned();
    a.instructions = trim(f.instructions.as_deref().unwrap_or_default()).to_owned();
}

/// Folds the search block over the defaults. Every provider keeps an account,
/// so a file written before a provider existed gains its row on the next write.
fn resolve_search(f: &FileSearch, d: &Search, notes: &mut Notes) -> Search {
    let mut c = d.clone();
    if let Some(v) = &f.provider {
        // Empty is off, not a bad value: the accounts keep their keys.
        c.provider = String::new();
        if search::valid_name(v) {
            c.provider.clone_from(v);
        } else if !v.is_empty() {
            notes.push(format!(
                "provider {} is not in the list of allowed providers, leaving search off",
                quote(v)
            ));
        }
    }
    c.paused = f.paused.unwrap_or(c.paused);
    let tail = format!("using {DEFAULT_SEARCH_MAX_HITS}");
    if let Some(v) = in_range(f.max_hits, 1, MAX_SEARCH_MAX_HITS, "max_hits", &tail, notes) {
        c.max_hits = v;
    }
    let tail = format!("using {DEFAULT_SEARCH_MAX_CHARS}");
    if let Some(v) = in_range(
        f.max_chars,
        MIN_SEARCH_MAX_CHARS,
        MAX_SEARCH_MAX_CHARS,
        "max_chars",
        &tail,
        notes,
    ) {
        c.max_chars = v;
    }
    let tail = format!("using {}", DEFAULT_SEARCH_TIMEOUT.as_secs());
    if let Some(v) = in_range(
        f.timeout_s,
        1,
        MAX_SEARCH_TIMEOUT_S,
        "timeout_s",
        &tail,
        notes,
    ) {
        c.timeout = seconds(v);
    }

    c.accounts = Vec::new();
    for account in &f.providers {
        let name = account.name.as_deref().unwrap_or_default();
        let who = format!("search account {}", quote(name));
        if !search::valid_name(name) {
            notes.push(format!(
                "{who} is not in the list of allowed providers, dropped"
            ));
            continue;
        }
        let mut a = default_account(name);
        if c.accounts.iter().any(|b| b.name == a.name) {
            notes.push(format!("{who} appears twice, keeping the first"));
            continue;
        }
        // An empty address is the default, not a bad value.
        if let Some(v) = account.url.as_deref().filter(|v| !trim(v).is_empty()) {
            match valid_address(v) {
                Some(url) => a.url = url,
                None => notes.push(format!(
                    "{who} address {} is not an http or https URL with a host, using {}",
                    quote(v),
                    a.url
                )),
            }
        }
        a.key = account.key.clone().unwrap_or_default();
        c.accounts.push(a);
    }
    for a in default_accounts() {
        if !c.accounts.iter().any(|b| b.name == a.name) {
            c.accounts.push(a);
        }
    }
    c
}

impl Config {
    /// The inverse of `File::resolve`, with every field written. A sampling
    /// value left to the model server is the one thing absent.
    pub fn file(&self) -> File {
        let s = &self.search;
        let secs = |d: Duration| Some(d.as_secs() as i64);
        let text = |v: &str| Some(v.to_owned());
        File {
            listen: text(&self.listen),
            agents: self.agents.iter().map(agent_file).collect(),
            agent: text(&self.agent_id),
            permissions: text(self.mode.as_str()),
            toolset: text(self.toolset.as_str()),
            tools: self.tools.clone(),
            compact_at: Some(self.compact_at),
            shell: text(&self.shell),
            command_timeout_s: secs(self.command_timeout),
            background_after_s: secs(self.background_after),
            output_limit_bytes: Some(self.output_limit_bytes),
            max_tool_calls: Some(self.max_tool_calls),
            subagent_wait: Some(self.subagent_wait),
            search: Some(FileSearch {
                provider: text(&s.provider),
                paused: Some(s.paused),
                max_hits: Some(s.max_hits),
                max_chars: Some(s.max_chars),
                timeout_s: secs(s.timeout),
                providers: s
                    .accounts
                    .iter()
                    .map(|a| FileSearchAccount {
                        name: text(&a.name),
                        url: text(&a.url),
                        key: text(&a.key),
                    })
                    .collect(),
            }),
            projects: self.projects.clone(),
        }
    }
}

fn agent_file(a: &Agent) -> FileAgent {
    let text = |v: &str| Some(v.to_owned());
    FileAgent {
        id: text(&a.id),
        name: text(&a.name),
        enabled: Some(a.enabled),
        calls: a.calls.clone(),
        url: text(&a.url),
        key: text(&a.key),
        protocol: text(&a.protocol),
        model: text(&a.model),
        effort: text(a.effort.as_str()),
        preserve_reasoning: Some(a.preserve_reasoning),
        temperature: a.temperature,
        top_p: a.top_p,
        top_k: a.top_k,
        repeat_penalty: a.repeat_penalty,
        max_tokens: a.max_tokens,
        max_context: a.max_context,
        seed: a.seed,
        concurrency: Some(a.concurrency),
        description: text(&a.description),
        instructions: text(&a.instructions),
    }
}
