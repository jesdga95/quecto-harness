//! The OpenAI chat completions wire format, which several servers share: the
//! model list, the request body and the stream of completion chunks.

use super::json::{Object, Partial, append_once, finished_calls};
use crate::errors::not_on;
use crate::stream::Sink;
use crate::{
    ChatRequest, Client, Error, ErrorKind, Event, Info, Model, ModelStatus, OnEvent, Props, Reply,
    ServerMode,
};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

pub const MODELS_PATH: &str = "/v1/models";
pub const CHAT_PATH: &str = "/v1/chat/completions";

gostd::go_struct! {
    pub struct ModelsBody {
        pub data: Vec<ModelEntry> => "data",
    }
    /// Only id is standard. The two context fields are what self-hosted
    /// servers add, and a server that sends neither leaves the window unknown.
    pub struct ModelEntry {
        pub id: String => "id",
        pub max_model_len: Option<i64> => "max_model_len",
        pub context_length: Option<i64> => "context_length",
    }
    pub struct Chunk {
        pub id: Option<String> => "id",
        pub object: Option<String> => "object",
        pub model: Option<String> => "model",
        pub choices: Vec<Choice> => "choices",
        pub usage: Option<UsageBody> => "usage",
        pub timings: Option<TimingsBody> => "timings",
        pub error: Option<ErrorBody> => "error",
    }
    pub struct Choice {
        pub index: Option<i64> => "index",
        pub delta: Option<Delta> => "delta",
        pub message: Option<Delta> => "message",
        pub finish_reason: String => "finish_reason",
    }
    pub struct Delta {
        pub role: Option<String> => "role",
        pub content: String => "content",
        pub reasoning_content: String => "reasoning_content",
        pub reasoning: String => "reasoning",
        pub tool_calls: Vec<DeltaCall> => "tool_calls",
    }
    pub struct DeltaCall {
        pub index: Option<i64> => "index",
        pub id: String => "id",
        pub kind: Option<String> => "type",
        pub function: Option<DeltaFunction> => "function",
    }
    pub struct DeltaFunction {
        pub name: String => "name",
        pub arguments: String => "arguments",
    }
    pub struct UsageBody {
        pub prompt_tokens: i64 => "prompt_tokens",
        pub completion_tokens: i64 => "completion_tokens",
        pub total_tokens: i64 => "total_tokens",
        pub prompt_tokens_details: Option<CachedBody> => "prompt_tokens_details",
    }
    pub struct CachedBody {
        pub cached_tokens: Option<i64> => "cached_tokens",
    }
    pub struct TimingsBody {
        pub cache_n: i64 => "cache_n",
        pub prompt_n: i64 => "prompt_n",
        pub prompt_per_second: f64 => "prompt_per_second",
        pub predicted_n: i64 => "predicted_n",
        pub predicted_per_second: f64 => "predicted_per_second",
    }
    pub struct ErrorBody {
        pub code: i64 => "code",
        pub message: String => "message",
        pub kind: Option<String> => "type",
    }
}

/// Reads the model list. Every model it names can answer, so none is reported
/// as waiting to be loaded.
pub async fn list_models(cancel: &CancellationToken, c: &Client) -> Result<Vec<Model>, Error> {
    let url = format!("{}{MODELS_PATH}", c.base_url);
    let body: ModelsBody = c.get_json(cancel, "models", "", &url, &[]).await?;
    let known = body.data.into_iter().filter(|e| !e.id.is_empty());
    Ok(known
        .map(|e| {
            let n = e.max_model_len.or(e.context_length).unwrap_or(0);
            let mut m = Model {
                id: e.id,
                status: ModelStatus::Loaded,
                ..Model::default()
            };
            if n > 0 {
                m.ctx_hint = n;
                "models".clone_into(&mut m.ctx_source);
            }
            m
        })
        .collect())
}

/// The `Backend` calls of a server that its model list alone describes. The
/// expanding type holds its client as field `0`.
macro_rules! described_by_list {
    () => {
        fn detect<'a>(
            &'a self,
            cancel: &'a tokio_util::sync::CancellationToken,
        ) -> crate::Future<'a, Result<crate::Info, crate::Error>> {
            Box::pin(completions::detect(cancel, &self.0))
        }

        fn models<'a>(
            &'a self,
            cancel: &'a tokio_util::sync::CancellationToken,
        ) -> crate::Future<'a, Result<Vec<crate::Model>, crate::Error>> {
            Box::pin(completions::list_models(cancel, &self.0))
        }

        fn props<'a>(
            &'a self,
            cancel: &'a tokio_util::sync::CancellationToken,
            model: &'a str,
        ) -> crate::Future<'a, Result<crate::Props, crate::Error>> {
            Box::pin(completions::props(cancel, &self.0, model))
        }
    };
}
pub(crate) use described_by_list;

/// Describes a server by its model list. A list of one names the model held.
pub async fn detect(cancel: &CancellationToken, c: &Client) -> Result<Info, Error> {
    let models = list_models(cancel, c).await?;
    let mut info = Info {
        mode: ServerMode::List,
        ..Info::default()
    };
    if let [only] = &models[..] {
        info.model.clone_from(&only.id);
        info.n_ctx = only.ctx_hint;
    }
    Ok(info)
}

/// The one property the model list carries, the context window. The rest is
/// left unknown.
pub async fn props(cancel: &CancellationToken, c: &Client, model: &str) -> Result<Props, Error> {
    let models = list_models(cancel, c).await?;
    if model.is_empty() {
        return Err(no_model("props"));
    }
    match models.into_iter().find(|m| m.id == model) {
        Some(m) => Ok(Props {
            model: m.id,
            n_ctx: m.ctx_hint,
            ..Props::default()
        }),
        None => Err(Error::new(
            ErrorKind::NotFound,
            "props",
            not_on(model, &c.base_url),
        )),
    }
}

