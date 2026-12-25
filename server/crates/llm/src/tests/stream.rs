use super::*;
use crate::protocols::{chat as completions, llamacpp::build_body};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

/// Answers the read-only endpoints from captures and refuses a model-scoped
/// read that does not say autoload=false.
async fn router() -> Server {
    Server::start(|r| match (r.path(), r.query("model")) {
        ("/props", "") => json(200, fixture("props-router.json")),
        ("/props", _) if r.query("autoload") != "false" => Answer::new(500, "autoload"),
        ("/props", "Delta3.8-27B+Q5") => json(200, fixture("props-reasoning.json")),
        ("/props", _) => json(200, fixture("props-model.json")),
        ("/v1/models", _) => json(200, fixture("v1-models.json")),
        _ => Answer::new(404, ""),
    })
    .await
}

#[tokio::test]
async fn detects_a_router() {
    let info = client(&router().await, "llamacpp")
        .detect(&never())
        .await
        .unwrap();
    assert_eq!(
        (info.mode, info.build.as_str(), info.autoload),
        (ServerMode::Router, "b10812-8b4b3558f", true)
    );
    assert_eq!((info.n_ctx, info.model.as_str()), (0, ""));
}

#[tokio::test]
async fn detects_a_single_model() {
    let server = Server::start(|_| json(200, r#"{"model_alias":"local","build_info":"b1","default_generation_settings":{"n_ctx":4096}}"#)).await;
    let info = client(&server, "llamacpp").detect(&never()).await.unwrap();
    assert_eq!(
        (info.mode, info.model.as_str(), info.n_ctx),
        (ServerMode::Single, "local", 4096)
    );
}

#[tokio::test]
async fn models_carry_a_context_hint() {
    let models = client(&router().await, "llamacpp")
        .models(&never())
        .await
        .unwrap();
    let got: Vec<_> = models
        .iter()
        .map(|m| {
            (
                m.id.as_str(),
                m.status.clone(),
                m.ctx_hint,
                m.ctx_source.as_str(),
            )
        })
        .collect();
    let off = ModelStatus::Unloaded;
    let mut want = vec![
        ("Alpha-12B", ModelStatus::Loaded, 131_072, "meta"),
        ("Beta 30B Q5", off.clone(), 131_072, "args"),
        ("Gamma3.6-35B-A3B Q5", off.clone(), 262_144, "args"),
        ("Delta3.8-27B Q5", off.clone(), 262_144, "args"),
        ("Delta3.8-27B Q8", off.clone(), 262_144, "args"),
        ("Epsilon-Flash-Next IQ4", off, 131_072, "args"),
    ];
    let mut sorted = got.clone();
    sorted.sort_by_key(|m| m.0);
    want.sort_by_key(|m| m.0);
    assert_eq!(sorted, want);
    assert_eq!(
        (models[0].modalities.len(), models[0].modalities[0].as_str()),
        (3, "text")
    );
}

#[tokio::test]
async fn props_carry_the_caps() {
    let server = router().await;
    let c = client(&server, "llamacpp");
    let p = c.props(&never(), "Alpha-12B").await.unwrap();
    assert_eq!(
        (p.model.as_str(), p.n_ctx, p.total_slots, p.sleeping),
        ("Alpha-12B", 131_072, 2, false)
    );
    let caps = &p.caps;
    assert!(caps.known && caps.tool_calls && caps.parallel_tool_calls && caps.system_role);
    assert!(!caps.reasoning_effort && !caps.preserve_reasoning);
    let p = c.props(&never(), "Delta3.8-27B Q5").await.unwrap();
    assert!(p.caps.reasoning_effort && p.caps.preserve_reasoning);
}

/// Only prepare may load a model. Every other call says it must not.
#[tokio::test]
async fn only_prepare_loads_a_model() {
    let server = Server::start(|r| match r.path() {
        "/props" if r.query("model").is_empty() => json(200, fixture("props-router.json")),
        "/props" => json(200, fixture("props-model.json")),
        _ => json(200, fixture("v1-models.json")),
    })
    .await;
    let c = client(&server, "llamacpp");
    c.detect(&never()).await.unwrap();
    c.models(&never()).await.unwrap();
    c.props(&never(), "Alpha-12B").await.unwrap();
    assert!(
        server
            .seen()
            .iter()
            .all(|r| !r.target.contains("autoload=true"))
    );
    c.prepare(&never(), "Alpha-12B").await.unwrap();
    assert_eq!(
        server.last().query("autoload"),
        "false",
        "it is loaded already"
    );
    c.prepare(&never(), "Beta 30B Q5").await.unwrap();
    assert_eq!(server.last().query("autoload"), "true");
    assert_eq!(server.last().query("model"), "Beta+30B+Q5");
}

#[test]
fn preserved_thinking_is_sent_where_it_is_acted_on() {
    let able = Caps {
        known: true,
        preserve_reasoning: true,
        ..Caps::default()
    };
    let unable = Caps {
        known: true,
        ..Caps::default()
    };
    for (effort, keep, caps, want) in [
        (Effort::Auto, true, able.clone(), Some(true)),
        (Effort::Auto, false, able.clone(), Some(false)),
        (Effort::Auto, true, unable, None),
        (Effort::Auto, true, Caps::default(), None),
        (Effort::Off, true, able, Some(true)),
    ] {
        let off = effort == Effort::Off;
        let req = ChatRequest {
            effort,
            preserve_reasoning: keep,
            caps,
            ..ChatRequest::default()
        };
        let body = parsed(&build_body(&req).unwrap());
        let kwargs = &body["chat_template_kwargs"];
        assert_eq!(kwargs["preserve_reasoning"].as_bool(), want);
        assert_eq!(kwargs["enable_thinking"].as_bool(), off.then_some(false));
    }
}

#[test]
fn sampling_fields_are_sent_when_set() {
    for build in [build_body, completions::build_body] {
        let req = ChatRequest {
            temperature: Some(0.35),
            top_p: Some(0.0),
            seed: Some(7),
            ..ChatRequest::default()
        };
        let body = parsed(&build(&req).unwrap());
        assert_eq!(
            (
                body["temperature"].as_f64(),
                body["top_p"].as_f64(),
                body["seed"].as_i64()
            ),
            (Some(0.35), Some(0.0), Some(7))
        );
        let body = parsed(&build(&ChatRequest::default()).unwrap());
        assert!(body.get("temperature").is_none() && body.get("top_p").is_none());
    }
}

/// The OpenAI API defines neither top_k nor repeat_penalty.
#[test]
fn only_llamacpp_carries_its_own_sampling_fields() {
    let req = ChatRequest {
        top_k: Some(40),
        repeat_penalty: Some(1.1),
        ..ChatRequest::default()
    };
    let body = parsed(&build_body(&req).unwrap());
    assert_eq!(
        (body["top_k"].as_i64(), body["repeat_penalty"].as_f64()),
        (Some(40), Some(1.1))
    );
    let body = parsed(&completions::build_body(&req).unwrap());
    assert!(body.get("top_k").is_none() && body.get("repeat_penalty").is_none());
}

#[test]
fn thinking_rides_the_assistant_message() {
    let mut thought = Message::new("assistant", "hi");
    "they said hello".clone_into(&mut thought.reasoning_content);
    let req = ChatRequest {
        messages: vec![
            Message::new("user", "hello"),
            thought,
            Message::new("assistant", "no thinking here"),
        ],
        ..ChatRequest::default()
    };
    let body = parsed(&build_body(&req).unwrap());
    let thinking: Vec<_> = (0..3)
        .map(|i| {
            body["messages"][i]
                .get("reasoning_content")
                .and_then(Value::as_str)
        })
        .collect();
    assert_eq!(thinking, [None, Some("they said hello"), None]);
}

#[test]
fn effort_is_a_level_or_a_budget() {
    let known = Caps {
        known: true,
        reasoning_effort: true,
        ..Caps::default()
    };
    for (effort, takes_levels, level, budget) in [
        ("auto", true, None, None),
        ("auto", false, None, None),
        ("off", true, None, Some(0)),
        ("off", false, None, Some(0)),
        ("low", true, Some("low"), None),
        ("low", false, None, Some(2048)),
        ("medium", true, Some("medium"), None),
        ("medium", false, None, Some(8192)),
        ("high", true, Some("high"), None),
        ("high", false, None, Some(-1)),
        ("xhigh", true, Some("xhigh"), None),
        ("xhigh", false, None, Some(-1)),
    ] {
        let req = ChatRequest {
            effort: Effort::from(effort),
            caps: if takes_levels {
                known.clone()
            } else {
                Caps::default()
            },
            ..ChatRequest::default()
        };
        let body = parsed(&build_body(&req).unwrap());
        assert_eq!(
            body.get("reasoning_effort").and_then(Value::as_str),
            level,
            "{effort}"
        );
        assert_eq!(
            body.get("reasoning_budget").and_then(Value::as_i64),
            budget,
            "{effort}"
        );
        assert_eq!(
            (
                &body["reasoning_format"],
                &body["tool_choice"],
                &body["stream"]
            ),
            (&"deepseek".into(), &"auto".into(), &true.into())
        );
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(body.get("tools").is_none());
        match effort {
            "auto" => assert!(body.get("chat_template_kwargs").is_none()),
            "off" => assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false),
            _ => {}
        }
    }
}

const DONE: &str = "data: [DONE]";
const CALLED: &str = r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#;

#[tokio::test]
async fn a_plain_reply() {
    let (reply, events, end) = frames(
        "llamacpp",
        &[
            r#"data: {"choices":[{"index":0,"delta":{"role":"assistant","content":"Hel"}}]}"#,
            r#"data: {"choices":[{"index":0,"delta":{"content":"lo"},"finish_reason":"stop"}]}"#,
            r#"data: {"choices":[],"usage":{"prompt_tokens":44,"completion_tokens":48,"prompt_tokens_details":{"cached_tokens":12}},"timings":{"predicted_per_second":52.94,"cache_n":236}}"#,
            DONE,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!(
        (reply.content.as_str(), reply.finish_reason.as_str()),
        ("Hello", "stop")
    );
    let usage = reply.usage.unwrap();
    assert_eq!((usage.total_tokens, usage.cached_tokens), (92, Some(12)));
    assert_eq!(reply.timings.unwrap().cache_n, 236);
    assert_eq!((reply.chunks, reply.dropped), (3, 0));
    use Event::{Content, Finish, Timings, Usage};
    assert!(matches!(
        events.as_slice(),
        [Content(_), Content(_), Finish(_), Usage(_), Timings(_)]
    ));
}

#[tokio::test]
async fn a_tool_call_in_fragments() {
    let (reply, events, end) = frames(
        "llamacpp",
        &[
            r#"data: {"choices":[{"delta":{"reasoning_content":"The user wants"}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_0","type":"function","function":{"name":"bash","arguments":"{\"comm"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"and\":\"ls"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"}"}}]}}]}"#,
            CALLED,
            DONE,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!(
        reply.tool_calls,
        [ToolCall::function("call_0", "bash", r#"{"command":"ls"}"#)]
    );
    assert_eq!(reply.reasoning, "The user wants");
    let pieces = events
        .iter()
        .filter(|e| matches!(e, Event::ToolCall { index: 0, .. }))
        .count();
    assert_eq!(pieces, 3);
}

#[tokio::test]
async fn a_tool_call_without_index_or_id() {
    let (reply, _, end) = frames(
        "llamacpp",
        &[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"\"a.txt\"}"}}]}}]}"#,
            CALLED,
            DONE,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!(
        reply.tool_calls,
        [ToolCall::function("call_0", "read", r#"{"path":"a.txt"}"#)]
    );
}

/// An id repeats whole on every fragment, and a name arrives in pieces that
/// may occur in the part already assembled.
#[tokio::test]
async fn a_tool_name_in_pieces() {
    let (reply, _, end) = frames(
        "llamacpp",
        &[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","function":{"name":"ask_user_q"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","function":{"name":"u"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"estion","arguments":"{}"}}]}}]}"#,
            CALLED,
            DONE,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!(
        reply.tool_calls,
        [ToolCall::function("call_a", "ask_user_question", "{}")]
    );
}

