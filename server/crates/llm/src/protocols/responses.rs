use super::completions::{self, is_overflow};
use super::json::{Object, Partial, append_once, array, finished_calls};
use crate::errors::fallback;
use crate::registry::{Spec, sampling};
use crate::stream::{FINISH_LENGTH, FINISH_STOP, FINISH_TOOL_CALLS, Sink};
use crate::{
    Backend, ChatRequest, Client, Effort, Error, Event, Future, Message, OnEvent, Reply, Usage,
};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

inventory::submit! {
    Spec {
        name: "responses",
        label: "Responses",
        hint: "The OpenAI Responses API.",
        sampling: &[sampling::TEMPERATURE, sampling::TOP_P],
        order: 40,
        default: false,
        key_header: None,
        new: |c| Box::new(Responses(c)),
    }
}

const RESPONSES_PATH: &str = "/v1/responses";

/// Speaks the OpenAI responses endpoint. Models are listed as any
/// OpenAI-compatible server lists them. The conversation travels as a flat
/// list of items, and the reply arrives as named events.
struct Responses(Client);

impl Backend for Responses {
    completions::described_by_list!();

    fn chat<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        req: &'a ChatRequest,
        on: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)> {
        Box::pin(async move {
            let body = match build_body(req) {
                Ok(body) => body,
                Err(e) => return (Reply::default(), Err(Error::build(e))),
            };
            let sent = self.0.stream(
                cancel,
                RESPONSES_PATH,
                body,
                &[],
                &req.model,
                State::default(),
                on,
            );
            let (reply, end) = sent.await;
            (reply, end.map_err(|e| e.mark_overflow(is_overflow)))
        })
    }
}

/// Renders the wire request. Auto sends no reasoning object, which may not mean
/// off. A summary is asked for with thinking, being its only readable form.
/// Nothing is stored, so every item is sent again each time.
pub(crate) fn build_body(req: &ChatRequest) -> Result<Vec<u8>, String> {
    let (instructions, input) = input_items(&req.messages);
    let mut body = Object::new()
        .with("model", &req.model)
        .with("stream", &true)
        .with("store", &false);
    body.put("input", input);
    if !instructions.is_empty() {
        body.set("instructions", &instructions);
    }
    if !req.tools.is_empty() {
        let tools = req.tools.iter().map(|t| {
            Object::new()
                .with("type", "function")
                .with("name", &t.function.name)
                .with("description", &t.function.description)
                .with("parameters", &t.function.parameters)
                .into_bytes()
        });
        body.put("tools", array(&tools.collect::<Vec<_>>()));
        body.set("tool_choice", "auto");
    }
    // This cap counts the thinking a model does before it answers.
    if req.max_tokens > 0 {
        body.set("max_output_tokens", &req.max_tokens);
    }
    body.set_float("temperature", req.temperature)?;
    body.set_float("top_p", req.top_p)?;
    let reasoning = match &req.effort {
        Effort::Auto => None,
        Effort::Off => Some(Object::new().with("effort", "none")),
        level => Some(Object::new().with("effort", level).with("summary", "auto")),
    };
    if let Some(reasoning) = reasoning {
        body.put("reasoning", reasoning.into_bytes());
    }
    Ok(body.into_bytes())
}

/// The system text, which has a field of its own, and the rest of the
/// conversation as items. A call and its result are items in their own right,
/// so a reply that spoke and called becomes two.
fn input_items(messages: &[Message]) -> (String, Vec<u8>) {
    let mut instructions = String::new();
    let mut items = Vec::new();
    for m in messages {
        match m.role.as_str() {
            "system" => {
                if !instructions.is_empty() {
                    instructions.push_str("\n\n");
                }
                instructions.push_str(&m.content);
            }
            "tool" => {
                let mut item = Object::new()
                    .with("type", "function_call_output")
                    .with("call_id", &m.tool_call_id);
                item.put("output", content(m));
                items.push(item.into_bytes());
            }
            "assistant" => {
                if !m.content.is_empty() {
                    let text = Object::new()
                        .with("type", "output_text")
                        .with("text", &m.content);
                    let mut item = Object::new().with("role", "assistant");
                    item.put("content", array(&[text.into_bytes()]));
                    items.push(item.into_bytes());
                }
                for call in &m.tool_calls {
                    let item = Object::new()
                        .with("type", "function_call")
                        .with("call_id", &call.id)
                        .with("name", &call.function.name)
                        .with("arguments", &call.function.arguments);
                    items.push(item.into_bytes());
                }
            }
            role => {
                let mut item = Object::new().with("role", role);
                item.put("content", content(m));
                items.push(item.into_bytes());
            }
        }
    }
    (instructions, array(&items))
}

