//! Sessions, their entries, processes and project files.

use crate::de::{empty, go_f64, null_default};
use crate::{Map, Timestamp};
use serde_json::Value;

open_enum! {
    /// What a session's turn is doing.
    pub enum TurnState {
        Idle = "idle", Loading = "loading", Preflight = "preflight", Compacting = "compacting",
        Streaming = "streaming", Deciding = "deciding", Executing = "executing", Final = "final",
        Stopped = "stopped", Failed = "failed",
    }
    pub enum WorkMode { Plan = "plan", Execute = "execute", }
    pub enum Effort { Auto = "auto", Off = "off", Low = "low", Medium = "medium", High = "high", XHigh = "xhigh", }
    pub enum PermMode { Ask = "ask", Allowlist = "allowlist", Full = "full", }
    pub enum Toolset { Full = "full", Minimal = "minimal", ReadOnly = "readonly", Custom = "custom", }
    pub enum EntryKind { User = "user", Assistant = "assistant", Tool = "tool", Compaction = "compaction", Status = "status", }
    pub enum TodoStatus { Pending = "pending", InProgress = "in_progress", Completed = "completed", }
    pub enum DecisionKind { Once = "once", Always = "always", Deny = "deny", }
    pub enum AttachmentKind { Text = "text", Image = "image", Document = "document", Video = "video", }
    pub enum ProcessStatus { Running = "running", Done = "done", Stopped = "stopped", }
    pub enum FileKind { Text = "text", Image = "image", Binary = "binary", Large = "large", }
}

