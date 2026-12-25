//! The resolved configuration. Every field is usable as it stands.

use gostd::text::{cut, trim};
pub use protocol::{Effort, PermMode as Mode, Toolset, WorkMode};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

/// The values the effort, toolset and mode fields accept, for the note a
/// rejected one produces.
pub const EFFORT_NAMES: &str = "auto, off, low, medium, high or xhigh";
pub const TOOLSET_NAMES: &str = "full, minimal, readonly or custom";

/// How many tasks one agent runs at once. The ceiling is where a hosted
/// endpoint starts refusing rather than answering.
pub const DEFAULT_CONCURRENCY: i64 = 1;
pub const MAX_CONCURRENCY: i64 = 16;

/// The most bytes of the line an agent is described by.
pub const MAX_DESCRIPTION: usize = 200;

/// What a context override is accepted within. A window below the cost of a
/// system prompt would compact a session that has said nothing yet.
pub const CONTEXT_FLOOR: i64 = 1024;
pub const CONTEXT_CEILING: i64 = 10_000_000;

/// What search starts at and resolves within. One request is billed for ten
/// results, so asking for fewer costs the same.
pub const DEFAULT_SEARCH_MAX_HITS: i64 = 10;
pub const MAX_SEARCH_MAX_HITS: i64 = 25;
pub const DEFAULT_SEARCH_MAX_CHARS: i64 = 4000;
pub const MAX_SEARCH_MAX_CHARS: i64 = 100_000;
pub const MIN_SEARCH_MAX_CHARS: i64 = 500;
pub const DEFAULT_SEARCH_TIMEOUT: Duration = Duration::from_secs(20);
pub const MAX_SEARCH_TIMEOUT_S: i64 = 120;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub listen: String,
    pub agents: Vec<Agent>,
    /// The active agent, empty when none is chosen.
    pub agent_id: String,
    pub mode: Mode,
    /// The one a new session is created with. A session keeps its own, since a
    /// list that changes would lose the prompt cache and leave calls in the
    /// history to tools no longer sent.
    pub toolset: Toolset,
    /// The person's own pick, read when the toolset is custom.
    pub tools: Vec<String>,
    pub compact_at: f64,
    pub shell: String,
    pub command_timeout: Duration,
    /// How long a bash call is waited on before it moves to the background and
    /// the turn goes on. Zero waits for the timeout.
    pub background_after: Duration,
    pub output_limit_bytes: i64,
    /// Bounds the tool calls one turn may make. Zero is no bound.
    pub max_tool_calls: i64,
    /// Whether a subagent call that does not say waits for its result.
    pub subagent_wait: bool,
    pub search: Search,
    pub projects: Vec<String>,
}

/// Where a web search goes. Every provider keeps its own account, so naming
/// another and coming back does not cost the first one's key.
#[derive(Debug, Clone, PartialEq)]
pub struct Search {
    /// Empty is off.
    pub provider: String,
    /// Turns search off and keeps the provider named.
    pub paused: bool,
    pub max_hits: i64,
    pub max_chars: i64,
    pub timeout: Duration,
    pub accounts: Vec<SearchAccount>,
}

/// One provider's address and credential.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchAccount {
    pub name: String,
    pub url: String,
    pub key: String,
}

impl Search {
    /// The account the named provider uses.
    pub fn account(&self) -> Option<&SearchAccount> {
        if self.provider.is_empty() {
            return None;
        }
        self.accounts.iter().find(|a| a.name == self.provider)
    }

    /// Whether a turn is offered web_search. Without a key the endpoint answers
    /// every request with a price, so an offered tool would only fail.
    pub fn enabled(&self) -> bool {
        !self.paused
            && search::valid_name(&self.provider)
            && self.account().is_some_and(|a| !a.key.is_empty())
    }
}

/// One account per provider, at its default address.
pub(crate) fn default_accounts() -> Vec<SearchAccount> {
    search::NAMES.iter().map(|n| default_account(n)).collect()
}

pub(crate) fn default_account(name: &str) -> SearchAccount {
    SearchAccount {
        name: name.to_owned(),
        url: search::default_url(name).to_owned(),
        key: String::new(),
    }
}

