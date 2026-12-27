//! State, agents, config, search, MCP, memory, routines, allowlist and tools.

use crate::de::{empty, go_maybe_f64, go_opt_f64, null_default};
use crate::{Maybe, PermMode, Timestamp, Toolset};
use std::collections::BTreeMap;

open_enum! {
    pub enum ServerMode { Router = "router", Single = "single", List = "list", Unknown = "unknown", }
    pub enum ModelStatus {
        Unloaded = "unloaded", Loading = "loading", Loaded = "loaded", Sleeping = "sleeping", Downloading = "downloading",
    }
    /// How a request to a model server failed. Empty is no failure.
    pub enum ErrorKind {
        Unreachable = "unreachable", Auth = "auth", NotFound = "not_found", BadRequest = "bad_request",
        ModelLoading = "model_loading", Upstream = "upstream", Malformed = "malformed", Canceled = "canceled",
        Stalled = "stalled", ContextOverflow = "context_overflow", Busy = "busy",
    }
    pub enum McpState { Idle = "idle", Starting = "starting", Running = "running", Failed = "failed", }
    pub enum Repeat { Daily = "daily", Weekdays = "weekdays", Weekly = "weekly", Once = "once", }
}

wire! {
    pub struct Model {
        pub id: String,
        pub status: ModelStatus,
        pub ctx_hint: i64,
        pub ctx_source: String,
        pub modalities: Vec<String>,
        pub failed: bool,
        #[serde(skip_serializing_if = "empty")]
        pub exit_code: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub efforts: Option<Vec<String>>,
    }

    pub struct ModelList {
        pub models: Vec<Model>,
    }

    pub struct Caps {
        pub known: bool,
        pub tool_calls: bool,
        pub parallel_tool_calls: bool,
        pub reasoning_effort: bool,
        pub system_role: bool,
        pub preserve_reasoning: bool,
    }

    pub struct ModelProps {
        pub model: String,
        pub n_ctx: i64,
        pub total_slots: i64,
        pub sleeping: bool,
        pub caps: Caps,
    }

    pub struct Agent {
        pub id: String,
        pub name: String,
        pub enabled: Option<bool>,
        pub calls: Vec<String>,
        pub url: String,
        pub key: String,
        pub protocol: String,
        pub model: String,
        pub effort: String,
        pub preserve_reasoning: Option<bool>,
        #[serde(serialize_with = "go_opt_f64")]
        pub temperature: Option<f64>,
        #[serde(serialize_with = "go_opt_f64")]
        pub top_p: Option<f64>,
        pub top_k: Option<i64>,
        #[serde(serialize_with = "go_opt_f64")]
        pub repeat_penalty: Option<f64>,
        pub max_tokens: Option<i64>,
        pub max_context: Option<i64>,
        pub seed: Option<i64>,
        pub concurrency: Option<i64>,
        pub description: String,
        pub instructions: String,
    }

    /// The agent list and every agent write. `saved` is the record a write stored.
    pub struct Agents {
        pub agents: Vec<Agent>,
        pub agent: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub saved: Option<Agent>,
    }

    /// What one address answered. A failure is reported in the body.
    pub struct AgentProbe {
        pub mode: ServerMode,
        pub build: String,
        pub autoload: bool,
        pub detect_error: String,
        pub detect_kind: ErrorKind,
        pub models: Vec<Model>,
        pub models_error: String,
        pub models_kind: ErrorKind,
    }

    pub struct Protocol {
        pub name: String,
        pub label: String,
        pub hint: String,
        pub sampling: Vec<String>,
        #[serde(skip_serializing_if = "empty")]
        pub default: bool,
    }

    pub struct Config {
        pub agent: String,
        pub permissions: PermMode,
        pub toolset: Toolset,
        pub tools: Vec<String>,
        #[serde(serialize_with = "go_opt_f64")]
        pub compact_at: Option<f64>,
        pub shell: Option<String>,
        pub command_timeout_s: Option<i64>,
        pub background_after_s: Option<i64>,
        pub output_limit_bytes: Option<i64>,
        pub max_tool_calls: Option<i64>,
        pub subagent_wait: bool,
        pub listen: String,
        #[serde(skip_serializing_if = "empty")]
        pub note: String,
    }

    pub struct SearchAccount {
        pub name: String,
        pub url: String,
        pub key: String,
    }

    pub struct Search {
        pub provider: String,
        pub paused: bool,
        pub max_hits: Option<i64>,
        pub max_chars: Option<i64>,
        pub timeout_s: Option<i64>,
        pub providers: Vec<SearchAccount>,
        pub known: Vec<String>,
        pub ready: bool,
    }

    pub struct SearchReply {
        pub search: Search,
    }

    pub struct ProbeResult {
        pub ok: bool,
        #[serde(skip_serializing_if = "empty")]
        pub error: String,
    }

    /// GET /api/state. With `held=1`, what the model server last said is sent
    /// without asking it again.
    pub struct State {
        pub mode: ServerMode,
        pub build: String,
        pub agents: Vec<Agent>,
        pub agent: String,
        pub autoload: bool,
        pub detect_error: String,
        pub detect_kind: ErrorKind,
        pub config: Config,
        pub config_notes: Vec<String>,
        pub search: Search,
        pub projects: Vec<String>,
        pub models: Vec<Model>,
        pub models_error: String,
        pub models_kind: ErrorKind,
        pub protocols: Vec<Protocol>,
        pub os: String,
        pub version: String,
    }

    pub struct Projects {
        pub projects: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub sessions_deleted: Option<i64>,
        #[serde(skip_serializing_if = "empty")]
        pub note: String,
    }

    pub struct Allowlist {
        pub project: String,
        pub prefixes: Vec<String>,
    }

    pub struct McpServer {
        pub name: String,
        pub enabled: Option<bool>,
        pub transport: Option<String>,
        pub command: String,
        pub args: Vec<String>,
        pub env: BTreeMap<String, String>,
        pub cwd: String,
        pub url: String,
        pub headers: BTreeMap<String, String>,
        pub timeout_s: i64,
        pub read_only: bool,
        pub allow: Vec<String>,
        pub disabled_tools: Vec<String>,
        pub problem: String,
        pub state: McpState,
        pub error: String,
        pub tools: Vec<String>,
        pub running: i64,
        pub descriptions: BTreeMap<String, String>,
    }

    pub struct McpServers {
        pub servers: Vec<McpServer>,
    }

    pub struct McpServerInfo {
        pub name: String,
        pub version: String,
        pub protocol: String,
    }

    pub struct McpTool {
        pub name: String,
        pub description: String,
    }

    /// The answer to the Test button. A failure is reported in the body.
    pub struct McpProbe {
        pub ok: bool,
        #[serde(skip_serializing_if = "empty")]
        pub error: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub server: Option<McpServerInfo>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub tools: Option<Vec<McpTool>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub notes: Option<Vec<String>>,
    }

    pub struct Memory {
        pub notes: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub problem: Option<String>,
    }

    pub struct RoutineRun {
        pub at: Timestamp,
        #[serde(skip_serializing_if = "empty")]
        pub session: String,
        #[serde(skip_serializing_if = "empty")]
        pub error: String,
        /// Waiting or running while the run's turn is. Absent from POST .../run.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub state: Option<String>,
    }

    pub struct Routine {
        pub id: String,
        pub name: String,
        pub project: String,
        pub prompt: String,
        pub repeat: Repeat,
        pub time: String,
        /// For weekly, 0 being Sunday.
        pub day: i64,
        #[serde(skip_serializing_if = "empty")]
        pub date: String,
        #[serde(skip_serializing_if = "empty")]
        pub zone: String,
        pub mode: PermMode,
        pub enabled: bool,
        pub catch_up: bool,
        pub next: Timestamp,
        pub runs: Vec<RoutineRun>,
    }

    pub struct Routines {
        pub routines: Vec<Routine>,
    }

    pub struct RoutineSaved {
        pub id: String,
    }

    pub struct ToolParam {
        pub name: String,
        #[serde(rename = "type")]
        pub kind: String,
        pub description: String,
        pub required: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub minimum: Option<i64>,
    }

    pub struct ToolSpec {
        pub name: String,
        pub description: String,
        pub params: Option<Vec<ToolParam>>,
        pub tokens: i64,
    }

    /// GET /api/tools.
    pub struct ToolDebug {
        pub tools: Vec<ToolSpec>,
        pub sent: BTreeMap<String, Vec<String>>,
        pub prompts: BTreeMap<String, String>,
        pub linked: Vec<Vec<String>>,
    }
}

