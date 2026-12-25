use super::*;
use crate::protocols::anthropic::build_body;
use std::time::Duration;

/// Answers from captures: a model list in two pages, one model entry, a 404
/// for any other, and the given reply to a turn.
async fn server(turn: Vec<u8>) -> Server {
    Server::start(move |r| {
        if r.header("anthropic-version").is_empty() {
            return json(
                400,
                r#"{"type":"error","error":{"message":"anthropic-version: header is required"}}"#,
            );
        }
        match (r.path(), r.query("after_id")) {
            ("/v1/models", "") => json(200, fixture("anthropic-models-1.json")),
            ("/v1/models", "claude-sonnet-5-5") => json(200, fixture("anthropic-models-2.json")),
            ("/v1/models", _) => json(
                200,
                r#"{"data":[],"has_more":false,"first_id":null,"last_id":null}"#,
            ),
            ("/v1/models/claude-haiku-5-5", _) => json(200, fixture("anthropic-model.json")),
            ("/v1/messages", _) => event_stream(turn.clone()),
            (path, _) if path.starts_with("/v1/models/") => {
                json(404, fixture("anthropic-notfound.json"))
            }
            _ => Answer::new(404, ""),
        }
    })
    .await
}

fn stream_of(frames: &[&str]) -> Vec<u8> {
    format!("{}\n\n", frames.join("\n\n")).into_bytes()
}

#[tokio::test]
async fn models_follow_the_pages() {
    let server = server(Vec::new()).await;
    let models = client(&server, "anthropic").models(&never()).await.unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "claude-fable-5-2",
            "claude-haiku-5-5",
            "claude-sonnet-5-5",
            "claude-opus-5-5",
            "claude-fable-5-1",
            "claude-opus-5"
        ]
    );
    let haiku = &models[1];
    assert_eq!(
        (haiku.ctx_hint, &haiku.status),
        (1_000_000, &ModelStatus::Loaded)
    );
    assert_eq!(haiku.modalities, ["text", "image"]);
    let efforts = |m: &Model| {
        m.efforts
            .as_ref()
            .unwrap()
            .iter()
            .map(|e| e.as_str().to_owned())
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(efforts(haiku), "auto off low medium high xhigh");
    assert_eq!(efforts(&models[3]), "auto low medium high xhigh");
}

#[tokio::test]
async fn an_unknown_model_is_not_found() {
    let server = server(Vec::new()).await;
    let refused = client(&server, "anthropic")
        .prepare(&never(), "claude-nope")
        .await;
    assert_eq!(kind(&refused), ErrorKind::NotFound);
}

/// The capture is a turn that thought, then called a tool.
#[tokio::test]
async fn a_captured_turn_is_decoded() {
    let server = server(fixture("anthropic-stream.txt")).await;
    let req = ChatRequest {
        model: "claude-haiku-5-5".to_owned(),
        effort: Effort::High,
        max_tokens: 0,
        ..ask("hi")
    };
    let (reply, events, end) =
        chat(&Client::new(&server.url, "sk-ant-test", "anthropic"), &req).await;
    end.unwrap();
    assert!(reply.reasoning.contains("1591"));
    assert_eq!(
        (reply.finish_reason.as_str(), reply.dropped),
        (FINISH_TOOL_CALLS, 0)
    );
    let [call] = reply.tool_calls.as_slice() else {
        panic!("{:?}", reply.tool_calls);
    };
    assert!(call.id.starts_with("toolu_") && call.function.name == "read");
    assert!(call.function.arguments.contains("/tmp/1591.txt"));
    let mut arguments = String::new();
    for e in &events {
        if let Event::ToolCall {
            index,
            arguments: a,
            ..
        } = e
        {
            assert_eq!(*index, 0);
            arguments += a;
        }
    }
    assert_eq!(call.function.arguments, arguments);
    let usage = reply.usage.unwrap();
    assert_eq!(
        (
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens
        ),
        (398, 233, Some(0))
    );

    let sent = server.last();
    assert_eq!(
        (sent.header("x-api-key"), sent.header("authorization")),
        ("sk-ant-test", "")
    );
    let body = parsed(&sent.body);
    assert_eq!(body["max_tokens"], 128_000, "the model's own limit");
    assert_eq!(
        (&body["output_config"]["effort"], &body["thinking"]["type"]),
        (&"high".into(), &"adaptive".into())
    );
}

#[tokio::test]
async fn finish_reasons_are_translated() {
    for (reason, want) in [
        ("end_turn", FINISH_STOP),
        ("max_tokens", FINISH_LENGTH),
        ("refusal", "refusal"),
    ] {
        let delta = format!(
            r#"data: {{"type":"message_delta","delta":{{"stop_reason":"{reason}"}},"usage":{{"output_tokens":1}}}}"#
        );
        let (reply, _, end) = frames(
            "anthropic",
            &[
                r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1}}}"#,
                r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}"#,
                &delta,
                r#"data: {"type":"message_stop"}"#,
            ],
        )
        .await;
        end.unwrap();
        assert_eq!(reply.finish_reason, want);
    }
}