/// The text of a message, or its parts under this endpoint's names for them.
pub(crate) fn content(m: &Message) -> Vec<u8> {
    if m.parts.is_empty() {
        return gojson::to_vec(&m.content).expect("a string always encodes");
    }
    let parts = m.parts.iter().filter_map(|p| {
        let part = Object::new();
        let part = if p.kind == "text" {
            part.with("type", "input_text").with("text", &p.text)
        } else if let Some(image) = &p.image_url {
            part.with("type", "input_image")
                .with("image_url", &image.url)
        } else if let Some(file) = &p.file {
            part.with("type", "input_file")
                .with("filename", &file.filename)
                .with("file_data", &file.file_data)
        } else if let Some(video) = &p.video_url {
            part.with("type", "input_video")
                .with("video_url", &video.url)
        } else {
            return None;
        };
        Some(part.into_bytes())
    });
    array(&parts.collect::<Vec<_>>())
}

gostd::go_struct! {
    /// One named frame. The endpoint sends more than is read here.
    pub struct Frame {
        pub kind: String => "type",
        pub delta: String => "delta",
        pub item_id: String => "item_id",
        pub item: Option<Item> => "item",
        pub response: Option<Response> => "response",
        pub message: String => "message",
        pub code: Option<String> => "code",
        pub text: Option<String> => "text",
    }
    pub struct Item {
        pub id: String => "id",
        pub kind: String => "type",
        pub call_id: String => "call_id",
        pub name: String => "name",
        pub arguments: String => "arguments",
    }
    pub struct Response {
        pub status: Option<String> => "status",
        pub output: Vec<Output> => "output",
        pub usage: Option<UsageBody> => "usage",
        pub incomplete_details: Option<Incomplete> => "incomplete_details",
        pub error: Option<Failure> => "error",
    }
    pub struct Incomplete {
        pub reason: String => "reason",
    }
    pub struct Failure {
        pub message: String => "message",
        pub code: Option<String> => "code",
    }
    pub struct Output {
        pub kind: String => "type",
        pub call_id: String => "call_id",
        pub name: String => "name",
        pub arguments: String => "arguments",
        pub content: Vec<Text> => "content",
    }
    pub struct Text {
        pub kind: String => "type",
        pub text: String => "text",
    }
    pub struct UsageBody {
        pub input_tokens: i64 => "input_tokens",
        pub input_tokens_details: Option<Cached> => "input_tokens_details",
        pub output_tokens: i64 => "output_tokens",
        pub total_tokens: i64 => "total_tokens",
    }
    pub struct Cached {
        pub cached_tokens: Option<i64> => "cached_tokens",
    }
}

/// Folds named frames into a reply. A call has two ids: its fragments carry
/// the item id, and its result is sent back under the call id. Calls are kept
/// under the call id, with `by_item` leading from the first to the second.
#[derive(Default)]
pub(crate) struct State {
    res: Reply,
    calls: HashMap<String, Partial>,
    by_item: HashMap<String, String>,
    order: Vec<String>,
    fail: Option<Error>,
}

