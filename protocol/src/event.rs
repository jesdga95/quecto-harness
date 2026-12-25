//! The session stream (GET /api/events) and the feed (GET /api/events/sessions).

use crate::de::{empty, go_opt_f64};
use crate::{Attachment, Breakdown, Lenient, Map, Maybe, Plan, Steer, Todo, TurnState, WorkMode};
use serde_json::Value;
use std::collections::BTreeMap;

wire! {
    /// delta and reasoning.
    pub struct TextEvent {
        pub text: String,
    }

    pub struct AnswerNowEvent {
        pub available: bool,
    }

    /// One fragment of a call. Fragments join on index.
    pub struct ToolCallEvent {
        pub index: i64,
        pub id: String,
        pub name: String,
        pub arguments: String,
    }

    pub struct ToolStartEvent {
        pub index: i64,
        pub id: String,
        pub name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub timeout_s: Option<i64>,
        #[serde(skip_serializing_if = "empty")]
        pub background: bool,
    }

    pub struct ToolOutputEvent {
        pub index: i64,
        pub id: String,
        pub name: String,
        pub output: String,
        pub exit_code: Option<i64>,
        pub truncated: bool,
        #[serde(skip_serializing_if = "Maybe::is_absent")]
        pub meta: Maybe<Map>,
    }

    pub struct PermissionEvent {
        pub id: String,
        pub tool: String,
        pub command: String,
        pub path: String,
        pub prefix: String,
        pub args: String,
        pub description: String,
        #[serde(skip_serializing_if = "empty")]
        pub agent: String,
    }

    pub struct PermissionDoneEvent {
        pub id: String,
        pub decision: String,
        pub prefix: String,
        pub reason: String,
    }

    pub struct QuestionEvent {
        pub id: String,
        pub ask: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub index: Option<i64>,
    }

    pub struct UsageEvent {
        pub prompt_tokens: i64,
        pub completion_tokens: i64,
        pub cached_tokens: Option<i64>,
        pub fill: Option<i64>,
        pub n_ctx: i64,
        pub compactable: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub breakdown: Option<Breakdown>,
    }

    pub struct StatusEvent {
        pub state: TurnState,
    }

    /// The stream writes its own number over the entry's, so `seq` is the frame's.
    pub struct ModeEvent {
        pub mode: WorkMode,
        #[serde(skip_serializing_if = "empty")]
        pub kickoff: bool,
        #[serde(skip_serializing_if = "empty")]
        pub title: String,
    }

    pub struct PlanDraftEvent {
        pub plan: Option<Plan>,
    }

    pub struct StatusEntryEvent {
        pub content: String,
    }

    pub struct TitleEvent {
        pub title: String,
    }

    pub struct TodosEvent {
        pub todos: Vec<Todo>,
    }

    pub struct CompactedEvent {
        pub before: i64,
        pub after: i64,
        pub summary: String,
        pub entry: Option<i64>,
    }

    pub struct QueuedEvent {
        pub steers: Vec<Steer>,
    }

    /// A user message the harness appended. `entry` is its entry number.
    pub struct MessageEvent {
        pub entry: i64,
        pub text: String,
        pub from: String,
        pub attachments: Vec<Attachment>,
        pub steer: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub procs: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub reports: Option<Value>,
    }

    pub struct ChildEvent {
        pub session: String,
        pub state: TurnState,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub call_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub agent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub fill: Option<i64>,
    }

    pub struct ErrorEvent {
        pub kind: String,
        pub message: Option<String>,
    }

    pub struct ProcStartEvent {
        pub id: String,
        pub call: String,
        pub command: String,
        pub pid: i64,
        pub started_at: i64,
        pub spill: String,
    }

    pub struct ProcOutputEvent {
        pub id: String,
        pub lines: Vec<String>,
        pub bytes: i64,
        pub truncated: bool,
    }

    pub struct ProcEndEvent {
        pub id: String,
        pub status: crate::ProcessStatus,
        pub exit_code: Option<i64>,
        pub bytes: i64,
        pub ended_at: i64,
    }

    /// One request of a turn in a turn's totals.
    pub struct RequestRow {
        pub first_ms: i64,
        pub gen_ms: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub before: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub after: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub seq: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub tokens: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub window_tokens: Option<i64>,
    }

    /// The end of a turn, with its totals when it made a model call.
    pub struct DoneEvent {
        pub finish_reason: String,
        pub iterations: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub tokens: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub input_tokens: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub llm_ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub gen_ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub first_ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub tool_ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "go_opt_f64")]
        pub tok_per_s: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub requests: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub per_request: Option<Vec<RequestRow>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub window_tokens: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub cached_tokens: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub unrecorded: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub stopped: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub agent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub model: Option<String>,
    }

    /// The `states` event: every session doing something.
    pub struct FeedStates {
        pub states: BTreeMap<String, TurnState>,
        pub running: BTreeMap<String, i64>,
    }

    /// The `state` event: what moved for one session.
    pub struct FeedChange {
        pub session: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub state: Option<TurnState>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub running: Option<i64>,
    }
}