/// The system prompt has its own field, results of parallel calls share one
/// user message, and neither sampling nor earlier thinking is sent.
#[test]
fn the_body_takes_the_shape_of_the_api() {
    let mut look = Message::new("user", "");
    look.parts = vec![Part::text("look"), Part::image("image/png", &[1, 2])];
    let mut said = Message::new("assistant", "");
    "hmm".clone_into(&mut said.reasoning_content);
    said.tool_calls = vec![
        ToolCall::function("a", "read", r#"{"path":"x"}"#),
        ToolCall::function("b", "read", ""),
    ];
    let result = |id: &str, text: &str| Message {
        tool_call_id: id.to_owned(),
        ..Message::new("tool", text)
    };
    let req = ChatRequest {
        effort: Effort::Auto,
        temperature: Some(0.2),
        top_k: Some(40),
        tools: vec![read_tool()],
        messages: vec![
            Message::new("system", "Be terse."),
            look,
            said,
            result("a", "one"),
            result("b", "two"),
            Message::new("user", "go on"),
        ],
        ..ChatRequest::default()
    };
    let raw = String::from_utf8(build_body(&req, 100)).unwrap();
    let body = parsed(raw.as_bytes());
    assert_eq!(body["system"], "Be terse.");
    for field in ["thinking", "temperature", "top_k"] {
        assert!(body.get(field).is_none(), "{field}");
    }
    assert!(body["tools"][0]["input_schema"].is_object());
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["content"][1]["type"], "image");
    assert_eq!(messages[1]["content"].as_array().unwrap().len(), 2);
    assert_eq!(messages[1]["content"][1]["input"], serde_json::json!({}));
    assert!(!raw.contains("hmm"));
    assert_eq!(messages[2]["content"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn overflow_is_recognised() {
    let server = Server::start(|_| {
        json(400, r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 1000001 tokens > 1000000 maximum"}}"#)
    })
    .await;
    let end = chat(&client(&server, "anthropic"), &ask("x")).await.2;
    assert_eq!(kind(&end), ErrorKind::ContextOverflow);
}

/// A reply that thought is recorded block for block, and the record goes back
/// in place of a rebuilt message.
#[tokio::test]
async fn a_reply_that_thought_is_replayed() {
    let server = server(fixture("anthropic-stream.txt")).await;
    let (reply, _, end) = chat(&client(&server, "anthropic"), &ask("x")).await;
    end.unwrap();
    let record = parsed(reply.replay.get().as_bytes());
    assert_eq!(record["protocol"], "anthropic");
    let blocks = record["content"].as_array().unwrap();
    let (first, last) = (&blocks[0], &blocks[blocks.len() - 1]);
    let signature = first["signature"].as_str().unwrap();
    assert!(!signature.is_empty());
    assert_eq!(
        (&first["type"], first["thinking"].as_str()),
        (&"thinking".into(), Some(reply.reasoning.as_str()))
    );
    assert_eq!(
        (&last["type"], &last["input"]["path"]),
        (&"tool_use".into(), &"/tmp/1591.txt".into())
    );

    let mut said = Message::new("assistant", "rebuilt");
    said.tool_calls.clone_from(&reply.tool_calls);
    said.replay = reply.replay.clone();
    let mut result = Message::new("tool", "The answer checks out.");
    result.tool_call_id.clone_from(&reply.tool_calls[0].id);
    let req = ChatRequest {
        messages: vec![Message::new("user", "hi"), said, result],
        ..ChatRequest::default()
    };
    let raw = String::from_utf8(build_body(&req, 10)).unwrap();
    assert!(raw.contains(signature) && !raw.contains("rebuilt"));
}

#[tokio::test]
async fn a_reply_without_thinking_records_nothing() {
    let (reply, _, end) = frames(
        "anthropic",
        &[
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}"#,
            r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
        ],
    )
    .await;
    end.unwrap();
    assert!(!reply.replay.is_some());
}

/// A refusal that says when to come back carries the wait, and an overload
/// sent inside the stream reads like one sent as a status.
#[tokio::test]
async fn busy_carries_the_wait() {
    let limited = Server::start(|_| {
        json(429, r#"{"type":"error","error":{"type":"rate_limit_error","message":"Number of request tokens has exceeded your rate limit"}}"#)
            .header("Retry-After", "12")
    })
    .await;
    let e = chat(&client(&limited, "anthropic"), &ask("x"))
        .await
        .2
        .unwrap_err();
    assert_eq!(
        (e.kind, e.retry_after),
        (ErrorKind::Busy, Duration::from_secs(12))
    );

    let overloaded = server(stream_of(&[
        r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1}}}"#,
        r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
    ]))
    .await;
    let end = chat(&client(&overloaded, "anthropic"), &ask("x")).await.2;
    assert_eq!(kind(&end), ErrorKind::Busy);
}
