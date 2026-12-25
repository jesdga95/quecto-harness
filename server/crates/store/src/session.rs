//! The session document. Reading is by Go's rules, and an unknown kind, mode or
//! toolset is kept as it came.

use config::{Effort, Mode, Toolset, WorkMode};
use gostd::{Field, Raw, Time, go_struct};
use llm::ToolCall;
use serde::{Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

go_struct! {
    /// The reply a turn was streaming, kept until the turn ends.
    pub struct Partial {
        /// The last entry there was when it was written.
        pub after: i64 => "after",
        pub content: String => "content" omitempty,
        pub reasoning: String => "reasoning" omitempty,
    }
}

go_struct! {
    /// One row of a session. The kind drives rendering, and `in_context` what is
    /// sent to the model.
    pub struct Entry {
        pub seq: i64 => "seq",
        pub kind: String => "kind",
        pub role: String => "role",
        pub content: String => "content" omitempty,
        pub reasoning: String => "reasoning" omitempty,
        /// The model server's own record of an assistant reply, sent back with it
        /// unchanged.
        pub replay: Raw => "replay" omitempty,
        pub tool_calls: Vec<ToolCall> => "tool_calls" omitempty,
        pub tool_call_id: String => "tool_call_id" omitempty,
        pub tool_name: String => "tool_name" omitempty,
        pub exit_code: Option<i64> => "exit_code" omitempty,
        pub truncated: bool => "truncated" omitempty,
        /// The plan step the model reads under this result. It is kept beside the
        /// output, so a row shows what the tool answered and a later request sends
        /// the bytes it first sent.
        pub todo_note: String => "todo_note" omitempty,
        pub permission: Option<PermissionRecord> => "permission" omitempty,
        pub attachments: Vec<Attachment> => "attachments" omitempty,
        /// What the model call that produced this entry reported.
        pub usage: Option<CallUsage> => "usage" omitempty,
        /// Set on a user entry whose text was rewritten and sent again.
        pub edited: bool => "edited" omitempty,
        /// The agent a message came from. Empty is the person.
        pub from: String => "from" omitempty,
        /// The session it was sent from, which a reply is addressed to.
        pub from_session: String => "from_session" omitempty,
        pub in_context: bool => "in_context",
        pub visible: bool => "visible",
        pub at: Time => "at",
        pub meta: BTreeMap<String, Value> => "meta" omitempty,
    }

    /// A file the user attached to a message. Text is kept here and inlined into
    /// the prompt; an image, a document or a video lives in the file store.
    pub struct Attachment {
        pub path: String => "path",
        pub kind: String => "kind",
        pub mime: String => "mime" omitempty,
        pub bytes: i64 => "bytes",
        /// The id in the file store.
        pub file: String => "file" omitempty,
        /// The whole file, for text.
        pub content: String => "content" omitempty,
        /// The model server's reason for not reading the file. A refused file is
        /// named in the prompt and no longer sent.
        pub refused: String => "refused" omitempty,
    }

    /// What one model call spent, kept on the entry the call produced. Totals are
    /// the sum over these, so a stopped turn still counts every call that ran.
    pub struct CallUsage {
        /// The server named the counts. False is unknown rather than zero.
        pub reported: bool => "reported",
        /// This harness ended the call rather than the model.
        pub stopped: bool => "stopped" omitempty,
        /// The call wrote a summary. Its prompt counted the messages the summary
        /// replaces, so it does not measure what is in context now.
        pub compaction: bool => "compaction" omitempty,
        /// Counts the cached part.
        pub prompt: i64 => "prompt" omitempty,
        pub completion: i64 => "completion" omitempty,
        /// None where the server did not say how much it reused.
        pub cached: Option<i64> => "cached" omitempty,
        /// The estimated cost of the tool schemas this request sent.
        pub tool_tokens: i64 => "tool_tokens" omitempty,
        /// The wait before the first token, the time spent producing, and the
        /// whole request, measured here.
        pub first_ms: i64 => "first_ms" omitempty,
        pub gen_ms: i64 => "gen_ms" omitempty,
        pub total_ms: i64 => "total_ms" omitempty,
        /// The generation rate the server named, where it named one.
        pub per_second: f64 => "per_second" omitempty,
    }

    /// A decision as it was made, so a reloaded page shows the card answered.
    pub struct PermissionRecord {
        pub id: String => "id",
        pub tool: String => "tool",
        pub command: String => "command" omitempty,
        pub path: String => "path" omitempty,
        pub decision: String => "decision",
        pub prefix: String => "prefix" omitempty,
        pub reason: String => "reason" omitempty,
    }

    /// One step of the plan the model keeps. The status is pending, in_progress
    /// or completed.
    pub struct Todo {
        pub content: String => "content",
        pub status: String => "status",
    }

    /// The work of one agent in a plan. Agent 0 is the one that planned.
    pub struct Assignment {
        pub agent: i64 => "agent",
        pub label: String => "label",
        pub goal: String => "goal",
    }

    /// A plan in its sections. A list the model never wrote is None.
    pub struct Plan {
        pub title: String => "title",
        pub goal: String => "goal",
        pub code: Option<Vec<String>> => "code",
        pub tests: Option<Vec<String>> => "tests",
        pub validation: Option<Vec<String>> => "validation",
        pub migration: String => "migration",
        pub risks: Option<Vec<String>> => "risks",
        pub steps: Option<Vec<String>> => "steps",
        pub execution: Option<Vec<Assignment>> => "execution",
        pub open: Option<Vec<String>> => "open",
        /// A self-contained HTML page showing how the change will look.
        pub preview: String => "preview" omitempty,
    }

    /// The document on disk. The system prompt is not in it: it is written again
    /// for every request, so editing the prompt reaches old sessions.
    pub struct Session {
        pub id: String => "id",
        pub project: String => "project",
        /// The agent this session last ran under.
        pub agent: String => "agent",
        /// The session that launched this one, for a subagent run.
        pub parent: String => "parent" omitempty,
        pub model: String => "model",
        /// The work mode the next turn runs in.
        pub mode: WorkMode => "mode",
        /// Replaces the agent's thinking level. Empty is the agent's own.
        pub effort: Effort => "effort" omitempty,
        /// The set every turn is offered, fixed when the session was created.
        /// Empty reads as full.
        pub toolset: Toolset => "toolset",
        /// The last plan the user approved.
        pub plan: Option<Plan> => "plan" omitempty,
        /// The plan being written in plan mode. It stays after approval.
        pub draft: Option<Plan> => "draft" omitempty,
        pub title: String => "title",
        /// The user typed the title, and nothing overwrites it.
        pub named: bool => "named",
        pub created: Time => "created",
        pub updated: Time => "updated",
        pub n_ctx: i64 => "n_ctx",
        pub n_ctx_source: String => "n_ctx_source",
        pub compactions: i64 => "compactions",
        pub context_base: Option<ContextBase> => "context_base" omitempty,
        pub todos: Vec<Todo> => "todos" omitempty,
        /// The pick of a session with a custom toolset.
        pub tools: Vec<String> => "tools" omitempty,
        /// The permission mode of a conversation a routine started.
        pub routine_mode: Mode => "routine_mode" omitempty,
        /// The notes this conversation was started or compacted with.
        pub memory: Vec<String> => "memory" omitempty,
        pub entries: Entries => "entries",
    }

    /// The estimated token cost of the parts of a prompt that never change: the
    /// system message, the project's rules inside it, and the tool schemas.
    pub struct ContextBase {
        pub system: i64 => "system",
        pub rules: i64 => "rules",
        pub tools: i64 => "tools",
    }

    /// What the sidebar needs, cheap enough to keep for every session.
    pub struct Summary {
        pub id: String => "id",
        pub project: String => "project",
        pub agent: String => "agent",
        pub parent: String => "parent" omitempty,
        pub model: String => "model",
        pub title: String => "title",
        pub created: Time => "created",
        pub updated: Time => "updated",
        pub messages: i64 => "messages",
        pub bytes: i64 => "bytes",
        /// The context after the last call the server reported on, and zero where
        /// it never reported one.
        pub fill: i64 => "fill" omitempty,
    }
}

/// The entries of a session. None is written as null and an empty list as [],
/// which the flag tells apart, so a file round-trips as it was read.
#[derive(Debug, Clone, Default)]
pub struct Entries(pub Vec<Entry>, pub bool);

impl PartialEq for Entries {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Deref for Entries {
    type Target = Vec<Entry>;
    fn deref(&self) -> &Vec<Entry> {
        &self.0
    }
}
impl DerefMut for Entries {
    fn deref_mut(&mut self) -> &mut Vec<Entry> {
        &mut self.0
    }
}
impl From<Vec<Entry>> for Entries {
    fn from(v: Vec<Entry>) -> Self {
        Entries(v, true)
    }
}
impl Serialize for Entries {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.0.is_empty() && !self.1 {
            return s.serialize_none();
        }
        self.0.serialize(s)
    }
}
impl Field for Entries {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        let mut read = None::<Vec<Entry>>;
        read.decode(d)?;
        self.1 = read.is_some();
        self.0 = read.unwrap_or_default();
        Ok(())
    }
}

