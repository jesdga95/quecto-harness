//! What the scripted model says, and the event streams of each protocol.

use crate::mcp::js;
use serde_json::{Value, json};

/// One tool call the scripted model makes. `args` is sent in `split` pieces.
#[derive(Clone, Default)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: String,
    pub split: usize,
}

/// One scripted answer to a generation request.
#[derive(Clone, Default)]
pub struct Reply {
    /// Limits the reply to requests whose body holds this text, or every one of
    /// several joined by NUL.
    pub match_text: String,
    pub think: Vec<String>,
    pub text: Vec<String>,
    pub calls: Vec<Call>,
    pub finish: String,
    /// Prompt, completion and cached tokens.
    pub usage: Option<[i64; 3]>,
    /// `status` and `body` answer with a plain response instead of a stream.
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    /// Sent as the whole event stream. `content_type` replaces its type.
    pub raw: String,
    pub content_type: String,
    /// Holds the reply after its first frame until the scenario releases it.
    pub gate: String,
    /// The number of frames sent before the gate, one when unset.
    pub gate_at: usize,
    /// Ends the stream with no finish frame.
    pub cut: bool,
    /// Sends nothing until the client leaves.
    pub silent: bool,
}

impl Reply {
    pub fn think(mut self, parts: &[&str]) -> Self {
        self.think = parts.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn and_text(mut self, parts: &[&str]) -> Self {
        self.text = parts.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn and_calls(mut self, calls: Vec<Call>) -> Self {
        self.calls = calls;
        self
    }
    pub fn gate(mut self, name: &str, at: usize) -> Self {
        self.gate = name.into();
        self.gate_at = at;
        self
    }
    pub fn raw(mut self, raw: impl Into<String>) -> Self {
        self.raw = raw.into();
        self
    }
    pub fn content_type(mut self, ct: &str) -> Self {
        self.content_type = ct.into();
        self
    }
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    pub fn finish(mut self, reason: &str) -> Self {
        self.finish = reason.into();
        self
    }
    pub fn usage(mut self, prompt: i64, completion: i64, cached: i64) -> Self {
        self.usage = Some([prompt, completion, cached]);
        self
    }
    pub fn cut(mut self) -> Self {
        self.cut = true;
        self
    }
    pub fn matching(mut self, text: impl Into<String>) -> Self {
        self.match_text = text.into();
        self
    }

    fn usage_or_default(&self) -> [i64; 3] {
        self.usage.unwrap_or([1000, 20, 0])
    }

    fn finish_reason(&self) -> &str {
        match self.finish.as_str() {
            "" if !self.calls.is_empty() => "tool_calls",
            "" => "stop",
            f => f,
        }
    }

    /// The event stream in one protocol's form, a frame to each element.
    pub fn frames(&self, protocol: &str) -> Vec<String> {
        match protocol {
            "anthropic" => anthropic(self),
            "responses" => responses(self),
            _ => completion(self),
        }
    }
}

pub fn text(parts: &str) -> Reply {
    Reply::default().and_text(&[parts])
}

pub fn texts(parts: &[&str]) -> Reply {
    Reply::default().and_text(parts)
}

pub fn think(parts: &[&str]) -> Reply {
    Reply::default().think(parts)
}

pub fn status(code: u16, body: impl Into<String>) -> Reply {
    Reply {
        status: code,
        body: body.into(),
        ..Reply::default()
    }
}

pub fn call(name: &str, args: impl Into<String>) -> Call {
    Call {
        name: name.into(),
        args: args.into(),
        ..Call::default()
    }
}

impl Call {
    pub fn split(mut self, pieces: usize) -> Self {
        self.split = pieces;
        self
    }
    pub fn id(mut self, id: &str) -> Self {
        self.id = id.into();
        self
    }
}

pub fn tool(name: &str, args: impl Into<String>) -> Reply {
    Reply::default().and_calls(vec![call(name, args)])
}

/// Several calls of one tool in one reply.
pub fn calls(name: &str, args: &[&str]) -> Reply {
    Reply::default().and_calls(args.iter().map(|a| call(name, *a)).collect())
}

fn pieces(s: &str, n: usize) -> Vec<String> {
    if n < 2 || s.len() < n {
        return vec![s.into()];
    }
    let step = s.len() / n;
    let cut = |i: usize| {
        let to = if i == n - 1 { s.len() } else { (i + 1) * step };
        String::from_utf8_lossy(&s.as_bytes()[i * step..to]).into_owned()
    };
    (0..n).map(cut).collect()
}

fn completion(r: &Reply) -> Vec<String> {
    let mut out = Vec::new();
    let data = |out: &mut Vec<String>, v: Value| out.push(format!("data: {}\n\n", js(&v)));
    let delta = |out: &mut Vec<String>, d: Value| {
        data(out, json!({"choices": [{"index": 0, "delta": d}]}));
    };
    delta(&mut out, json!({"role": "assistant"}));
    for t in &r.think {
        delta(&mut out, json!({"reasoning_content": t}));
    }
    for t in &r.text {
        delta(&mut out, json!({"content": t}));
    }
    for (i, c) in r.calls.iter().enumerate() {
        for (j, p) in pieces(&c.args, c.split).iter().enumerate() {
            let mut call = json!({"index": i, "function": {"arguments": p}});
            if j == 0 {
                call = json!({"index": i, "type": "function",
                    "function": {"name": c.name, "arguments": p}});
                if !c.id.is_empty() {
                    call["id"] = json!(c.id);
                }
            }
            delta(&mut out, json!({"tool_calls": [call]}));
        }
    }
    if r.cut {
        return out;
    }
    let [prompt, made, cached] = r.usage_or_default();
    let finish = r.finish_reason();
    data(
        &mut out,
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]}),
    );
    data(
        &mut out,
        json!({"choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": made,
        "total_tokens": prompt + made, "prompt_tokens_details": {"cached_tokens": cached}}}),
    );
    out.push("data: [DONE]\n\n".into());
    out
}