wire! {
    pub struct SessionSummary {
        pub id: String,
        pub project: String,
        pub agent: String,
        #[serde(skip_serializing_if = "empty")]
        pub parent: String,
        pub model: String,
        pub title: String,
        pub created: Timestamp,
        pub updated: Timestamp,
        pub messages: i64,
        pub bytes: i64,
        #[serde(skip_serializing_if = "empty")]
        pub fill: i64,
    }

    pub struct SessionList {
        pub sessions: Vec<SessionSummary>,
    }

    pub struct CreatedSession {
        pub id: String,
        pub project: String,
        pub model: String,
        pub title: String,
        pub created: Timestamp,
        pub updated: Timestamp,
        pub messages: i64,
        pub bytes: i64,
        pub state: TurnState,
    }

    pub struct Todo {
        pub content: String,
        pub status: TodoStatus,
    }

    pub struct Assignment {
        pub agent: i64,
        pub label: String,
        pub goal: String,
    }

    /// A list the model never wrote is null.
    pub struct Plan {
        pub title: String,
        pub goal: String,
        pub code: Option<Vec<String>>,
        pub tests: Option<Vec<String>>,
        pub validation: Option<Vec<String>>,
        pub migration: String,
        pub risks: Option<Vec<String>>,
        pub steps: Option<Vec<String>>,
        pub execution: Option<Vec<Assignment>>,
        pub open: Option<Vec<String>>,
        #[serde(skip_serializing_if = "empty")]
        pub preview: String,
    }

    pub struct FunctionCall {
        pub name: String,
        pub arguments: String,
    }

    pub struct ToolCall {
        pub id: String,
        #[serde(rename = "type")]
        pub kind: String,
        pub function: FunctionCall,
    }

    pub struct PermissionRecord {
        pub id: String,
        pub tool: String,
        #[serde(skip_serializing_if = "empty")]
        pub command: String,
        #[serde(skip_serializing_if = "empty")]
        pub path: String,
        pub decision: String,
        #[serde(skip_serializing_if = "empty")]
        pub prefix: String,
        #[serde(skip_serializing_if = "empty")]
        pub reason: String,
    }

    /// An attached file. `file` is the id in the file store, absent or empty for text.
    pub struct Attachment {
        pub path: String,
        pub kind: AttachmentKind,
        #[serde(skip_serializing_if = "empty")]
        pub mime: String,
        pub bytes: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub file: Option<String>,
        #[serde(skip_serializing_if = "empty")]
        pub content: String,
        #[serde(skip_serializing_if = "empty")]
        pub refused: String,
    }

    pub struct CallUsage {
        pub reported: bool,
        #[serde(skip_serializing_if = "empty")]
        pub stopped: bool,
        #[serde(skip_serializing_if = "empty")]
        pub compaction: bool,
        #[serde(skip_serializing_if = "empty")]
        pub prompt: i64,
        #[serde(skip_serializing_if = "empty")]
        pub completion: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub cached: Option<i64>,
        #[serde(skip_serializing_if = "empty")]
        pub tool_tokens: i64,
        #[serde(skip_serializing_if = "empty")]
        pub first_ms: i64,
        #[serde(skip_serializing_if = "empty")]
        pub gen_ms: i64,
        #[serde(skip_serializing_if = "empty")]
        pub total_ms: i64,
        #[serde(skip_serializing_if = "empty", serialize_with = "go_f64")]
        pub per_second: f64,
    }

    /// One stored entry of a session.
    pub struct Entry {
        pub seq: i64,
        pub kind: EntryKind,
        pub role: String,
        #[serde(skip_serializing_if = "empty")]
        pub content: String,
        #[serde(skip_serializing_if = "empty")]
        pub reasoning: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub replay: Option<Value>,
        #[serde(skip_serializing_if = "empty")]
        pub tool_calls: Vec<ToolCall>,
        #[serde(skip_serializing_if = "empty")]
        pub tool_call_id: String,
        #[serde(skip_serializing_if = "empty")]
        pub tool_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub exit_code: Option<i64>,
        #[serde(skip_serializing_if = "empty")]
        pub truncated: bool,
        #[serde(skip_serializing_if = "empty")]
        pub todo_note: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub permission: Option<PermissionRecord>,
        #[serde(skip_serializing_if = "empty")]
        pub attachments: Vec<Attachment>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub usage: Option<CallUsage>,
        #[serde(skip_serializing_if = "empty")]
        pub edited: bool,
        #[serde(skip_serializing_if = "empty")]
        pub from: String,
        #[serde(skip_serializing_if = "empty")]
        pub from_session: String,
        pub in_context: bool,
        /// Absent reads as visible.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub visible: Option<bool>,
        pub at: Timestamp,
        #[serde(skip_serializing_if = "empty")]
        pub meta: Map,
    }

    /// A permission card waiting on a person.
    pub struct PendingPermission {
        pub id: String,
        pub session: String,
        #[serde(skip_serializing_if = "empty")]
        pub route: String,
        #[serde(skip_serializing_if = "empty")]
        pub agent: String,
        pub project: String,
        pub tool: String,
        #[serde(skip_serializing_if = "empty")]
        pub command: String,
        #[serde(skip_serializing_if = "empty")]
        pub path: String,
        pub prefix: String,
        pub args: String,
        #[serde(skip_serializing_if = "empty")]
        pub description: String,
        #[serde(skip_serializing_if = "empty")]
        pub server: String,
        #[serde(skip_serializing_if = "empty")]
        pub mcp_tool: String,
        pub created: Timestamp,
    }

    pub struct QuestionOption {
        pub label: String,
        #[serde(skip_serializing_if = "empty")]
        pub description: String,
    }

    pub struct PendingQuestion {
        pub id: String,
        pub session: String,
        pub call_id: String,
        pub index: i64,
        pub question: String,
        pub options: Vec<QuestionOption>,
        #[serde(skip_serializing_if = "empty")]
        pub multi_select: bool,
    }

    pub struct ReplyCall {
        pub index: i64,
        pub id: String,
        pub name: String,
        pub arguments: String,
    }

    /// The reply a request is still streaming.
    pub struct Reply {
        pub content: String,
        pub reasoning: String,
        pub tool_calls: Option<Vec<ReplyCall>>,
        pub since: Timestamp,
        #[serde(skip_serializing_if = "empty")]
        pub answer_now: bool,
    }

    pub struct Breakdown {
        pub system: Option<i64>,
        pub rules: Option<i64>,
        pub tools: Option<i64>,
        pub messages: Option<i64>,
    }

    pub struct Child {
        pub id: String,
        pub title: String,
        pub agent: String,
        pub state: TurnState,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub fill: Option<i64>,
    }

    /// A message waiting for the running turn.
    pub struct Steer {
        pub id: String,
        pub text: String,
        pub from: String,
        pub attachments: Vec<Attachment>,
    }

    /// GET /api/sessions/{id}.
    pub struct SessionSnapshot {
        pub id: String,
        pub project: String,
        pub model: String,
        pub parent: String,
        /// Not sent by the Go server, read when present.
        #[serde(skip_serializing_if = "empty")]
        pub title: String,
        pub updated: Timestamp,
        pub mode: WorkMode,
        pub effort: Effort,
        pub routine_mode: PermMode,
        pub toolset: Toolset,
        pub tools: Vec<String>,
        pub plan: Option<Plan>,
        pub draft: Option<Plan>,
        pub children: Vec<Child>,
        pub steers: Vec<Steer>,
        pub state: TurnState,
        pub n_ctx: i64,
        pub n_ctx_source: String,
        pub fill: Option<i64>,
        pub compactions: i64,
        pub compactable: bool,
        pub pending: Vec<PendingPermission>,
        pub entries: Vec<Entry>,
        pub todos: Vec<Todo>,
        pub last_seq: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub reply: Option<Reply>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub question: Option<PendingQuestion>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub breakdown: Option<Breakdown>,
    }

    pub struct Process {
        pub id: String,
        pub session: String,
        pub call: String,
        pub command: String,
        pub pid: i64,
        pub status: ProcessStatus,
        pub started_at: i64,
        #[serde(skip_serializing_if = "empty")]
        pub ended_at: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub exit_code: Option<i64>,
        pub bytes: i64,
        pub tail: Vec<String>,
        pub truncated: bool,
        #[serde(skip_serializing_if = "empty")]
        pub spill: String,
    }

    pub struct ProcessList {
        pub processes: Vec<Process>,
    }

    pub struct ProcessOutput {
        pub process: Process,
        pub output: String,
        pub truncated: bool,
    }

    pub struct ProjectFile {
        pub path: String,
        pub kind: FileKind,
        pub bytes: i64,
        pub content: String,
    }

    pub struct DirEntry {
        pub name: String,
        pub dir: bool,
        pub bytes: i64,
    }

    pub struct ProjectDir {
        pub root: String,
        pub path: String,
        pub entries: Vec<DirEntry>,
    }

    /// GET /api/projects/files.
    pub struct FoundFiles {
        pub files: Vec<String>,
    }

    pub struct SessionTitle {
        pub id: String,
        pub title: String,
    }

    pub struct SessionMode {
        pub id: String,
        pub mode: WorkMode,
    }

    pub struct SessionEffort {
        pub id: String,
        pub effort: Effort,
    }

    pub struct SessionPermissions {
        pub id: String,
        pub permissions: PermMode,
    }

    /// The answer to POST .../message: the entry it became or the queue it joined.
    pub struct MessageReply {
        pub state: TurnState,
        pub queued: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub seq: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub attachments: Option<Vec<Attachment>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub steers: Option<Vec<Steer>>,
    }

    pub struct ResendReply {
        pub state: TurnState,
        pub seq: i64,
    }

    /// The answer to stop and compact.
    pub struct StateReply {
        pub state: TurnState,
    }

    pub struct OkReply {
        pub ok: bool,
    }

    pub struct CutReply {
        pub cut: bool,
    }

    /// The queue after an edit or a delete.
    pub struct SteersReply {
        pub steers: Vec<Steer>,
        #[serde(skip_serializing_if = "empty")]
        pub notice: String,
    }

    pub struct PasteReply {
        pub path: String,
    }

    pub struct PickedFolder {
        pub path: Option<String>,
    }

    pub struct PickedFiles {
        pub paths: Vec<String>,
    }

    /// The body of every failed request.
    pub struct ErrorReply {
        pub error: String,
    }
}

