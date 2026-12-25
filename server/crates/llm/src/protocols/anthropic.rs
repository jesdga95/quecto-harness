use super::completions::{MODELS_PATH, no_model};
use super::json::{Object, Partial, array, error_field, finished_calls, path_escape, query_escape};
use crate::errors::fallback;
use crate::registry::Spec;
use crate::stream::{FINISH_LENGTH, FINISH_STOP, FINISH_TOOL_CALLS, Sink};
use crate::{
    Backend, ChatRequest, Client, Effort, Error, ErrorKind, Event, Future, Info, Message, Model,
    ModelStatus, OnEvent, Props, Reply, ServerMode, Usage,
};
use gostd::{Raw, quote};
use serde_json::value::RawValue;
use std::collections::{BTreeMap, HashMap};
use tokio_util::sync::CancellationToken;

inventory::submit! {
    Spec {
        name: "anthropic",
        label: "Anthropic",
        hint: "The Anthropic Messages API.",
        sampling: &[],
        order: 50,
        default: false,
        key_header: Some("x-api-key"),
        new: |c| Box::new(Anthropic(c)),
    }
}

const MESSAGES_PATH: &str = "/v1/messages";

/// The version every request names. It takes no sampling fields.
const VERSION: &[(&str, &str)] = &[("anthropic-version", "2026-10-21")];

/// How far the model list is followed, so a server that always says there is
/// more cannot hold the request forever.
const MAX_MODEL_PAGES: usize = 20;

/// Speaks the Anthropic Messages API. The model list carries each model's
/// window and output limit, the conversation travels as content blocks beside
/// a system field, and the reply arrives as named block events.
struct Anthropic(Client);

gostd::go_struct! {
    pub struct Page {
        pub data: Vec<ModelEntry> => "data",
        pub has_more: bool => "has_more",
        pub last_id: String => "last_id",
    }
    pub struct ModelEntry {
        pub id: String => "id",
        pub max_input_tokens: i64 => "max_input_tokens",
        pub max_tokens: i64 => "max_tokens",
        pub capabilities: Option<Capabilities> => "capabilities",
    }
    pub struct Capabilities {
        pub image_input: Supported => "image_input",
        pub thinking: Option<Thinking> => "thinking",
        pub effort: Option<BTreeMap<String, Raw>> => "effort",
    }
    pub struct Thinking {
        pub types: ThinkingTypes => "types",
    }
    pub struct ThinkingTypes {
        pub disabled: Supported => "disabled",
    }
    pub struct Supported {
        pub supported: bool => "supported",
    }
}

impl ModelEntry {
    /// The levels the model takes: off where thinking can be disabled, and
    /// each named one the effort tree supports. None when it does not say.
    fn efforts(&self) -> Option<Vec<Effort>> {
        let caps = self.capabilities.as_ref()?;
        let (thinking, tree) = (caps.thinking.as_ref()?, caps.effort.as_ref()?);
        let mut out = vec![Effort::Auto];
        if thinking.types.disabled.supported {
            out.push(Effort::Off);
        }
        for level in [Effort::Low, Effort::Medium, Effort::High, Effort::XHigh] {
            let leaf = tree.get(level.as_str()).map_or("", Raw::get);
            if gostd::from_str::<Supported>(leaf).is_ok_and(|s| s.supported) {
                out.push(level);
            }
        }
        Some(out)
    }

    fn into_model(self) -> Model {
        let mut modalities = vec!["text".to_owned()];
        if self
            .capabilities
            .as_ref()
            .is_some_and(|c| c.image_input.supported)
        {
            modalities.push("image".to_owned());
        }
        let window = self.max_input_tokens.max(0);
        Model {
            efforts: self.efforts(),
            id: self.id,
            status: ModelStatus::Loaded,
            modalities,
            ctx_hint: window,
            ctx_source: if window > 0 { "models" } else { "" }.to_owned(),
            ..Model::default()
        }
    }
}

