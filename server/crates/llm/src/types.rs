use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gostd::Raw;
use serde::{Deserialize, Serialize};

pub use protocol::{Caps, Effort, ErrorKind, ModelStatus, ServerMode};

/// Whether text is one of the six thinking levels.
pub fn valid_effort(text: &str) -> bool {
    !matches!(Effort::from(text), Effort::Other(_))
}

/// One message of the conversation. Serialised, it is the chat endpoint's
/// message: content is a string, or the array of parts when there are any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    pub role: String,
    pub content: String,
    /// Replaces the content when set, which is how an image travels.
    pub parts: Vec<Part>,
    /// The thinking that came with an assistant message, sent back so the
    /// prompt matches what the model generated.
    pub reasoning_content: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: String,
    pub name: String,
    /// An assistant reply's `Reply::replay`. The protocol that wrote it sends
    /// it in place of the fields above; any other ignores it.
    pub replay: Raw,
}

impl Message {
    pub fn new(role: &str, content: impl Into<String>) -> Self {
        Message {
            role: role.to_owned(),
            content: content.into(),
            ..Message::default()
        }
    }
}

impl Serialize for Message {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = s.serialize_struct("Message", 1)?;
        out.serialize_field("role", &self.role)?;
        if !self.parts.is_empty() {
            out.serialize_field("content", &self.parts)?;
        } else if !self.content.is_empty() {
            out.serialize_field("content", &self.content)?;
        }
        if !self.reasoning_content.is_empty() {
            out.serialize_field("reasoning_content", &self.reasoning_content)?;
        }
        if !self.tool_calls.is_empty() {
            out.serialize_field("tool_calls", &self.tool_calls)?;
        }
        if !self.tool_call_id.is_empty() {
            out.serialize_field("tool_call_id", &self.tool_call_id)?;
        }
        if !self.name.is_empty() {
            out.serialize_field("name", &self.name)?;
        }
        out.end()
    }
}

/// One piece of a message: text, or an image, a document or a video as a data
/// URI. The field names are the chat endpoint's.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Part {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_url: Option<MediaUrl>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<FileData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_url: Option<MediaUrl>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MediaUrl {
    pub url: String,
}

/// A document sent by value, under the name the model reads it by.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FileData {
    pub filename: String,
    pub file_data: String,
}

impl Part {
    fn of(kind: &str) -> Self {
        Part {
            kind: kind.to_owned(),
            ..Part::default()
        }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Part {
            text: text.into(),
            ..Part::of("text")
        }
    }

    pub fn image(mime: &str, data: &[u8]) -> Self {
        Part {
            image_url: Some(MediaUrl {
                url: data_uri(mime, data),
            }),
            ..Part::of("image_url")
        }
    }

    /// A whole document inline. The server reads it again on every turn and
    /// gives the same text for the same bytes.
    pub fn document(name: &str, mime: &str, data: &[u8]) -> Self {
        Part {
            file: Some(FileData {
                filename: name.to_owned(),
                file_data: data_uri(mime, data),
            }),
            ..Part::of("file")
        }
    }

    /// A whole video inline. Only a user message may hold one.
    pub fn video(mime: &str, data: &[u8]) -> Self {
        Part {
            video_url: Some(MediaUrl {
                url: data_uri(mime, data),
            }),
            ..Part::of("video_url")
        }
    }
}

fn data_uri(mime: &str, data: &[u8]) -> String {
    let mut out = format!("data:{mime};base64,");
    STANDARD.encode_string(data, &mut out);
    out
}

gostd::go_struct! {
    pub struct ToolCall {
        pub id: String => "id",
        pub kind: String => "type",
        pub function: FunctionCall => "function",
    }
    /// Arguments stay the text the model wrote, which may not be JSON.
    pub struct FunctionCall {
        pub name: String => "name",
        pub arguments: String => "arguments",
    }
}

impl ToolCall {
    pub fn function(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: impl Into<String>,
    ) -> Self {
        ToolCall {
            id: id.into(),
            kind: "function".to_owned(),
            function: FunctionCall {
                name: name.into(),
                arguments: arguments.into(),
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Tool {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionSpec,
}

/// Parameters are sent as they were written, key order included.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FunctionSpec {
    pub name: String,
    pub description: String,
    pub parameters: Raw,
}

impl Tool {
    pub fn function(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Raw,
    ) -> Self {
        Tool {
            kind: "function".to_owned(),
            function: FunctionSpec {
                name: name.into(),
                description: description.into(),
                parameters,
            },
        }
    }
}

/// One request for a reply. Each protocol renders it into its own body, so a
/// caller never names a protocol field.
#[derive(Debug, Clone, Default)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<Tool>,
    pub effort: Effort,
    /// Asks the template to keep thinking from earlier turns in the prompt.
    pub preserve_reasoning: bool,
    /// None leaves a sampling field out, so the server's default stands. A
    /// protocol with no such field drops it.
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub seed: Option<i64>,
    pub top_k: Option<i64>,
    pub repeat_penalty: Option<f64>,
    pub caps: Caps,
    /// Caps the reply. Zero leaves it to the server.
    pub max_tokens: i64,
    /// The conversation and the request, for a server that reads their names.
    pub session: String,
    pub request_id: String,
}

/// What one request reports it spent. The prompt counts the cached part too.
/// `cached_tokens` is None where the server did not say.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timings {
    pub prompt_n: i64,
    pub prompt_per_second: f64,
    pub predicted_n: i64,
    pub predicted_per_second: f64,
    pub cache_n: i64,
}

/// What a server does beyond the protocol it speaks, for one model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Features {
    /// A reply's thinking can be ended while it runs.
    pub answer_now: bool,
    /// A message may carry a PDF or Office document as a part of its own.
    pub documents: bool,
    pub video: bool,
}