macro_rules! events {
    ($($name:literal => $variant:ident($t:ty),)*; $($bare_name:literal => $bare:ident,)*) => {
        /// Every event of the session stream. A name this build does not know is kept.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Event {
            $($variant($t),)*
            $($bare,)*
            Unknown { kind: String, fields: Map },
        }

        impl Event {
            /// The names a client listens for.
            pub const NAMES: &'static [&'static str] = &[$($name,)* $($bare_name,)*];

            pub fn name(&self) -> &str {
                match self {
                    $(Event::$variant(_) => $name,)*
                    $(Event::$bare => $bare_name,)*
                    Event::Unknown { kind, .. } => kind,
                }
            }

            fn read(kind: &str, fields: Value) -> Option<Event> {
                Some(match kind {
                    $($name => Event::$variant(<$t>::from_value(fields)?),)*
                    $($bare_name => Event::$bare,)*
                    _ => Event::Unknown { kind: kind.to_owned(), fields: Map::from_value(fields)? },
                })
            }

            fn fields(&self) -> serde_json::Result<Map> {
                let value = match self {
                    $(Event::$variant(e) => serde_json::to_value(e)?,)*
                    $(Event::$bare => return Ok(Map::new()),)*
                    Event::Unknown { fields, .. } => return Ok(fields.clone()),
                };
                serde_json::from_value(value)
            }
        }
    };
}

events! {
    "status" => Status(StatusEvent),
    "mode" => Mode(ModeEvent),
    "plan_draft" => PlanDraft(PlanDraftEvent),
    "delta" => Delta(TextEvent),
    "reasoning" => Reasoning(TextEvent),
    "answer_now" => AnswerNow(AnswerNowEvent),
    "tool_call" => ToolCall(ToolCallEvent),
    "tool_start" => ToolStart(ToolStartEvent),
    "tool_output" => ToolOutput(ToolOutputEvent),
    "permission" => Permission(PermissionEvent),
    "permission_done" => PermissionDone(PermissionDoneEvent),
    "question" => Question(QuestionEvent),
    "usage" => Usage(UsageEvent),
    "status_entry" => StatusEntry(StatusEntryEvent),
    "title" => Title(TitleEvent),
    "todos" => Todos(TodosEvent),
    "compacted" => Compacted(CompactedEvent),
    "queued" => Queued(QueuedEvent),
    "message" => Message(MessageEvent),
    "child" => Child(ChildEvent),
    "proc_start" => ProcStart(ProcStartEvent),
    "proc_output" => ProcOutput(ProcOutputEvent),
    "proc_end" => ProcEnd(ProcEndEvent),
    "done" => Done(DoneEvent),
    "error" => Error(ErrorEvent),
    ;
    "changed" => Changed,
    "resync" => Resync,
}

/// One `data:` line of the session stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub seq: Option<i64>,
    pub event: Event,
}

impl Frame {
    /// None for text that is not a JSON object with a type.
    pub fn parse(data: &str) -> Option<Frame> {
        Frame::from_json(serde_json::from_str(data).ok()?)
    }

    pub fn from_json(value: Value) -> Option<Frame> {
        let kind = value.get("type")?.as_str()?.to_owned();
        let seq = value.get("seq").and_then(Value::as_i64);
        let mut value = value;
        let object = value.as_object_mut()?;
        object.remove("type");
        object.remove("seq");
        Some(Frame {
            seq,
            event: Event::read(&kind, value)?,
        })
    }

    /// The data line as Go writes it, with keys in order.
    pub fn to_json(&self) -> serde_json::Result<String> {
        let mut fields = self.event.fields()?;
        fields.insert("type".into(), self.event.name().into());
        if let Some(seq) = self.seq {
            fields.insert("seq".into(), seq.into());
        }
        serde_json::to_string(&fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_frame_is_refused_and_a_bad_field_is_dropped() {
        assert!(Frame::parse("{").is_none());
        assert!(Frame::parse("[1]").is_none());
        let f = Frame::parse(r#"{"type":"delta","seq":3,"text":5,"extra":true}"#).unwrap();
        assert_eq!(f.event, Event::Delta(TextEvent::default()));
        let f = Frame::parse(r#"{"type":"queued","steers":[1,{"id":"a"}]}"#).unwrap();
        let Event::Queued(q) = f.event else { panic!() };
        assert_eq!(q.steers.len(), 1);
        let f = Frame::parse(r#"{"type":"later","x":1}"#).unwrap();
        assert_eq!(f.event.name(), "later");
    }

    #[test]
    fn absent_null_and_zero_stay_apart() {
        for line in [
            r#"{"exit_code":null,"id":"c","index":0,"name":"read","output":"","seq":1,"truncated":false,"type":"tool_output"}"#,
            r#"{"exit_code":0,"id":"c","index":0,"meta":null,"name":"read","output":"","seq":1,"truncated":false,"type":"tool_output"}"#,
            r#"{"finish_reason":"stop","iterations":1,"seq":2,"tok_per_s":5,"type":"done"}"#,
        ] {
            assert_eq!(Frame::parse(line).unwrap().to_json().unwrap(), line);
        }
    }
}