impl Anthropic {
    /// Reads one model's entry. Naming a model here loads nothing.
    async fn model(
        &self,
        cancel: &CancellationToken,
        op: &'static str,
        model: &str,
    ) -> Result<ModelEntry, Error> {
        if model.is_empty() {
            return Err(no_model(op));
        }
        let url = format!("{}{MODELS_PATH}/{}", self.0.base_url, path_escape(model));
        self.0.get_json(cancel, op, model, &url, VERSION).await
    }

    /// The API requires an output limit, so a request that sets none takes the
    /// model's own.
    async fn limit(&self, cancel: &CancellationToken, req: &ChatRequest) -> Result<i64, Error> {
        if req.max_tokens > 0 {
            return Ok(req.max_tokens);
        }
        match self.model(cancel, "chat", &req.model).await?.max_tokens {
            n @ 1.. => Ok(n),
            _ => {
                let message = format!(
                    "Model {} has no output limit on {}: set Max tokens in the agent settings",
                    quote(&req.model),
                    self.0.base_url
                );
                Err(Error::new(ErrorKind::BadRequest, "chat", message))
            }
        }
    }
}

impl Backend for Anthropic {
    /// Asks for the model list, which is all the API says about itself.
    fn detect<'a>(&'a self, cancel: &'a CancellationToken) -> Future<'a, Result<Info, Error>> {
        Box::pin(async move {
            self.models(cancel).await?;
            Ok(Info {
                mode: ServerMode::List,
                ..Info::default()
            })
        })
    }

    /// Follows the pages the list is served in. Every model can answer, so
    /// none is reported as waiting to load.
    fn models<'a>(
        &'a self,
        cancel: &'a CancellationToken,
    ) -> Future<'a, Result<Vec<Model>, Error>> {
        Box::pin(async move {
            let mut out = Vec::new();
            let mut after = String::new();
            for _ in 0..MAX_MODEL_PAGES {
                let from = match after.as_str() {
                    "" => String::new(),
                    id => format!("after_id={}&", query_escape(id)),
                };
                let url = format!("{}{MODELS_PATH}?{from}limit=1000", self.0.base_url);
                let page: Page = self.0.get_json(cancel, "models", "", &url, VERSION).await?;
                let known = page.data.into_iter().filter(|m| !m.id.is_empty());
                out.extend(known.map(ModelEntry::into_model));
                after = page.last_id;
                if !page.has_more || after.is_empty() {
                    break;
                }
            }
            Ok(out)
        })
    }

    fn props<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Props, Error>> {
        Box::pin(async move {
            let entry = self.model(cancel, "props", model).await?;
            Ok(Props {
                model: fallback(&entry.id, model).to_owned(),
                n_ctx: entry.max_input_tokens,
                ..Props::default()
            })
        })
    }

    fn chat<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        req: &'a ChatRequest,
        on: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)> {
        Box::pin(async move {
            let limit = match self.limit(cancel, req).await {
                Ok(limit) => limit,
                Err(e) => return (Reply::default(), Err(e)),
            };
            let body = build_body(req, limit);
            let sent = self.0.stream(
                cancel,
                MESSAGES_PATH,
                body,
                VERSION,
                &req.model,
                State::default(),
                on,
            );
            let (reply, end) = sent.await;
            (reply, end.map_err(|e| e.mark_overflow(is_overflow)))
        })
    }
}

/// Recognises the refusal of a prompt longer than the model's window, which
/// the API states only in the message.
fn is_overflow(body: &[u8]) -> bool {
    error_field(body, "message").contains("prompt is too long")
}

/// Renders the wire request. Thinking is adaptive with a readable summary, and
/// its depth is the effort. Off asks for none, and auto sends neither field.
/// The whole prompt is marked for caching.
pub(crate) fn build_body(req: &ChatRequest, max_tokens: i64) -> Vec<u8> {
    let (system, messages) = conversation(&req.messages);
    let mut body = Object::new()
        .with("model", &req.model)
        .with("max_tokens", &max_tokens)
        .with("stream", &true);
    body.put("messages", messages);
    body.put("cache_control", kind("ephemeral").into_bytes());
    if !system.is_empty() {
        body.set("system", &system);
    }
    if !req.tools.is_empty() {
        let tools = req.tools.iter().map(|t| {
            Object::new()
                .with("name", &t.function.name)
                .with("description", &t.function.description)
                .with("input_schema", &t.function.parameters)
                .into_bytes()
        });
        body.put("tools", array(&tools.collect::<Vec<_>>()));
        body.put("tool_choice", kind("auto").into_bytes());
    }
    match &req.effort {
        Effort::Auto => {}
        Effort::Off => body.put("thinking", kind("disabled").into_bytes()),
        level => {
            body.put(
                "thinking",
                kind("adaptive").with("display", "summarized").into_bytes(),
            );
            body.put(
                "output_config",
                Object::new().with("effort", level).into_bytes(),
            );
        }
    }
    body.into_bytes()
}

