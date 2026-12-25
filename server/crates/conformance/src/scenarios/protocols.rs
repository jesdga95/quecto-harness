use super::*;
use crate::mcp::ONE_PIXEL;
use crate::reply::{Reply, call, status, text, texts, think};
use base64::{Engine, prelude::BASE64_STANDARD};

const PROTOCOLS: [&str; 5] = ["llamacpp", "basalt", "chat", "responses", "anthropic"];

const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";

fn turn_and_state(r: &mut Run) {
    r.session();
    r.fake
        .queue([think(&["Weigh <a> & b.\u{2028} ", "Then answer."])
            .and_text(&["It is ", "\"done\" <now> & é 日本\u{2029}."])
            .usage(1200, 30, 200)]);
    r.say("Say <hi> & \"bye\" \u{2028} é");
    r.fake.queue([text("Again.")]);
    r.say("once more");
    r.entries();
    r.call("GET", "/api/models", "");
    r.call("GET", "/api/models/props?id=test-model", "");
    r.call("GET", "/api/agents", "");
    r.call("GET", "/api/state", "");
}

fn tools(r: &mut Run) {
    r.file("a.txt", "one <two> & three\n");
    r.session();
    r.fake.queue([
        think(&["Read it."])
            .and_text(&["Reading."])
            .and_calls(vec![call("read", r#"{"path":"a.txt"}"#).split(3)]),
        Reply::default().and_calls(vec![
            call("grep", r#"{"text":"two"}"#),
            call("read", r#"{"path":"missing.txt"}"#).split(2),
        ]),
        Reply::default().and_calls(vec![
            call("bash", r#"{"command":"printf 'x<y>&z'"}"#).id("-"),
        ]),
        text("Read it all."),
    ]);
    r.say("read a.txt");
    r.fake.queue([text("Yes.")]);
    r.say("and again?");
    r.entries();
}

fn sampling(r: &mut Run) {
    r.session();
    for effort in [
        "auto", "off", "low", "medium", "high", "xhigh", "", "extreme",
    ] {
        r.call(
            "PUT",
            "/api/sessions/{s}/effort",
            &format!(r#"{{"effort":"{effort}"}}"#),
        );
        if effort != "extreme" {
            r.fake
                .queue([think(&["t"]).and_text(&[&format!("ok {effort}")])]);
            r.say(&format!("effort {effort}"));
        }
    }
}

fn attachments(r: &mut Run) {
    let png = BASE64_STANDARD.decode(ONE_PIXEL).unwrap_or_default();
    let img = r.paste("shot.png", &png);
    let pdf = r.paste("doc.pdf", PDF);
    let video = r.paste(
        "clip.mp4",
        b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom",
    );
    let bytes = r.paste("blob.bin", &[0, 1, 2, 3]);
    r.file("notes.txt", "alpha <b> & c\n");
    r.session();
    r.fake.queue([
        text("Seen."),
        text("Also seen."),
        text("And this."),
        text("And that."),
    ]);
    let notes = format!("{}/notes.txt", r.project.display());
    let gone = format!("{}/nope.txt", r.project.display());
    r.message(json!({"text": "look", "attachments": [img, notes]}));
    r.message(json!({"text": "", "attachments": [pdf]}));
    r.message(json!({"text": "video", "attachments": [video]}));
    r.message(json!({"text": "bytes", "attachments": [bytes]}));
    r.message(json!({"text": "relative", "attachments": ["notes.txt"]}));
    r.message(json!({"text": "gone", "attachments": [gone]}));
    r.message(json!({"text": "  "}));
    r.entries();
}

fn error_frame(protocol: &str) -> &'static str {
    match protocol {
        "anthropic" => {
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"broke <here>\"}}\n\n"
        }
        "responses" => {
            "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"broke <here>\"}}}\n\n"
        }
        _ => {
            "data: {\"error\":{\"code\":500,\"message\":\"broke <here>\",\"type\":\"server_error\"}}\n\n"
        }
    }
}

fn errors(r: &mut Run) {
    r.session();
    let protocol = r.scenario.protocol;
    for reply in [
        status(
            400,
            r#"{"error":{"message":"bad <thing> & worse","code":400,"type":"invalid_request_error"}}"#,
        ),
        status(401, r#"{"error":{"message":"no"}}"#),
        status(403, "nope"),
        status(404, r#"{"message":"gone"}"#),
        status(422, "z".repeat(400)),
        status(200, "not json").content_type("application/json"),
        Reply::default().raw("data: not json\n\ndata: {broken\n\nwhat: is this\n\n"),
        Reply::default().raw(": only a comment\n\n"),
        Reply::default().raw(error_frame(protocol)),
        texts(&["Half a "]).cut(),
    ] {
        r.fake.queue(repeated(reply.clone(), 6));
        if reply.status != 0 && reply.status < 500 && reply.status != 200 {
            r.fake.state().replies.truncate(1);
        }
        let n = r.ends();
        r.send("fail");
        r.ended(n);
        r.fake.state().replies.clear();
    }
    r.entries();
}

fn overflow(r: &mut Run) {
    r.session();
    r.fake.queue([text(&"A long answer. ".repeat(400))]);
    r.say("first");
    let body = match r.scenario.protocol {
        "llamacpp" | "basalt" => recorded("llamacpp-overflow.json"),
        "anthropic" => r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 40000 tokens > 32768 maximum"}}"#.into(),
        _ => recorded("openai-overflow.json"),
    };
    let over = status(400, body);
    r.fake.queue([
        over.clone(),
        text("Summary of the earlier work."),
        text("After compaction."),
    ]);
    r.say("second");
    r.fake.queue([over.clone(), over]);
    r.say("third");
    r.entries();
}

fn whole(protocol: &str) -> &'static str {
    match protocol {
        "anthropic" => {
            r#"{"content":[{"type":"thinking","thinking":"hm","signature":"s"},{"type":"text","text":"Whole."},{"type":"tool_use","id":"tu_1","name":"bash","input":{"command":"echo w"}}],"stop_reason":"tool_use","usage":{"input_tokens":5,"output_tokens":2}}"#
        }
        "responses" => {
            r#"{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"Whole."}]},{"type":"function_call","call_id":"c1","name":"bash","arguments":"{\"command\":\"echo w\"}"}],"usage":{"input_tokens":5,"output_tokens":2,"total_tokens":7}}"#
        }
        _ => {
            r#"{"choices":[{"message":{"role":"assistant","content":"Whole.","reasoning_content":"hm","tool_calls":[{"id":"c1","type":"function","function":{"name":"bash","arguments":"{\"command\":\"echo w\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":5,"completion_tokens":2,"total_tokens":7}}"#
        }
    }
}

fn whole_reply(r: &mut Run) {
    r.session();
    let raw = whole(r.scenario.protocol);
    r.fake.queue([
        Reply::default().raw(raw).content_type("application/json"),
        text("done"),
    ]);
    r.say("answer whole");
    r.entries();
}

/// The scenarios every protocol plays.
fn each(protocol: &'static str) -> Vec<Scenario> {
    let junk = format!(
        "junk: x\n\n{}",
        text("Some output.").frames(protocol).concat()
    );
    let mut all = vec![
        Scenario::new("turn", turn_and_state),
        Scenario::new("tools", tools).full(),
        Scenario::new("sampling", sampling)
            .full()
            .setup(with_agent(json!({
            "temperature": 0.25, "top_p": 0.9, "top_k": 30, "repeat_penalty": 1.1, "seed": 7,
            "max_tokens": 512, "preserve_reasoning": false,
            "instructions": "Answer <briefly> & plainly.", "effort": "auto"}))),
        Scenario::new("attachments", attachments),
        Scenario::new("errors", errors),
        Scenario::new("overflow", overflow),
        Scenario::new("whole_reply", whole_reply).full(),
        turn(
            "leaked_call",
            "go",
            vec![text("<tool_call>{\"name\":\"bash\"}</tool_call>")],
        ),
        turn("length", "go", vec![text("cut off").finish("length")]),
        turn("empty_reply", "go", repeated(Reply::default(), 6)),
        turn("dropped_frames", "go", vec![Reply::default().raw(junk)]),
    ];
    for sc in &mut all {
        sc.name = format!("{protocol}_{}", sc.name);
        sc.protocol = protocol;
    }
    all
}

/// Answers every command alike, for a recorded command whose real output
/// carries dates and owners.
fn fixed_shell(r: &mut Run) {
    r.shell("fixed-shell", "#!/bin/sh\necho fixed output\n");
}

pub fn scenarios() -> Vec<Scenario> {
    let mut all: Vec<Scenario> = PROTOCOLS.into_iter().flat_map(each).collect();
    all.extend([
        Scenario::new("basalt_answer_now", |r| {
            r.session();
            r.fake.queue([think(&["Long thought. ", "More."])
                .and_text(&["Answer."])
                .gate("answer_now", 2)]);
            let n = r.ends();
            let now = "/api/sessions/{s}/answer-now";
            r.call("POST", now, "");
            r.send("think");
            r.wait("reasoning", "Long", 1);
            r.settle();
            r.entries();
            r.call("POST", now, "");
            r.ended(n);
            r.call("POST", now, "");
        })
        .protocol("basalt"),
        Scenario::new("llamacpp_answer_now_unsupported", |r| {
            r.session();
            r.fake
                .queue([think(&["Thought."]).and_text(&["Answer."]).gate("g", 2)]);
            let n = r.ends();
            r.send("think");
            r.wait("reasoning", "Thought", 1);
            r.call("POST", "/api/sessions/{s}/answer-now", "");
            r.fake.release("g");
            r.ended(n);
        }),
        turn(
            "anthropic_redacted_and_cache",
            "go",
            vec![
                Reply::default().raw(recorded("anthropic-stream.txt")),
                text("after"),
            ],
        )
        .full()
        .setup(project_file("a.txt", "a\n")),
        turn(
            "chat_recorded_stream",
            "go",
            vec![
                Reply::default().raw(recorded("openai-stream.txt")),
                text("after"),
            ],
        )
        .full()
        .setup(fixed_shell),
        Scenario::new("llamacpp_router", |r| {
            r.session();
            r.call("GET", "/api/models", "");
            r.call("GET", "/api/models/props?id=Alpha-12B", "");
            r.fake.queue([text("From the router.")]);
            r.say("hi");
            r.entries();
        })
        .setup(|r| {
            r.fake.state().props = recorded("props-router.json");
            r.fake.state().models = recorded("v1-models.json");
            r.agent()["model"] = json!("Alpha-12B");
        }),
        Scenario::new("llamacpp_probe_errors", |r| {
            r.session();
            r.call("GET", "/api/models", "");
            r.call("GET", "/api/models/props?id=test-model", "");
            r.fake.queue([text("x"), text("x")]);
            let n = r.ends();
            r.send("hi");
            r.ended(n);
            r.entries();
        })
        .setup(|r| {
            r.fake.state().probe = Some((503, r#"{"error":{"message":"Loading model"}}"#.into()));
        }),
        Scenario::new("anthropic_model_pages", |r| {
            r.call("GET", "/api/models", "");
            r.call("GET", "/api/models/props?id=unknown-model", "");
        })
        .protocol("anthropic")
        .setup(|r| r.fake.state().models = recorded("anthropic-models-2.json")),
        turn(
            "retry_then_ok",
            "go",
            vec![
                status(429, r#"{"error":{"message":"slow down"}}"#).header("Retry-After", "1"),
                status(529, r#"{"error":{"message":"busy"}}"#),
                status(503, r#"{"error":{"message":"Loading model"}}"#),
                text("Through."),
            ],
        ),
        turn(
            "retry_after_partial_output",
            "go",
            vec![think(&["some"]).cut(), text("Second try.")],
        ),
        Scenario::new("unreachable", |r| {
            r.session();
            let n = r.ends();
            r.send("anyone?");
            r.ended(n);
            r.entries();
            r.call("GET", "/api/models", "");
        })
        .setup(with_agent(json!({"url": "http://127.0.0.1:1"}))),
    ]);
    all
}