#[tokio::test]
async fn two_tool_calls_interleaved() {
    let (reply, _, end) = frames(
        "llamacpp",
        &[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read","arguments":"{\"path\""}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"id":"b","function":{"name":"bash","arguments":"{\"comm"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":":\"a\"}"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"arguments":"and\":\"ls\"}"}}]}}]}"#,
            CALLED,
            DONE,
        ],
    )
    .await;
    end.unwrap();
    let want = [
        ToolCall::function("a", "read", r#"{"path":"a"}"#),
        ToolCall::function("b", "bash", r#"{"command":"ls"}"#),
    ];
    assert_eq!(reply.tool_calls, want);
}

#[tokio::test]
async fn malformed_frames_are_skipped() {
    let (reply, _, end) = frames(
        "llamacpp",
        &[
            r#"data: {"choices":[{"delta":{"content":"a"}}]}"#,
            r#"data: {"choices":[{"delta":"#,
            "data: not json at all",
            r#"data: {"choices":[{"delta":{"content":"b"},"finish_reason":"stop"}]}"#,
            DONE,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!((reply.content.as_str(), reply.dropped), ("ab", 2));
}

#[tokio::test]
async fn an_early_close_keeps_what_arrived() {
    let (reply, _, end) = frames(
        "llamacpp",
        &[r#"data: {"choices":[{"delta":{"content":"partial"}}]}"#],
    )
    .await;
    assert_eq!(kind(&end), ErrorKind::Upstream);
    assert_eq!(reply.content, "partial");
}

#[tokio::test]
async fn nothing_readable_is_malformed() {
    let (reply, _, end) = frames("llamacpp", &["data: garbage", "data: more garbage"]).await;
    assert_eq!((kind(&end), reply.dropped), (ErrorKind::Malformed, 2));
    assert!(end.unwrap_err().message.contains("2 frames"));
}

#[tokio::test]
async fn an_error_inside_the_stream() {
    let (reply, _, end) = frames(
        "llamacpp",
        &[
            r#"data: {"choices":[{"delta":{"content":"a"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"b"}}]}"#,
            r#"data: {"error":{"code":500,"message":"context shift is disabled"}}"#,
        ],
    )
    .await;
    assert_eq!(
        (kind(&end), reply.content.as_str()),
        (ErrorKind::Upstream, "ab")
    );
    assert!(
        end.unwrap_err()
            .message
            .contains("context shift is disabled")
    );
}

#[tokio::test]
async fn comments_other_fields_and_split_data() {
    let (reply, _, end) = frames(
        "llamacpp",
        &[
            ":ping",
            "event: message\nid: 7\nretry: 3000\ndata: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}",
            "data: {\"choices\":[{\"delta\":\ndata: {\"content\":\"joined\"},\"finish_reason\":\"stop\"}]}",
            DONE,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!((reply.content.as_str(), reply.dropped), ("xjoined", 0));
}

#[tokio::test]
async fn a_reply_that_was_not_streamed() {
    let server = Server::start(|_| {
        json(200, r#"{"choices":[{"message":{"content":"whole"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":2}}"#)
    })
    .await;
    let (reply, _, end) = chat(&client(&server, "llamacpp"), &ask("x")).await;
    end.unwrap();
    assert_eq!(
        (
            reply.content.as_str(),
            reply.finish_reason.as_str(),
            reply.usage.unwrap().total_tokens
        ),
        ("whole", "stop", 3)
    );
}

const HEL: &str = r#"data: {"choices":[{"delta":{"content":"Hel"}}]}"#;

#[tokio::test]
async fn cancelling_from_a_callback() {
    let server = Server::start(|_| Answer::frames(&[HEL])).await;
    let cancel = never();
    let stop = cancel.clone();
    let mut on = move |_| {
        stop.cancel();
        Ok(())
    };
    let (_, end) = client(&server, "llamacpp")
        .chat(&cancel, &ask("x"), &mut on)
        .await;
    assert_eq!(kind(&end), ErrorKind::Canceled);
    assert!(end.unwrap_err().canceled());
}

/// A closed connection is the one signal a server gets while it reads a long
/// prompt, with its headers sent and nothing written.
#[tokio::test]
async fn cancelling_closes_the_connection() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let gone = tokio::spawn(async move {
        let mut conn = BufReader::new(listener.accept().await.unwrap().0);
        gohttp::testing::read_request(&mut conn).await.unwrap();
        conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        conn.flush().await.unwrap();
        let started = Instant::now();
        assert_eq!(conn.read(&mut [0; 1]).await.unwrap(), 0);
        started.elapsed()
    });
    let cancel = never();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop.cancel();
    });
    let (_, end) = Client::new(&url, "", "llamacpp")
        .chat(&cancel, &ask("x"), &mut |_| Ok(()))
        .await;
    assert_eq!(kind(&end), ErrorKind::Canceled);
    assert!(gone.await.unwrap() < Duration::from_secs(1));
}

const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(250);

/// Sends the frames and then holds the connection open.
async fn stalled(sent: &'static [&'static str]) -> Server {
    Server::start(move |_| Answer::frames(sent).wait(Duration::from_secs(10))).await
}

#[tokio::test]
async fn silence_before_the_first_event() {
    let server = stalled(&[]).await;
    let started = Instant::now();
    let end = chat(
        &client(&server, "llamacpp").with_silence(SHORT, LONG),
        &ask("x"),
    )
    .await
    .2;
    assert_eq!(kind(&end), ErrorKind::Stalled);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn silence_after_output_keeps_what_arrived() {
    let server = stalled(&[HEL]).await;
    let (reply, _, end) = chat(
        &client(&server, "llamacpp").with_silence(LONG, SHORT),
        &ask("x"),
    )
    .await;
    assert_eq!(
        (kind(&end), reply.content.as_str()),
        (ErrorKind::Stalled, "Hel")
    );
    assert!(
        !end.unwrap_err().canceled(),
        "a stall is not a cancellation"
    );

    let server = stalled(&[
        r#"data: {"type":"response.created","response":{"status":"in_progress"}}"#,
        r#"data: {"type":"response.output_text.delta","delta":"Hel"}"#,
    ])
    .await;
    let started = Instant::now();
    let (reply, _, end) = chat(
        &client(&server, "responses").with_silence(LONG, SHORT),
        &ask("x"),
    )
    .await;
    assert_eq!(
        (kind(&end), reply.content.as_str()),
        (ErrorKind::Stalled, "Hel")
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// Frames that carry no output leave the first limit in place, since a model
/// may think for long without streaming it.
#[tokio::test]
async fn silent_thinking_keeps_the_first_limit() {
    let server = Server::start(|_| {
        Answer::frames(&[r#"data: {"type":"response.created","response":{"status":"in_progress"}}"#])
            .wait(Duration::from_millis(600))
            .data("data: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\"}\n\n")
            .data("data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[]}}\n\n")
    })
    .await;
    let c = client(&server, "responses")
        .with_silence(Duration::from_secs(2), Duration::from_millis(200));
    let (reply, _, end) = chat(&c, &ask("x")).await;
    end.unwrap();
    assert_eq!(reply.content, "OK");
}

#[tokio::test]
async fn a_steady_stream_outlasts_the_limit() {
    let server = Server::start(|_| {
        let mut answer = Answer::frames(&[]);
        for _ in 0..6 {
            answer = answer
                .data(format!("{HEL}\n\n"))
                .wait(Duration::from_millis(100));
        }
        answer.data("data: [DONE]\n\n")
    })
    .await;
    let c = client(&server, "llamacpp").with_silence(LONG, Duration::from_millis(300));
    let (reply, _, end) = chat(&c, &ask("x")).await;
    end.unwrap();
    assert_eq!(reply.content, "Hel".repeat(6));
}

#[tokio::test]
async fn an_error_from_the_callback_ends_the_reply() {
    let server = Server::start(|_| Answer::frames(&[HEL, HEL, DONE])).await;
    let mut calls = 0;
    let mut on = |_| {
        calls += 1;
        Err(Error::new(ErrorKind::default(), "test", "stop reading"))
    };
    let (_, end) = client(&server, "llamacpp")
        .chat(&never(), &ask("x"), &mut on)
        .await;
    assert_eq!(end.unwrap_err().message, "stop reading");
    assert_eq!(calls, 1);
}

#[tokio::test]
async fn statuses_are_told_apart() {
    for (status, body, want, says) in [
        (
            401,
            r#"{"error":{"message":"bad key"}}"#,
            ErrorKind::Auth,
            "the API key",
        ),
        (403, "", ErrorKind::Auth, "the API key"),
        (
            404,
            r#"{"error":{"message":"model not found"}}"#,
            ErrorKind::NotFound,
            "pick another",
        ),
        (
            400,
            r#"{"error":{"message":"the model foo was not found"}}"#,
            ErrorKind::NotFound,
            "pick another",
        ),
        (
            400,
            r#"{"error":{"message":"bad temperature"}}"#,
            ErrorKind::BadRequest,
            "bad temperature",
        ),
        (
            503,
            r#"{"error":{"message":"model is loading"}}"#,
            ErrorKind::ModelLoading,
            "send the message again",
        ),
        (
            500,
            r#"{"error":{"message":"out of memory"}}"#,
            ErrorKind::Upstream,
            "out of memory",
        ),
        (
            429,
            r#"{"error":{"message":"slow down"}}"#,
            ErrorKind::Busy,
            "send the message again",
        ),
        (
            529,
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            ErrorKind::Busy,
            "overloaded",
        ),
    ] {
        let server = Server::start(move |_| json(status, body)).await;
        let e = chat(&client(&server, "llamacpp"), &ask("x"))
            .await
            .2
            .unwrap_err();
        assert_eq!(e.kind, want, "{status}");
        assert!(e.message.contains(says), "{}", e.message);
    }
}

#[tokio::test]
async fn an_address_nobody_answers() {
    let e = Client::new("http://127.0.0.1:1", "", "llamacpp")
        .detect(&never())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unreachable);
    assert!(e.message.contains("check it is running"));
}