fn kind(name: &str) -> Object {
    Object::new().with("type", name)
}

/// The system text, and the rest as messages of content blocks. A tool result is a
/// block of a user message and shares it with the user text after it. A recorded
/// reply is sent as recorded: the API takes thinking only with its signature.
fn conversation(messages: &[Message]) -> (String, Vec<u8>) {
    let mut system = String::new();
    let mut turns: Vec<(&str, Vec<Vec<u8>>)> = Vec::new();
    for m in messages {
        let (role, blocks) = match m.role.as_str() {
            "system" => {
                if !system.is_empty() {
                    system.push_str("\n\n");
                }
                system.push_str(&m.content);
                continue;
            }
            "tool" => {
                let mut block = kind("tool_result").with("tool_use_id", &m.tool_call_id);
                let blocks = content(m);
                let encoded = if blocks.is_empty() {
                    b"null".to_vec()
                } else {
                    array(&blocks)
                };
                block.put("content", encoded);
                ("user", vec![block.into_bytes()])
            }
            "assistant" => ("assistant", reply_blocks(m)),
            _ => ("user", content(m)),
        };
        match turns.last_mut() {
            _ if blocks.is_empty() => {}
            Some((last, all)) if *last == role => all.extend(blocks),
            _ => turns.push((role, blocks)),
        }
    }
    if turns.is_empty() {
        return (system, b"null".to_vec());
    }
    let turns = turns.into_iter().map(|(role, blocks)| {
        let mut turn = Object::new().with("role", role);
        turn.put("content", array(&blocks));
        turn.into_bytes()
    });
    (system, array(&turns.collect::<Vec<_>>()))
}

fn reply_blocks(m: &Message) -> Vec<Vec<u8>> {
    let recorded = replayed(&m.replay);
    if !recorded.is_empty() {
        return recorded;
    }
    let mut blocks = Vec::new();
    if !m.content.is_empty() {
        blocks.push(kind("text").with("text", &m.content).into_bytes());
    }
    for call in &m.tool_calls {
        let block = kind("tool_use")
            .with("id", &call.id)
            .with("name", &call.function.name)
            .with("input", &tool_input(&call.function.arguments));
        blocks.push(block.into_bytes());
    }
    blocks
}

/// A call's arguments as the object the API expects. Arguments that are not a
/// JSON object are sent as an empty one.
fn tool_input(args: &str) -> Raw {
    let args = args.trim();
    let raw = args
        .starts_with('{')
        .then(|| RawValue::from_string(args.to_owned()).ok())
        .flatten();
    raw.unwrap_or_else(|| RawValue::from_string("{}".to_owned()).expect("an empty object is JSON"))
        .into()
}

/// A message as content blocks. Images and PDFs travel as base64 sources, and
/// a part the API has no block for is left out.
fn content(m: &Message) -> Vec<Vec<u8>> {
    let text = |t: &str| (!t.is_empty()).then(|| kind("text").with("text", t).into_bytes());
    if m.parts.is_empty() {
        return text(&m.content).into_iter().collect();
    }
    let source = |mime: &str, data: &str| {
        kind("base64")
            .with("media_type", mime)
            .with("data", data)
            .into_bytes()
    };
    let blocks = m.parts.iter().filter_map(|p| {
        if p.kind == "text" {
            return text(&p.text);
        }
        let block = if let Some(image) = &p.image_url {
            let (mime, data) = split_data_uri(&image.url)?;
            let mut block = kind("image");
            block.put("source", source(mime, data));
            block
        } else {
            let file = p.file.as_ref()?;
            let (mime, data) =
                split_data_uri(&file.file_data).filter(|(mime, _)| *mime == "application/pdf")?;
            let mut block = kind("document").with("title", &file.filename);
            block.put("source", source(mime, data));
            block
        };
        Some(block.into_bytes())
    });
    blocks.collect()
}

