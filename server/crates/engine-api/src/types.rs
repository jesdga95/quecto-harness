//! What the engine hands a handler. Each type is written as a page reads it.

use gostd::Time;
pub use protocol::TurnState;
use serde::Serialize;

/// Which refusal this is, which decides the status a page gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// What was named has already been taken.
    Gone,
    /// The session is in no state for this now.
    Conflict,
    NotFound,
    /// The request itself is wrong.
    Invalid,
    /// The model server failed a request made on the reader's behalf.
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub class: Class,
    pub message: String,
}

impl Error {
    pub fn new(class: Class, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    pub id: String,
    pub project: String,
}

/// A session as a page opening it needs it.
#[derive(Debug, Clone)]
pub struct View {
    pub doc: store::Session,
    pub state: TurnState,
    pub fill: i64,
    pub reply: Option<Reply>,
    pub seq: i64,
}

/// What a request has streamed before it lands as an entry.
#[derive(Debug, Clone, Serialize)]
pub struct Reply {
    pub content: String,
    pub reasoning: String,
    /// None where no call has arrived.
    pub tool_calls: Option<Vec<ReplyCall>>,
    pub since: Time,
    /// The request can be told to stop thinking and answer.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub answer_now: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplyCall {
    pub index: i64,
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// The four parts of the context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Breakdown {
    pub system: i64,
    pub rules: i64,
    pub tools: i64,
    pub messages: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Sent {
    pub queued: bool,
    /// The entry the message became.
    pub seq: i64,
    /// The queue it joined.
    pub steers: Vec<Steer>,
}

/// A message waiting for the running turn.
#[derive(Debug, Clone)]
pub struct Steer {
    pub id: String,
    pub text: String,
    pub attachments: Vec<store::Attachment>,
    /// The agent that sent it, empty for the person.
    pub from: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// One open question. `index` is its place in the call that asked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub id: String,
    pub session: String,
    pub call_id: String,
    pub index: i64,
    pub question: String,
    pub options: Vec<QuestionOption>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
}

/// What came back. `options` index the question's list, and `text` is an
/// answer typed instead of chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub options: Vec<i64>,
    pub text: String,
}

/// A background command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Process {
    pub id: String,
    pub session: String,
    pub call: String,
    pub command: String,
    pub pid: i64,
    pub status: String,
    pub started_at: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub ended_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    pub bytes: i64,
    pub tail: Option<Vec<String>>,
    pub truncated: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub spill: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}
