//! Replies captured from a Basalt 0.11.0 server running Qwen4-35B-A3B.

use super::*;

fn captured(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/basalt")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

async fn replying(protocol: &'static str, name: &'static str) -> (Reply, Vec<Event>) {
    let server = Server::start(move |_| event_stream(captured(name))).await;
    let (reply, events, end) = chat(&client(&server, protocol), &ask("hi")).await;
    end.unwrap();
    assert_eq!(reply.dropped, 0, "{name}");
    (reply, events)
}

fn called(reply: &Reply) -> (&str, &str) {
    let [call] = reply.tool_calls.as_slice() else {
        panic!("one call, got {}", reply.tool_calls.len());
    };
    (&call.function.name, &call.function.arguments)
}

#[tokio::test]
async fn props_and_the_model_list() {
    let server = Server::start(|seen| {
        let name = if seen.path() == "/props" {
            "props.json"
        } else {
            "v1-models.json"
        };
        json(200, captured(name))
    })
    .await;
    let c = client(&server, "basalt");
    let props = c.props(&never(), "qwen4").await.unwrap();
    assert_eq!(
        (props.model.as_str(), props.n_ctx, props.total_slots),
        ("qwen4", 32_768, 1)
    );
    // The engine ran without vision, so it offered no video.
    assert_eq!(
        props.features,
        Features {
            answer_now: true,
            documents: true,
            video: false,
        }
    );
    let [model] = c.models(&never()).await.unwrap().try_into().unwrap();
    assert_eq!(
        (model.id.as_str(), model.ctx_hint, model.modalities),
        ("qwen4", 32_768, vec!["text".to_owned()])
    );
    assert_eq!(model.efforts, None);
}

#[tokio::test]
async fn a_reply_with_thinking() {
    let (reply, events) = replying("basalt", "chat-reasoning-stream.txt").await;
    assert!(reply.reasoning.starts_with("The user is asking"));
    assert!(reply.content.starts_with("A prompt cache is"));
    assert_eq!(reply.finish_reason, "stop");
    let usage = reply.usage.unwrap();
    assert_eq!(
        (
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens
        ),
        (4866, 128, Some(4846))
    );
    assert!(events.iter().any(|e| matches!(e, Event::Reasoning(_))));
}

#[tokio::test]
async fn a_tool_call_over_each_protocol() {
    for (protocol, name, path) in [
        ("basalt", "chat-tool-stream.txt", r#"{"path":"big.txt"}"#),
        ("chat", "chat-tool-stream.txt", r#"{"path":"big.txt"}"#),
        (
            "responses",
            "responses-tool-stream.txt",
            r#"{"path":"notes.txt"}"#,
        ),
        (
            "anthropic",
            "anthropic-tool-stream.txt",
            r#"{"path":"notes.txt"}"#,
        ),
    ] {
        let (reply, _) = replying(protocol, name).await;
        assert_eq!(called(&reply), ("read", path), "{protocol}");
        assert_eq!(reply.finish_reason, "tool_calls", "{protocol}");
        assert!(
            reply.usage.unwrap().cached_tokens > Some(4000),
            "{protocol}"
        );
    }
}

/// The refusal carries no code, so it reads as a bad request with the server's words.
#[tokio::test]
async fn an_overflow_is_not_told_apart() {
    let server = Server::start(|_| json(400, captured("overflow.json"))).await;
    let error = chat(&client(&server, "basalt"), &ask("hi"))
        .await
        .2
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadRequest);
    assert!(
        error.message.contains("exceeds the context window"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn anthropic_is_told_no_output_limit() {
    let server = Server::start(|_| json(200, captured("anthropic-model.json"))).await;
    let req = ChatRequest {
        model: "qwen4".to_owned(),
        max_tokens: 0,
        ..ask("hi")
    };
    let error = chat(&client(&server, "anthropic"), &req)
        .await
        .2
        .unwrap_err();
    assert!(
        error.message.contains("has no output limit"),
        "{}",
        error.message
    );
}