request! {
    pub struct ProjectPath {
        #[serde(deserialize_with = "null_default")]
        pub path: String,
    }

    pub struct ProjectOrder {
        #[serde(deserialize_with = "null_default")]
        pub paths: Vec<String>,
    }

    pub struct AllowRemove {
        #[serde(deserialize_with = "null_default")]
        pub project: String,
        #[serde(deserialize_with = "null_default")]
        pub prefix: String,
    }

    /// POST and PUT /api/agents. An absent field keeps its value and a null
    /// clears the ones that can be cleared.
    pub struct AgentPatch {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub enabled: Option<bool>,
        #[serde(skip_serializing_if = "Maybe::is_absent")]
        pub calls: Maybe<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub key: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub protocol: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub effort: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub preserve_reasoning: Option<bool>,
        #[serde(skip_serializing_if = "Maybe::is_absent", serialize_with = "go_maybe_f64")]
        pub temperature: Maybe<f64>,
        #[serde(skip_serializing_if = "Maybe::is_absent", serialize_with = "go_maybe_f64")]
        pub top_p: Maybe<f64>,
        #[serde(skip_serializing_if = "Maybe::is_absent")]
        pub top_k: Maybe<i64>,
        #[serde(skip_serializing_if = "Maybe::is_absent", serialize_with = "go_maybe_f64")]
        pub repeat_penalty: Maybe<f64>,
        #[serde(skip_serializing_if = "Maybe::is_absent")]
        pub max_tokens: Maybe<i64>,
        #[serde(skip_serializing_if = "Maybe::is_absent")]
        pub max_context: Maybe<i64>,
        #[serde(skip_serializing_if = "Maybe::is_absent")]
        pub seed: Maybe<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub concurrency: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub description: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub instructions: Option<String>,
    }

    pub struct AgentProbeRequest {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub agent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub key: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub protocol: Option<String>,
    }

    pub struct ConfigPatch {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub agent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub permissions: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub toolset: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub tools: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "go_opt_f64")]
        pub compact_at: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub shell: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub command_timeout_s: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub background_after_s: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub output_limit_bytes: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub max_tool_calls: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub subagent_wait: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub listen: Option<String>,
    }

    pub struct SearchAccountPatch {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub key: Option<String>,
    }

    pub struct SearchPatch {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub provider: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub paused: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub max_hits: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub max_chars: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub timeout_s: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub providers: Option<Vec<SearchAccountPatch>>,
    }

    pub struct SearchProbeRequest {
        #[serde(deserialize_with = "null_default")]
        pub provider: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub key: Option<String>,
    }

    /// One MCP server as the dialog writes it.
    pub struct McpServerRecord {
        #[serde(deserialize_with = "null_default")]
        pub name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub enabled: Option<bool>,
        #[serde(deserialize_with = "null_default")]
        pub transport: String,
        #[serde(deserialize_with = "null_default")]
        pub command: String,
        #[serde(deserialize_with = "null_default")]
        pub args: Vec<String>,
        #[serde(deserialize_with = "null_default")]
        pub env: BTreeMap<String, String>,
        #[serde(deserialize_with = "null_default")]
        pub cwd: String,
        #[serde(deserialize_with = "null_default")]
        pub url: String,
        #[serde(deserialize_with = "null_default")]
        pub headers: BTreeMap<String, String>,
        #[serde(deserialize_with = "null_default")]
        pub timeout_s: i64,
        #[serde(deserialize_with = "null_default")]
        pub read_only: bool,
        #[serde(deserialize_with = "null_default")]
        pub allow: Vec<String>,
        #[serde(deserialize_with = "null_default")]
        pub disabled_tools: Vec<String>,
    }

    pub struct McpSave {
        #[serde(deserialize_with = "null_default")]
        pub servers: Vec<McpServerRecord>,
    }

    pub struct MemorySave {
        #[serde(deserialize_with = "null_default")]
        pub base: Vec<String>,
        #[serde(deserialize_with = "null_default")]
        pub notes: Vec<String>,
        #[serde(deserialize_with = "null_default")]
        pub replace: bool,
    }

    /// POST and PUT /api/routines. The id is in the path.
    pub struct RoutineDraft {
        #[serde(deserialize_with = "null_default")]
        pub name: String,
        #[serde(deserialize_with = "null_default")]
        pub project: String,
        #[serde(deserialize_with = "null_default")]
        pub prompt: String,
        #[serde(deserialize_with = "null_default")]
        pub repeat: Repeat,
        #[serde(deserialize_with = "null_default")]
        pub time: String,
        #[serde(deserialize_with = "null_default")]
        pub day: i64,
        #[serde(deserialize_with = "null_default")]
        pub date: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub zone: Option<String>,
        #[serde(deserialize_with = "null_default")]
        pub mode: PermMode,
        #[serde(deserialize_with = "null_default")]
        pub enabled: bool,
        #[serde(deserialize_with = "null_default")]
        pub catch_up: bool,
    }
}