/// Reads "data:<mime>;base64,<data>".
fn split_data_uri(uri: &str) -> Option<(&str, &str)> {
    let (head, data) = uri.strip_prefix("data:")?.split_once(',')?;
    let mime = head.strip_suffix(";base64")?;
    (!mime.is_empty() && !mime.contains(';')).then_some((mime, data))
}

const PROTOCOL: &str = "anthropic";

gostd::go_struct! {
    /// The record of a reply that thought: every content block as the API sent
    /// it, signatures included. The name keeps another protocol's record from
    /// being read as one.
    pub struct Replay {
        pub protocol: String => "protocol",
        pub content: Vec<Raw> => "content",
    }
}

fn replayed(raw: &Raw) -> Vec<Vec<u8>> {
    match gostd::from_str::<Replay>(raw.get()) {
        Ok(r) if r.protocol == PROTOCOL => r
            .content
            .iter()
            .map(|b| gojson::to_vec(b).expect("raw JSON always encodes"))
            .collect(),
        _ => Vec::new(),
    }
}

gostd::go_struct! {
    pub struct Frame {
        pub kind: String => "type",
        pub index: i64 => "index",
        pub message: Option<MessageBody> => "message",
        pub content_block: Raw => "content_block",
        pub delta: Option<Delta> => "delta",
        pub usage: Option<UsageBody> => "usage",
        pub error: Failure => "error",
    }
    pub struct MessageBody {
        pub content: Vec<Raw> => "content",
        pub stop_reason: String => "stop_reason",
        pub usage: Option<UsageBody> => "usage",
    }
    pub struct Block {
        pub kind: String => "type",
        pub id: String => "id",
        pub name: String => "name",
        pub text: String => "text",
        pub thinking: String => "thinking",
        pub signature: String => "signature",
        pub data: String => "data",
        pub input: Raw => "input",
    }
    pub struct Delta {
        pub kind: String => "type",
        pub text: String => "text",
        pub thinking: String => "thinking",
        pub partial_json: String => "partial_json",
        pub signature: String => "signature",
        pub stop_reason: String => "stop_reason",
    }
    pub struct UsageBody {
        pub input_tokens: Option<i64> => "input_tokens",
        pub output_tokens: Option<i64> => "output_tokens",
        pub cache_read_input_tokens: Option<i64> => "cache_read_input_tokens",
        pub cache_creation_input_tokens: Option<i64> => "cache_creation_input_tokens",
    }
    pub struct Failure {
        pub kind: String => "type",
        pub message: String => "message",
    }
}

/// One content block as it is gathered. A type not taken apart here is kept as
/// it opened.
struct Recorded {
    raw: Raw,
    block: Block,
    input: String,
}

impl Recorded {
    fn encode(&self) -> Vec<u8> {
        let b = &self.block;
        let block = kind(&b.kind);
        let block = match b.kind.as_str() {
            "text" => block.with("text", &b.text),
            "thinking" => block
                .with("thinking", &b.thinking)
                .with("signature", &b.signature),
            "redacted_thinking" => block.with("data", &b.data),
            "tool_use" => block
                .with("id", &b.id)
                .with("name", &b.name)
                .with("input", &tool_input(fallback(&self.input, b.input.get()))),
            _ => return gojson::to_vec(&self.raw).expect("raw JSON always encodes"),
        };
        block.into_bytes()
    }
}

/// Folds a Messages stream into a reply. Each block opens at an index and is
/// filled by deltas. Calls are numbered in the order they open.
#[derive(Default)]
pub(crate) struct State {
    res: Reply,
    calls: HashMap<i64, usize>,
    partials: Vec<Partial>,
    usage: Option<Usage>,
    fail: Option<Error>,
    blocks: HashMap<i64, Recorded>,
    order: Vec<i64>,
    thought: bool,
}