/// One model server the harness can answer with: where it is, what key opens
/// it, which model, and how that model is asked.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    /// Whether the agent may answer. A disabled one keeps its settings, cannot
    /// be selected, and is not named to the agents that hand out work.
    pub enabled: bool,
    /// The agents this one may hand work to, by id.
    pub calls: Vec<String>,
    pub url: String,
    pub key: String,
    /// What the address speaks. It is named rather than found: two of the
    /// protocols answer the same model list at the same address.
    pub protocol: String,
    pub model: String,
    pub effort: Effort,
    pub preserve_reasoning: bool,
    /// Sampling. None is left out of the request, so the model server's own
    /// value stands.
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<i64>,
    pub repeat_penalty: Option<f64>,
    pub max_tokens: Option<i64>,
    pub seed: Option<i64>,
    /// The window a session is measured against. None takes what the model
    /// server reports.
    pub max_context: Option<i64>,
    /// How many live sessions this agent runs at once.
    pub concurrency: i64,
    /// What this agent is for, in one line, as the agents that may hand it work
    /// are told.
    pub description: String,
    /// Follows the built-in system prompt in the same message.
    pub instructions: String,
}

/// What a new agent starts as.
impl Default for Agent {
    fn default() -> Self {
        Agent {
            id: String::new(),
            name: String::new(),
            enabled: true,
            calls: Vec::new(),
            url: String::new(),
            key: String::new(),
            protocol: llm::default_protocol().to_owned(),
            model: String::new(),
            effort: Effort::Medium,
            preserve_reasoning: true,
            temperature: None,
            top_p: None,
            top_k: None,
            repeat_penalty: None,
            max_tokens: None,
            seed: None,
            max_context: None,
            concurrency: DEFAULT_CONCURRENCY,
            description: String::new(),
            instructions: String::new(),
        }
    }
}

impl Agent {
    /// The size a session's context is measured against and where it came from,
    /// given what the model server reported. Zero is unknown.
    pub fn window<'a>(&self, reported: i64, source: &'a str) -> (i64, &'a str) {
        match self.max_context {
            Some(n) if n > 0 => (n, "agent"),
            _ if reported > 0 => (reported, source),
            _ => (0, ""),
        }
    }
}

impl Config {
    /// The active agent.
    pub fn agent(&self) -> Option<&Agent> {
        self.agent_by_id(&self.agent_id)
    }

    pub fn agent_by_id(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|a| !id.is_empty() && a.id == id)
    }

    /// Points the harness at the first agent that can answer, or at none.
    pub(crate) fn select_first_enabled(&mut self) {
        let first = self.agents.iter().find(|a| a.enabled);
        self.agent_id = first.map(|a| a.id.clone()).unwrap_or_default();
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "127.0.0.1:7331".to_owned(),
            agents: Vec::new(),
            agent_id: String::new(),
            mode: Mode::Ask,
            toolset: Toolset::Full,
            tools: Vec::new(),
            compact_at: 0.8,
            shell: default_shell(),
            command_timeout: Duration::from_secs(120),
            background_after: Duration::from_secs(30),
            output_limit_bytes: 16384,
            max_tool_calls: 50,
            subagent_wait: false,
            search: Search {
                provider: String::new(),
                paused: false,
                max_hits: DEFAULT_SEARCH_MAX_HITS,
                max_chars: DEFAULT_SEARCH_MAX_CHARS,
                timeout: DEFAULT_SEARCH_TIMEOUT,
                accounts: default_accounts(),
            },
            projects: Vec::new(),
        }
    }
}

/// $SHELL when it is an absolute path to an executable, since that is the shell
/// the user's aliases and PATH were written for.
fn default_shell() -> String {
    let shell = std::env::var("SHELL").unwrap_or_default();
    let runs = |info: std::fs::Metadata| !info.is_dir() && info.permissions().mode() & 0o111 != 0;
    if shell.starts_with('/') && std::fs::metadata(&shell).is_ok_and(runs) {
        return shell;
    }
    "/bin/sh".to_owned()
}

pub fn valid_mode(s: &str) -> bool {
    !matches!(Mode::from(s), Mode::Other(_))
}

pub fn valid_toolset(s: &str) -> bool {
    !matches!(Toolset::from(s), Toolset::Other(_))
}

pub fn valid_work_mode(s: &str) -> bool {
    !matches!(WorkMode::from(s), WorkMode::Other(_))
}

/// An id for an agent. It is not taken from the name, so a rename moves nothing.
pub fn new_agent_id() -> String {
    format!("agt_{}", gostd::base32_id::<10>(16))
}

/// The first line of text, bounded to n bytes.
pub(crate) fn cut_line(text: &str, n: usize) -> &str {
    let line = trim(trim(text).split('\n').next().unwrap_or_default());
    trim(cut(line, n))
}