pub fn no_model(op: &'static str) -> Error {
    Error::new(
        ErrorKind::BadRequest,
        op,
        "No model was named: pick one from the model list",
    )
}

/// Recognises the refusal of a request longer than the model's window, which
/// both OpenAI endpoints name by code.
pub fn is_overflow(body: &[u8]) -> bool {
    super::json::error_field(body, "code") == "context_length_exceeded"
}

/// The request every such server takes: the fields the chat API defines and
/// nothing else. A protocol adds what it wants beside them.
pub fn base_body(req: &ChatRequest) -> Result<Object, String> {
    let mut body = Object::new()
        .with("model", &req.model)
        .with(
            "messages",
            &(!req.messages.is_empty()).then_some(&req.messages),
        )
        .with("tool_choice", "auto")
        .with("stream", &true);
    body.put(
        "stream_options",
        Object::new().with("include_usage", &true).into_bytes(),
    );
    if !req.tools.is_empty() {
        body.set("tools", &req.tools);
    }
    if req.max_tokens > 0 {
        body.set("max_tokens", &req.max_tokens);
    }
    body.set_float("temperature", req.temperature)?;
    body.set_float("top_p", req.top_p)?;
    if let Some(seed) = req.seed {
        body.set("seed", &seed);
    }
    Ok(body)
}

/// Folds completion chunks into a reply.
#[derive(Default)]
pub struct State {
    res: Reply,
    calls: HashMap<i64, Partial>,
    order: Vec<i64>,
    last: i64,
    fail: Option<Error>,
}

impl State {
    /// Emits one chunk's events in stream order: reasoning, content, calls,
    /// finish reason, usage, timings.
    fn apply(&mut self, chunk: Chunk, on: OnEvent<'_>) -> Result<(), Error> {
        if let Some(e) = chunk.error {
            let mut fail = Error::upstream(&e.message);
            fail.status = e.code;
            self.fail = Some(fail);
            return Ok(());
        }
        self.res.chunks += 1;
        if let Some(c) = chunk.choices.into_iter().next() {
            if let Some(d) = c.delta.or(c.message) {
                let reasoning = if d.reasoning_content.is_empty() {
                    d.reasoning
                } else {
                    d.reasoning_content
                };
                if !reasoning.is_empty() {
                    self.res.reasoning.push_str(&reasoning);
                    on(Event::Reasoning(reasoning))?;
                }
                if !d.content.is_empty() {
                    self.res.content.push_str(&d.content);
                    on(Event::Content(d.content))?;
                }
                for call in d.tool_calls {
                    self.call(call, on)?;
                }
            }
            if !c.finish_reason.is_empty() {
                self.res.finish_reason.clone_from(&c.finish_reason);
                on(Event::Finish(c.finish_reason))?;
            }
        }
        if let Some(u) = chunk.usage {
            let sum = u.prompt_tokens.wrapping_add(u.completion_tokens);
            let usage = crate::Usage {
                prompt_tokens: u.prompt_tokens,
                completion_tokens: u.completion_tokens,
                total_tokens: if u.total_tokens == 0 {
                    sum
                } else {
                    u.total_tokens
                },
                cached_tokens: u.prompt_tokens_details.and_then(|d| d.cached_tokens),
            };
            self.res.usage = Some(usage.clone());
            on(Event::Usage(usage))?;
        }
        if let Some(t) = chunk.timings {
            let timings = crate::Timings {
                prompt_n: t.prompt_n,
                prompt_per_second: t.prompt_per_second,
                predicted_n: t.predicted_n,
                predicted_per_second: t.predicted_per_second,
                cache_n: t.cache_n,
            };
            self.res.timings = Some(timings.clone());
            on(Event::Timings(timings))?;
        }
        Ok(())
    }

    /// Folds in one piece of a call. A piece with no index belongs to the
    /// call seen last.
    fn call(&mut self, piece: DeltaCall, on: OnEvent<'_>) -> Result<(), Error> {
        let index = piece.index.unwrap_or(self.last.max(0));
        self.last = index;
        if !self.calls.contains_key(&index) {
            self.order.push(index);
        }
        let p = self.calls.entry(index).or_default();
        append_once(&mut p.id, &piece.id);
        let function = piece.function.unwrap_or_default();
        append_once(&mut p.name, &function.name);
        p.args.push_str(&function.arguments);
        on(Event::ToolCall {
            index,
            id: p.id.clone(),
            name: p.name.clone(),
            arguments: function.arguments,
        })
    }
}

impl Sink for State {
    fn dispatch(&mut self, payload: &[u8], on: OnEvent<'_>) -> Result<bool, Error> {
        let text = gostd::trim_bytes(payload);
        if text == b"[DONE]" {
            return Ok(true);
        }
        match gostd::from_slice(text) {
            Ok(chunk) if text.starts_with(b"{") => self.apply(chunk, on)?,
            _ => self.drop_frame(),
        }
        Ok(self.fail.is_some())
    }

    fn whole(&mut self, raw: &[u8], on: OnEvent<'_>) -> Result<(), Error> {
        match gostd::from_slice(raw) {
            Ok(chunk) => self.apply(chunk, on),
            Err(_) => {
                self.drop_frame();
                Ok(())
            }
        }
    }

    fn drop_frame(&mut self) {
        self.res.dropped += 1;
    }

    fn failure(&mut self) -> Option<Error> {
        self.fail.take()
    }

    fn reply(&self) -> Reply {
        let mut res = self.res.clone();
        let calls = self.order.iter().map(|i| (*i, &self.calls[i]));
        res.tool_calls = finished_calls(calls, &mut res.dropped);
        res
    }
}