request! {
    pub struct CreateSession {
        #[serde(deserialize_with = "null_default")]
        pub project: String,
    }

    pub struct RenameSession {
        #[serde(deserialize_with = "null_default")]
        pub title: String,
    }

    pub struct SetMode {
        #[serde(deserialize_with = "null_default")]
        pub mode: WorkMode,
    }

    pub struct SetEffort {
        #[serde(deserialize_with = "null_default")]
        pub effort: Effort,
    }

    pub struct SetPermissions {
        #[serde(deserialize_with = "null_default")]
        pub permissions: PermMode,
    }

    pub struct SendMessage {
        #[serde(deserialize_with = "null_default")]
        pub text: String,
        #[serde(deserialize_with = "null_default")]
        pub attachments: Vec<String>,
        /// Absent or empty keeps the session's mode.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub mode: Option<WorkMode>,
        /// Absent keeps the session's level, empty goes back to the agent's.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub effort: Option<String>,
    }

    pub struct Resend {
        #[serde(deserialize_with = "null_default")]
        pub seq: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub text: Option<String>,
    }

    pub struct SteerText {
        #[serde(deserialize_with = "null_default")]
        pub text: String,
    }

    pub struct Decision {
        #[serde(deserialize_with = "null_default")]
        pub decision: DecisionKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub prefix: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub reason: Option<String>,
    }

    pub struct Answer {
        #[serde(deserialize_with = "null_default")]
        pub options: Vec<i64>,
        #[serde(deserialize_with = "null_default")]
        pub text: String,
    }

    pub struct Paste {
        #[serde(deserialize_with = "null_default")]
        pub name: String,
        /// Base64.
        #[serde(deserialize_with = "null_default")]
        pub data: String,
    }

    /// An absent kind picks a folder, "file" picks files.
    pub struct Pick {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub kind: Option<String>,
    }
}
