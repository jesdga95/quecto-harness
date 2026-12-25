//! One reply as each protocol sends it over the wire.

use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq)]
pub enum Speech {
    Completions,
    Responses,
    Messages,
}

impl Speech {
    /// What is spoken at a path.
    pub fn at(path: &str) -> Speech {
        if path.ends_with("/responses") {
            Speech::Responses
        } else if path.ends_with("/messages") {
            Speech::Messages
        } else {
            Speech::Completions
        }
    }
}

pub struct Wire {
    speech: Speech,
    /// The finished calls, which a Responses reply repeats at its end.
    output: Vec<Value>,
    calls: usize,
    /// Messages sends numbered blocks: the kind of the open one, and how many
    /// have ended.
    open: &'static str,
    blocks: usize,
}

fn named(name: &str, mut body: Value) -> String {
    body["type"] = json!(name);
    format!("event: {name}\ndata: {body}\n\n")
}

fn chunk(delta: Value, finish: Value) -> String {
    let body = json!({"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]});
    format!("data: {body}\n\n")
}

impl Wire {
    pub fn new(speech: Speech) -> Wire {
        Wire {
            speech,
            output: Vec::new(),
            calls: 0,
            open: "",
            blocks: 0,
        }
    }

    pub fn begin(&self, prompt: i64, cached: i64) -> String {
        match self.speech {
            Speech::Completions => chunk(json!({"role": "assistant"}), Value::Null),
            Speech::Responses => named(
                "response.created",
                json!({"response": {"status": "in_progress"}}),
            ),
            Speech::Messages => named(
                "message_start",
                json!({"message": {"usage": {"input_tokens": prompt - cached,
                    "cache_read_input_tokens": cached, "output_tokens": 1}}}),
            ),
        }
    }

    fn close(&mut self) -> String {
        let mut out = String::new();
        if self.open == "thinking" {
            out += &self.delta(json!({"type": "signature_delta", "signature": "signed"}));
        }
        if !self.open.is_empty() {
            out += &named("content_block_stop", json!({"index": self.blocks}));
            self.blocks += 1;
            self.open = "";
        }
        out
    }

    fn block(&mut self, kind: &'static str, start: Value) -> String {
        if self.open == kind && kind != "tool_use" {
            return String::new();
        }
        let mut out = self.close();
        self.open = kind;
        out += &named(
            "content_block_start",
            json!({"index": self.blocks, "content_block": start}),
        );
        out
    }

    fn delta(&self, delta: Value) -> String {
        named(
            "content_block_delta",
            json!({"index": self.blocks, "delta": delta}),
        )
    }

    pub fn think(&mut self, s: &str) -> String {
        match self.speech {
            Speech::Completions => chunk(json!({"reasoning_content": s}), Value::Null),
            Speech::Responses => {
                named("response.reasoning_summary_text.delta", json!({"delta": s}))
            }
            Speech::Messages => {
                let start = json!({"type": "thinking", "thinking": "", "signature": ""});
                self.block("thinking", start)
                    + &self.delta(json!({"type": "thinking_delta", "thinking": s}))
            }
        }
    }

    pub fn text(&mut self, s: &str) -> String {
        match self.speech {
            Speech::Completions => chunk(json!({"content": s}), Value::Null),
            Speech::Responses => named("response.output_text.delta", json!({"delta": s})),
            Speech::Messages => {
                self.block("text", json!({"type": "text", "text": ""}))
                    + &self.delta(json!({"type": "text_delta", "text": s}))
            }
        }
    }

    pub fn call(&mut self, id: &str, name: &str, args: &[String]) -> String {
        let at = self.calls;
        self.calls += 1;
        let mut out;
        match self.speech {
            Speech::Completions => {
                let first = json!({"index": at, "id": id, "type": "function",
                    "function": {"name": name, "arguments": ""}});
                out = chunk(json!({"tool_calls": [first]}), Value::Null);
                for piece in args {
                    let next = json!({"index": at, "function": {"arguments": piece}});
                    out += &chunk(json!({"tool_calls": [next]}), Value::Null);
                }
            }
            Speech::Responses => {
                let item = format!("item_{at}");
                let mut call = json!({"id": item, "type": "function_call", "call_id": id,
                    "name": name, "arguments": ""});
                out = named("response.output_item.added", json!({"item": call}));
                for piece in args {
                    out += &named(
                        "response.function_call_arguments.delta",
                        json!({"item_id": item, "delta": piece}),
                    );
                }
                call["arguments"] = json!(args.concat());
                self.output.push(call);
            }
            Speech::Messages => {
                let start = json!({"type": "tool_use", "id": id, "name": name, "input": {}});
                out = self.block("tool_use", start);
                for piece in args {
                    out += &self.delta(json!({"type": "input_json_delta", "partial_json": piece}));
                }
            }
        }
        out
    }

    pub fn end(&mut self, prompt: i64, completion: i64, cached: i64) -> String {
        let called = self.calls > 0;
        match self.speech {
            Speech::Completions => {
                let finish = if called { "tool_calls" } else { "stop" };
                let usage = json!({"choices": [], "usage": {"prompt_tokens": prompt,
                    "completion_tokens": completion, "total_tokens": prompt + completion,
                    "prompt_tokens_details": {"cached_tokens": cached}}});
                let last = chunk(json!({}), json!(finish));
                format!("{last}data: {usage}\n\ndata: [DONE]\n\n")
            }
            Speech::Responses => named(
                "response.completed",
                json!({"response": {"status": "completed", "output": self.output,
                    "usage": {"input_tokens": prompt, "output_tokens": completion,
                        "total_tokens": prompt + completion,
                        "input_tokens_details": {"cached_tokens": cached}}}}),
            ),
            Speech::Messages => {
                let reason = if called { "tool_use" } else { "end_turn" };
                self.close()
                    + &named(
                        "message_delta",
                        json!({"delta": {"stop_reason": reason},
                            "usage": {"output_tokens": completion}}),
                    )
                    + &named("message_stop", json!({}))
            }
        }
    }
}