impl State {
    fn apply(&mut self, e: Frame, on: OnEvent<'_>) -> Result<bool, Error> {
        match e.kind.as_str() {
            "message_start" => self.add_usage(e.message.and_then(|m| m.usage)),
            "content_block_start" => {
                if e.content_block.is_some() {
                    let block = gostd::from_str(e.content_block.get()).unwrap_or_default();
                    self.open(e.index, e.content_block, block, on)?;
                }
            }
            "content_block_delta" => {
                if let Some(d) = e.delta {
                    self.extend(e.index, d, on)?;
                }
            }
            "message_delta" => {
                self.add_usage(e.usage);
                self.finish(&e.delta.unwrap_or_default().stop_reason, on)?;
            }
            "message_stop" => {
                self.emit_usage(on)?;
                return Ok(true);
            }
            "error" => {
                let mut fail = Error::upstream(&e.error.message);
                if matches!(
                    e.error.kind.as_str(),
                    "overloaded_error" | "rate_limit_error"
                ) {
                    fail.kind = ErrorKind::Busy;
                    fail.message = format!(
                        "The model server is overloaded: send the message again in a moment ({})",
                        fallback(&e.error.message, "overloaded")
                    );
                }
                self.fail = Some(fail);
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    /// Opens one block. One that arrives whole carries its text or input here.
    fn open(&mut self, index: i64, raw: Raw, b: Block, on: OnEvent<'_>) -> Result<(), Error> {
        self.thought |= matches!(b.kind.as_str(), "thinking" | "redacted_thinking");
        if !self.blocks.contains_key(&index) {
            self.order.push(index);
        }
        let opened = match b.kind.as_str() {
            "text" => self.text(&b.text, on),
            "thinking" => self.think(&b.thinking, on),
            "tool_use" => {
                let input = b.input.get().trim();
                let args = if matches!(input, "{}" | "null") {
                    ""
                } else {
                    input
                };
                let call = Partial {
                    id: b.id.clone(),
                    name: b.name.clone(),
                    args: args.to_owned(),
                };
                let number = self.partials.len();
                self.calls.insert(index, number);
                self.partials.push(call.clone());
                on(Event::ToolCall {
                    index: number as i64,
                    id: call.id,
                    name: call.name,
                    arguments: call.args,
                })
            }
            _ => Ok(()),
        };
        let input = String::new();
        self.blocks.insert(
            index,
            Recorded {
                raw,
                block: b,
                input,
            },
        );
        opened
    }

    fn extend(&mut self, index: i64, d: Delta, on: OnEvent<'_>) -> Result<(), Error> {
        if let Some(r) = self.blocks.get_mut(&index) {
            r.block.text.push_str(&d.text);
            r.block.thinking.push_str(&d.thinking);
            r.block.signature.push_str(&d.signature);
            r.input.push_str(&d.partial_json);
        }
        match d.kind.as_str() {
            "text_delta" => self.text(&d.text, on),
            "thinking_delta" => self.think(&d.thinking, on),
            "input_json_delta" => {
                let Some(&number) = self.calls.get(&index) else {
                    self.drop_frame();
                    return Ok(());
                };
                let p = &mut self.partials[number];
                p.args.push_str(&d.partial_json);
                on(Event::ToolCall {
                    index: number as i64,
                    id: p.id.clone(),
                    name: p.name.clone(),
                    arguments: d.partial_json,
                })
            }
            _ => Ok(()),
        }
    }

    fn text(&mut self, text: &str, on: OnEvent<'_>) -> Result<(), Error> {
        if text.is_empty() {
            return Ok(());
        }
        self.res.content.push_str(text);
        on(Event::Content(text.to_owned()))
    }

    fn think(&mut self, text: &str, on: OnEvent<'_>) -> Result<(), Error> {
        if text.is_empty() {
            return Ok(());
        }
        self.res.reasoning.push_str(text);
        on(Event::Reasoning(text.to_owned()))
    }

    /// Records why the reply stopped, in the harness's names where there is one.
    fn finish(&mut self, reason: &str, on: OnEvent<'_>) -> Result<(), Error> {
        let reason = match reason {
            "" => return Ok(()),
            "end_turn" | "stop_sequence" => FINISH_STOP,
            "max_tokens" => FINISH_LENGTH,
            "tool_use" => FINISH_TOOL_CALLS,
            other => other,
        };
        reason.clone_into(&mut self.res.finish_reason);
        on(Event::Finish(reason.to_owned()))
    }

    /// Folds in one usage report. The input counts arrive when the message
    /// opens and the output count when it closes, and a later value replaces
    /// an earlier one. The prompt counts the cached part too.
    fn add_usage(&mut self, u: Option<UsageBody>) {
        let Some(u) = u else { return };
        let usage = self.usage.get_or_insert_default();
        let input = [
            u.input_tokens,
            u.cache_read_input_tokens,
            u.cache_creation_input_tokens,
        ];
        if input.iter().any(Option::is_some) {
            usage.prompt_tokens = input.into_iter().flatten().fold(0, i64::wrapping_add);
        }
        usage.cached_tokens = u.cache_read_input_tokens.or(usage.cached_tokens);
        usage.completion_tokens = u.output_tokens.unwrap_or(usage.completion_tokens);
    }

    fn emit_usage(&mut self, on: OnEvent<'_>) -> Result<(), Error> {
        let Some(mut usage) = self.usage.clone() else {
            return Ok(());
        };
        usage.total_tokens = usage.prompt_tokens.wrapping_add(usage.completion_tokens);
        self.res.usage = Some(usage.clone());
        on(Event::Usage(usage))
    }

    /// The record of a reply that thought. One that did not is rebuilt the
    /// same from its text and calls.
    fn replay(&self) -> Raw {
        if !self.thought {
            return Raw::default();
        }
        let blocks: Vec<_> = self.order.iter().map(|i| self.blocks[i].encode()).collect();
        let mut out = format!("{{\"protocol\":\"{PROTOCOL}\",\"content\":").into_bytes();
        out.extend(array(&blocks));
        out.push(b'}');
        let text = String::from_utf8(out).ok();
        text.and_then(|t| RawValue::from_string(t).ok())
            .map(Raw::from)
            .unwrap_or_default()
    }
}

/// Whether every block can be read, since one that cannot spoils its frame.
fn readable<'a>(mut blocks: impl Iterator<Item = &'a Raw>) -> bool {
    blocks.all(|b| !b.is_some() || gostd::from_str::<Block>(b.get()).is_ok())
}

impl Sink for State {
    /// The stream ends with message_stop or an error frame.
    fn dispatch(&mut self, payload: &[u8], on: OnEvent<'_>) -> Result<bool, Error> {
        let text = gostd::trim_bytes(payload);
        match gostd::from_slice::<Frame>(text) {
            Ok(frame)
                if text.starts_with(b"{")
                    && readable(
                        frame
                            .message
                            .iter()
                            .flat_map(|m| &m.content)
                            .chain([&frame.content_block]),
                    ) =>
            {
                self.res.chunks += 1;
                self.apply(frame, on)
            }
            _ => {
                self.drop_frame();
                Ok(false)
            }
        }
    }

    fn whole(&mut self, raw: &[u8], on: OnEvent<'_>) -> Result<(), Error> {
        let m = match gostd::from_slice::<MessageBody>(raw) {
            Ok(m) if readable(m.content.iter()) => m,
            _ => {
                self.drop_frame();
                return Ok(());
            }
        };
        self.res.chunks += 1;
        for (i, raw) in (0..).zip(m.content) {
            let block = gostd::from_str(raw.get()).unwrap_or_default();
            self.open(i, raw, block, on)?;
        }
        self.add_usage(m.usage);
        self.finish(&m.stop_reason, on)?;
        self.emit_usage(on)
    }

    fn drop_frame(&mut self) {
        self.res.dropped += 1;
    }

    fn failure(&mut self) -> Option<Error> {
        self.fail.take()
    }

    fn reply(&self) -> Reply {
        let mut res = self.res.clone();
        let calls = (0..).zip(&self.partials);
        res.tool_calls = finished_calls(calls, &mut res.dropped);
        for call in &mut res.tool_calls {
            let args = fallback(&call.function.arguments, "{}").to_owned();
            call.function.arguments = args;
        }
        res.replay = self.replay();
        res
    }
}