fn named(out: &mut Vec<String>, name: &str, mut v: Value) {
    v["type"] = json!(name);
    out.push(format!("event: {name}\ndata: {}\n\n", js(&v)));
}

fn responses(r: &Reply) -> Vec<String> {
    let mut out = Vec::new();
    named(
        &mut out,
        "response.created",
        json!({"response": {"status": "in_progress"}}),
    );
    for t in &r.think {
        named(
            &mut out,
            "response.reasoning_summary_text.delta",
            json!({"delta": t}),
        );
    }
    for t in &r.text {
        named(&mut out, "response.output_text.delta", json!({"delta": t}));
    }
    let mut output = Vec::new();
    for (i, c) in r.calls.iter().enumerate() {
        let item = format!("item_{i}");
        named(
            &mut out,
            "response.output_item.added",
            json!({"item": {"id": item, "type": "function_call",
            "call_id": c.id, "name": c.name, "arguments": ""}}),
        );
        for p in pieces(&c.args, c.split) {
            named(
                &mut out,
                "response.function_call_arguments.delta",
                json!({"item_id": item, "delta": p}),
            );
        }
        output.push(
            json!({"type": "function_call", "call_id": c.id, "name": c.name, "arguments": c.args}),
        );
    }
    if r.cut {
        return out;
    }
    let [prompt, made, cached] = r.usage_or_default();
    let mut response = json!({"status": "completed", "output": output, "usage": {
        "input_tokens": prompt, "output_tokens": made, "total_tokens": prompt + made,
        "input_tokens_details": {"cached_tokens": cached}}});
    let mut name = "response.completed";
    if r.finish == "length" {
        name = "response.incomplete";
        response["incomplete_details"] = json!({"reason": "max_output_tokens"});
    }
    named(&mut out, name, json!({"response": response}));
    out
}

fn anthropic(r: &Reply) -> Vec<String> {
    let mut out = Vec::new();
    let [prompt, made, cached] = r.usage_or_default();
    named(
        &mut out,
        "message_start",
        json!({"message": {"usage": {
        "input_tokens": prompt - cached, "cache_read_input_tokens": cached, "output_tokens": 1}}}),
    );
    let mut n = 0;
    let mut block = |out: &mut Vec<String>, start: Value, deltas: Vec<Value>| {
        named(
            out,
            "content_block_start",
            json!({"index": n, "content_block": start}),
        );
        for d in deltas {
            named(out, "content_block_delta", json!({"index": n, "delta": d}));
        }
        named(out, "content_block_stop", json!({"index": n}));
        n += 1;
    };
    if !r.think.is_empty() {
        let thinking = |t| json!({"type": "thinking_delta", "thinking": t});
        let mut deltas: Vec<Value> = r.think.iter().map(thinking).collect();
        deltas.push(json!({"type": "signature_delta", "signature": "sig<&>=="}));
        block(
            &mut out,
            json!({"type": "thinking", "thinking": "", "signature": ""}),
            deltas,
        );
    }
    if !r.text.is_empty() {
        let deltas = r
            .text
            .iter()
            .map(|t| json!({"type": "text_delta", "text": t}));
        block(
            &mut out,
            json!({"type": "text", "text": ""}),
            deltas.collect(),
        );
    }
    for c in &r.calls {
        let part = |p| json!({"type": "input_json_delta", "partial_json": p});
        let deltas = pieces(&c.args, c.split).into_iter().map(part).collect();
        block(
            &mut out,
            json!({"type": "tool_use", "id": c.id, "name": c.name, "input": {}}),
            deltas,
        );
    }
    if r.cut {
        return out;
    }
    let reason = match r.finish_reason() {
        "stop" => "end_turn",
        "tool_calls" => "tool_use",
        "length" => "max_tokens",
        _ => "",
    };
    named(
        &mut out,
        "message_delta",
        json!({"delta": {"stop_reason": reason}, "usage": {"output_tokens": made}}),
    );
    named(&mut out, "message_stop", json!({}));
    out
}