impl State {
    fn apply(&mut self, e: Frame, on: OnEvent<'_>) -> Result<bool, Error> {
        match e.kind.as_str() {
            "response.output_text.delta" if !e.delta.is_empty() => {
                self.res.content.push_str(&e.delta);
                on(Event::Content(e.delta))?;
            }
            "response.reasoning_summary_text.delta" if !e.delta.is_empty() => {
                self.res.reasoning.push_str(&e.delta);
                on(Event::Reasoning(e.delta))?;
            }
            // Both frames carry the whole item, so the closing one fills in
            // anything the fragments never brought.
            "response.output_item.added" | "response.output_item.done" => {
                if let Some(item) = e.item.filter(|i| i.kind == "function_call") {
                    let id = fallback(&e.item_id, &item.id);
                    self.fill(id, &item.call_id, &item.name, &item.arguments);
                }
            }
            "response.function_call_arguments.delta" => {
                let key = self.open(&e.item_id, "");
                let index = self.order.iter().position(|k| *k == key).unwrap_or(0);
                let p = self.calls.entry(key).or_default();
                p.args.push_str(&e.delta);
                on(Event::ToolCall {
                    index: index as i64,
                    id: p.id.clone(),
                    name: p.name.clone(),
                    arguments: e.delta,
                })?;
            }
            "response.completed" | "response.incomplete" => {
                if let Some(r) = e.response {
                    self.finish(r, on)?;
                }
                return Ok(true);
            }
            "response.failed" | "error" => {
                let said = e.response.and_then(|r| r.error).map(|e| e.message);
                self.fail = Some(Error::upstream(&said.unwrap_or(e.message)));
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn fill(&mut self, item_id: &str, call_id: &str, name: &str, arguments: &str) {
        let key = self.open(item_id, call_id);
        let p = self.calls.entry(key.clone()).or_default();
        append_once(&mut p.id, fallback(call_id, &key));
        append_once(&mut p.name, name);
        if p.args.is_empty() {
            p.args.push_str(arguments);
        }
    }

    /// Reads the closing frame: any call the deltas did not carry, why the
    /// turn stopped, and its usage.
    fn finish(&mut self, r: Response, on: OnEvent<'_>) -> Result<(), Error> {
        for o in r.output.iter().filter(|o| o.kind == "function_call") {
            self.fill("", &o.call_id, &o.name, &o.arguments);
        }
        let cut = r.incomplete_details.unwrap_or_default().reason;
        let reason = match cut.as_str() {
            "" if self.calls.is_empty() => FINISH_STOP,
            "" => FINISH_TOOL_CALLS,
            "max_output_tokens" => FINISH_LENGTH,
            other => other,
        };
        reason.clone_into(&mut self.res.finish_reason);
        on(Event::Finish(reason.to_owned()))?;
        if let Some(u) = r.usage {
            let usage = Usage {
                prompt_tokens: u.input_tokens,
                completion_tokens: u.output_tokens,
                total_tokens: u.total_tokens,
                cached_tokens: u.input_tokens_details.and_then(|d| d.cached_tokens),
            };
            self.res.usage = Some(usage.clone());
            on(Event::Usage(usage))?;
        }
        Ok(())
    }

    /// The key of one call: its call id when known, and its item id until
    /// then. A frame naming both binds the two, so a call whose fragments came
    /// first moves to its call id and keeps its place.
    fn open(&mut self, item_id: &str, call_id: &str) -> String {
        let bound = self.by_item.get(item_id).cloned().unwrap_or_default();
        let key = [call_id, &bound, item_id]
            .into_iter()
            .find(|k| !k.is_empty())
            .unwrap_or_default()
            .to_owned();
        if !item_id.is_empty() && bound.is_empty() {
            self.by_item.insert(item_id.to_owned(), key.clone());
            if item_id != key
                && let Some(p) = self.calls.remove(item_id)
            {
                self.calls.insert(key.clone(), p);
                for k in self.order.iter_mut().filter(|k| *k == item_id) {
                    k.clone_from(&key);
                }
            }
        }
        if !self.calls.contains_key(&key) {
            self.calls.insert(key.clone(), Partial::default());
            self.order.push(key.clone());
        }
        key
    }
}

impl Sink for State {
    fn dispatch(&mut self, payload: &[u8], on: OnEvent<'_>) -> Result<bool, Error> {
        let text = gostd::trim_bytes(payload);
        if text == b"[DONE]" {
            return Ok(true);
        }
        match gostd::from_slice(text) {
            Ok(frame) if text.starts_with(b"{") => {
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
        let Ok(r) = gostd::from_slice::<Response>(raw) else {
            self.drop_frame();
            return Ok(());
        };
        self.res.chunks += 1;
        let texts = r.output.iter().flat_map(|o| &o.content);
        for c in texts.filter(|c| c.kind == "output_text" && !c.text.is_empty()) {
            self.res.content.push_str(&c.text);
            on(Event::Content(c.text.clone()))?;
        }
        self.finish(r, on)
    }

    fn drop_frame(&mut self) {
        self.res.dropped += 1;
    }

    fn failure(&mut self) -> Option<Error> {
        self.fail.take()
    }

    fn reply(&self) -> Reply {
        let mut res = self.res.clone();
        let calls = (0..).zip(self.order.iter().map(|k| &self.calls[k]));
        res.tool_calls = finished_calls(calls, &mut res.dropped);
        res
    }
}