/// The newest entry whose call reported counts that stand in the context now,
/// with its record. A summary's own prompt counted the messages it replaces, and
/// a call made before a summary in context measured the messages it replaced.
pub fn last_measured(entries: &[Entry]) -> Option<(usize, &CallUsage)> {
    for (i, e) in entries.iter().enumerate().rev() {
        if e.kind == "compaction" && e.in_context {
            return None;
        }
        if let Some(u) = e.usage.as_ref().filter(|u| u.reported && !u.compaction) {
            return Some((i, u));
        }
    }
    None
}

impl Session {
    pub(crate) fn summary(&self, size: usize) -> Summary {
        Summary {
            id: self.id.clone(),
            project: self.project.clone(),
            agent: self.agent.clone(),
            parent: self.parent.clone(),
            model: self.model.clone(),
            title: self.title.clone(),
            created: self.created,
            updated: self.updated,
            messages: self.entries.iter().filter(|e| e.visible).count() as i64,
            bytes: size as i64,
            fill: last_measured(&self.entries).map_or(0, |(_, u)| u.prompt + u.completion),
        }
    }
}

pub fn new_id() -> String {
    format!("sess_{}", gostd::base32_id::<10>(16))
}

/// The first 60 characters of the first message, white space collapsed.
pub fn title(text: &str) -> String {
    gostd::fields(text).chars().take(60).collect()
}
