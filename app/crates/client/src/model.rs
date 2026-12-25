//! What the screens read. Closed values have their fallbacks applied, and each
//! type serialises with camel case field names.

use crate::plan::Plan;
use protocol::{
    AttachmentKind, DecisionKind, Effort, FileKind, PermMode, ProcessStatus, ServerMode,
    TodoStatus, Toolset, WorkMode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use protocol::{
    Allowlist, Breakdown, GitActionReply, GitBranch, GitBranches, GitCommit, GitCommitFile,
    GitDraft, GitFile, GitHunk, GitHunkRef, GitStatus, McpProbe, McpServer, McpServerRecord,
    Memory, ModelProps, ProbeResult, ProjectDir, Routine, RoutineDraft, RoutineRun, ToolDebug,
    ToolParam, ToolSpec,
};

/// A session's state as the interface draws it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnStatus {
    #[default]
    Idle,
    Loading,
    Thinking,
    Streaming,
    Running,
    Waiting,
    Compacting,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub status: protocol::ModelStatus,
    pub vision: bool,
    pub ctx: i64,
    pub ctx_is_hint: bool,
    pub efforts: Option<Vec<Effort>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Project {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Child {
    pub id: String,
    pub title: String,
    pub agent: String,
    pub status: TurnStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Session {
    pub id: String,
    pub project: String,
    pub model: String,
    pub title: String,
    pub updated: String,
    pub parent: String,
    pub children: Vec<Child>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub calls: Vec<String>,
    pub url: String,
    pub key: String,
    pub protocol: String,
    pub model: String,
    pub effort: Effort,
    pub preserve_reasoning: bool,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<i64>,
    pub repeat_penalty: Option<f64>,
    pub max_tokens: Option<i64>,
    pub max_context: Option<i64>,
    pub seed: Option<i64>,
    pub concurrency: i64,
    pub description: String,
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub mode: ServerMode,
    pub models: Vec<Model>,
    pub detect_error: String,
    pub detect_kind: String,
    pub models_error: String,
    pub models_kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Config {
    pub listen: String,
    pub agent: String,
    pub permissions: PermMode,
    pub toolset: Toolset,
    pub tools: Vec<String>,
    pub compact_at: f64,
    pub max_tool_calls: i64,
    pub subagent_wait: bool,
    pub shell: String,
    pub command_timeout_s: i64,
    pub background_after_s: i64,
    pub output_limit_bytes: i64,
    pub projects: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SearchConfig {
    pub provider: String,
    pub paused: bool,
    pub max_hits: i64,
    pub max_chars: i64,
    pub timeout_s: i64,
    pub providers: Vec<protocol::SearchAccount>,
    pub known: Vec<String>,
    pub ready: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProtocolInfo {
    pub name: String,
    pub label: String,
    pub hint: String,
    pub sampling: Vec<String>,
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub mode: ServerMode,
    pub detect_error: String,
    pub detect_kind: String,
    pub models_error: String,
    pub models_kind: String,
    pub config: Config,
    pub search: SearchConfig,
    pub agents: Vec<Agent>,
    pub projects: Vec<Project>,
    pub models: Vec<Model>,
    pub protocols: Vec<ProtocolInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Attached {
    pub path: String,
    pub kind: AttachmentKind,
    pub bytes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Steer {
    pub id: String,
    pub text: String,
    pub files: Vec<Attached>,
    pub from: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Sent {
    pub queued: bool,
    pub seq: i64,
    pub files: Vec<Attached>,
    pub steers: Vec<Steer>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProcNotice {
    pub id: String,
    pub status: ProcessStatus,
    pub exit_code: Option<i64>,
    pub tail: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportNotice {
    pub session: String,
    pub agent: String,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Process {
    pub id: String,
    pub call: String,
    pub command: String,
    pub pid: i64,
    pub status: ProcessStatus,
    pub started_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub bytes: i64,
    pub tail: Vec<String>,
    pub tail_cut: bool,
    pub spill: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Usage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<i64>,
    pub n_ctx: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tok_per_s: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_pct: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub breakdown: Option<BreakdownParts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compactable: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BreakdownParts {
    pub system: i64,
    pub rules: i64,
    pub tools: i64,
    pub messages: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Compacted {
    pub before: i64,
    pub after: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestCost {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<i64>,
    pub first_ms: i64,
    pub gen_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compacted: Option<Compacted>,
}

/// What one turn spent.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCost {
    pub tokens: i64,
    pub ms: i64,
    pub tok_per_s: f64,
    pub requests: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unrecorded: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gen_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_request: Option<Vec<RequestCost>>,
}

/// The subagent a call started and where it has got to.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ChildRef {
    pub session: String,
    pub agent: String,
    pub status: TurnStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserItem {
    pub id: String,
    /// Names the entry to the harness. Zero until it has stored the message.
    pub seq: i64,
    pub text: String,
    pub files: Vec<Attached>,
    pub edited: bool,
    /// The agent that sent it. Empty is the person.
    pub from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    pub steer: bool,
}

/// A background process that ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcItem {
    pub id: String,
    pub seq: i64,
    pub proc: String,
    pub status: ProcessStatus,
    pub exit_code: Option<i64>,
    pub tail: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

/// A background subagent's answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ReportItem {
    pub id: String,
    pub seq: i64,
    pub session: String,
    pub agent: String,
    pub title: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AssistantItem {
    pub id: String,
    pub text: String,
    pub streaming: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<TurnCost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ReasoningItem {
    pub id: String,
    pub text: String,
    pub tokens: i64,
    pub open: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolItem {
    pub id: String,
    pub name: String,
    pub args: Map<String, Value>,
    pub output: String,
    pub exit_code: Option<i64>,
    pub truncated: bool,
    pub running: bool,
    /// The arguments are still arriving, and args holds what has come.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ran_ms: Option<i64>,
    /// Set on a question or plan that is waiting, and is the id its answer is posted to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_index: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child: Option<ChildRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PermissionItem {
    pub id: String,
    pub tool: String,
    pub command: String,
    pub prefix: String,
    pub description: String,
    /// None while the card is waiting.
    pub outcome: Option<String>,
    /// The subagent that asked. Empty is this conversation's own turn.
    pub agent: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CompactionItem {
    pub id: String,
    pub before: i64,
    pub after: i64,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModeItem {
    pub id: String,
    pub mode: WorkMode,
    pub kickoff: bool,
    pub title: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StatusItem {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ErrorItem {
    pub id: String,
    pub message: String,
}

/// One row of a transcript.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum TranscriptItem {
    User(UserItem),
    Proc(ProcItem),
    Report(ReportItem),
    Assistant(AssistantItem),
    Reasoning(ReasoningItem),
    Tool(ToolItem),
    Permission(PermissionItem),
    Compaction(CompactionItem),
    Mode(ModeItem),
    Status(StatusItem),
    Error(ErrorItem),
}

impl TranscriptItem {
    pub fn id(&self) -> &str {
        match self {
            Self::User(i) => &i.id,
            Self::Proc(i) => &i.id,
            Self::Report(i) => &i.id,
            Self::Assistant(i) => &i.id,
            Self::Reasoning(i) => &i.id,
            Self::Tool(i) => &i.id,
            Self::Permission(i) => &i.id,
            Self::Compaction(i) => &i.id,
            Self::Mode(i) => &i.id,
            Self::Status(i) => &i.id,
            Self::Error(i) => &i.id,
        }
    }

    pub(crate) fn id_mut(&mut self) -> &mut String {
        match self {
            Self::User(i) => &mut i.id,
            Self::Proc(i) => &mut i.id,
            Self::Report(i) => &mut i.id,
            Self::Assistant(i) => &mut i.id,
            Self::Reasoning(i) => &mut i.id,
            Self::Tool(i) => &mut i.id,
            Self::Permission(i) => &mut i.id,
            Self::Compaction(i) => &mut i.id,
            Self::Mode(i) => &mut i.id,
            Self::Status(i) => &mut i.id,
            Self::Error(i) => &mut i.id,
        }
    }

    pub fn as_tool(&self) -> Option<&ToolItem> {
        match self {
            Self::Tool(t) => Some(t),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::Proc(_) => "proc",
            Self::Report(_) => "report",
            Self::Assistant(_) => "assistant",
            Self::Reasoning(_) => "reasoning",
            Self::Tool(_) => "tool",
            Self::Permission(_) => "permission",
            Self::Compaction(_) => "compaction",
            Self::Mode(_) => "mode",
            Self::Status(_) => "status",
            Self::Error(_) => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    pub session: Session,
    pub items: Vec<TranscriptItem>,
    pub usage: Usage,
    pub todos: Vec<Todo>,
    pub status: TurnStatus,
    pub replying: bool,
    pub answer_now: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_since: Option<i64>,
    pub steers: Vec<Steer>,
    pub mode: WorkMode,
    /// None is the agent's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routine_mode: Option<PermMode>,
    pub toolset: Toolset,
    pub tools: Vec<String>,
    pub draft: Option<Plan>,
}

/// One event as the screens take it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    Delta {
        text: String,
    },
    Reasoning {
        text: String,
    },
    AnswerNow {
        available: bool,
    },
    ToolCall {
        id: String,
        name: String,
        args: Map<String, Value>,
    },
    ToolArgs {
        id: String,
        name: String,
        args: Map<String, Value>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        partial: bool,
    },
    ToolStart {
        id: String,
        name: String,
        timeout_s: Option<i64>,
    },
    ToolOutput {
        id: String,
        output: String,
        exit_code: Option<i64>,
        truncated: bool,
        meta: Option<Map<String, Value>>,
    },
    Permission {
        id: String,
        tool: String,
        command: String,
        prefix: String,
        description: String,
        agent: String,
    },
    PermissionDone {
        id: String,
        outcome: String,
    },
    Question {
        id: String,
        ask: String,
        index: i64,
    },
    Usage(Usage),
    Status {
        status: TurnStatus,
    },
    Mode {
        mode: WorkMode,
        kickoff: bool,
        seq: i64,
        title: String,
    },
    PlanDraft {
        plan: Plan,
    },
    StatusEntry {
        text: String,
    },
    Title {
        title: String,
    },
    Compacted {
        before: i64,
        after: i64,
        summary: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        seq: Option<i64>,
    },
    Todos {
        todos: Vec<Todo>,
    },
    Queued {
        steers: Vec<Steer>,
    },
    Message {
        seq: i64,
        text: String,
        files: Vec<Attached>,
        from: String,
        steer: bool,
        procs: Vec<ProcNotice>,
        reports: Vec<ReportNotice>,
    },
    Changed,
    Child {
        session: String,
        status: TurnStatus,
        #[serde(rename = "callId", skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fill: Option<i64>,
    },
    Error {
        message: String,
    },
    ProcStart {
        proc: Process,
    },
    ProcOutput {
        id: String,
        lines: Vec<String>,
        bytes: i64,
        truncated: bool,
    },
    ProcEnd {
        id: String,
        status: ProcessStatus,
        #[serde(rename = "exitCode")]
        exit_code: Option<i64>,
        bytes: i64,
        #[serde(rename = "endedAt")]
        ended_at: i64,
    },
    Done {
        #[serde(skip_serializing_if = "Option::is_none")]
        cost: Option<TurnCost>,
    },
    Resync {
        transcript: Box<Transcript>,
    },
    Connection {
        connected: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
}

/// What a person answered a permission card.
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionDecision {
    Once,
    Always { prefix: String },
    Deny { reason: String },
}

impl PermissionDecision {
    pub fn wire(&self) -> protocol::Decision {
        match self {
            Self::Once => protocol::Decision {
                decision: DecisionKind::Once,
                prefix: None,
                reason: None,
            },
            Self::Always { prefix } => protocol::Decision {
                decision: DecisionKind::Always,
                prefix: Some(prefix.clone()),
                reason: None,
            },
            Self::Deny { reason } => protocol::Decision {
                decision: DecisionKind::Deny,
                prefix: None,
                reason: Some(reason.clone()),
            },
        }
    }
}

/// One session in the feed of every session. A change carries only what moved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct SessionFeed {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<TurnStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running: Option<i64>,
}

/// One read of a project's repository. status is None outside one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Git {
    pub available: bool,
    pub repo: bool,
    pub status: Option<GitStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectFile {
    pub path: String,
    pub kind: FileKind,
    pub bytes: i64,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileAction {
    Reveal,
    Copy,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShellAction {
    Background,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GitOp {
    Stage,
    Unstage,
    Discard,
    Hunk,
    Commit,
    Undo,
    Fetch,
    Pull,
    Push,
    Stash,
    Checkout,
}

impl GitOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Unstage => "unstage",
            Self::Discard => "discard",
            Self::Hunk => "hunk",
            Self::Commit => "commit",
            Self::Undo => "undo",
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Push => "push",
            Self::Stash => "stash",
            Self::Checkout => "checkout",
        }
    }
}
