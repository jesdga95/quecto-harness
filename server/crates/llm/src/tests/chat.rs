use super::*;
use crate::protocols::chat::build_body;

/// A server that speaks the OpenAI API and nothing else.
async fn openai_server() -> Server {
    Server::start(|r| match r.path() {
        "/v1/models" => json(200, fixture("openai-models.json")),
        "/v1/chat/completions" => event_stream(fixture("openai-stream.txt")),
        _ => Answer::new(404, "404 page not found\n"),
    })
    .await
}

#[tokio::test]
async fn detect_reads_the_one_model_listed() {
    let server = openai_server().await;
    let info = client(&server, "chat").detect(&never()).await.unwrap();
    assert_eq!(info.mode, ServerMode::List);
    assert_eq!((info.model.as_str(), info.n_ctx), ("Delta3.8-27B", 240_000));
}

#[tokio::test]
async fn detect_keeps_a_refused_token() {
    let server = Server::start(|_| Answer::new(401, r#"{"error":{"message":"no key"}}"#)).await;
    let refused = client(&server, "chat").detect(&never()).await;
    assert_eq!(kind(&refused), ErrorKind::Auth);
}

#[tokio::test]
async fn models_carry_their_window() {
    let server = openai_server().await;
    let models = client(&server, "chat").models(&never()).await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].status, ModelStatus::Loaded);
    assert_eq!(
        (models[0].ctx_hint, models[0].ctx_source.as_str()),
        (240_000, "models")
    );
}

#[tokio::test]
async fn prepare_reads_the_list() {
    let server = openai_server().await;
    let c = client(&server, "chat");
    let ready = c.prepare(&never(), "Delta3.8-27B").await.unwrap();
    assert_eq!(
        (ready.n_ctx, ready.source.as_str(), ready.caps.known),
        (240_000, "models", false)
    );
    let missing = c.prepare(&never(), "Nothing-7B").await;
    assert_eq!(kind(&missing), ErrorKind::NotFound);
    assert!(missing.unwrap_err().message.contains("pick another"));
}

#[test]
fn the_body_carries_no_llama_fields() {
    for (effort, want) in [
        ("auto", None),
        ("off", Some("none")),
        ("high", Some("high")),
        ("xhigh", Some("xhigh")),
    ] {
        let req = ChatRequest {
            effort: Effort::from(effort),
            preserve_reasoning: true,
            caps: Caps {
                known: true,
                reasoning_effort: true,
                preserve_reasoning: true,
                ..Caps::default()
            },
            ..ChatRequest::default()
        };
        let body = parsed(&build_body(&req).unwrap());
        for field in [
            "reasoning_format",
            "chat_template_kwargs",
            "reasoning_budget",
        ] {
            assert!(body.get(field).is_none(), "{field}");
        }
        assert_eq!(body.get("reasoning_effort").and_then(Value::as_str), want);
    }
}

#[tokio::test]
async fn a_captured_stream_is_decoded() {
    assert!(fixture("openai-stream.txt").starts_with(b"data: "));
    let server = openai_server().await;
    let req = ChatRequest {
        effort: Effort::Off,
        ..ask("List the files here")
    };
    let (reply, _, end) = chat(&client(&server, "chat"), &req).await;
    end.unwrap();
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.tool_calls[0].function.name, "bash");
    assert_eq!(reply.finish_reason, FINISH_TOOL_CALLS);
    assert_eq!(reply.usage.unwrap().total_tokens, 311);
    assert_eq!(parsed(&server.last().body)["reasoning_effort"], "none");
}

#[tokio::test]
async fn a_chat_client_never_reads_props() {
    let server = Server::start(|r| match r.path() {
        "/props" => json(200, fixture("props-router.json")),
        "/v1/models" => json(200, fixture("openai-models.json")),
        _ => Answer::new(404, ""),
    })
    .await;
    let c = client(&server, "chat");
    assert_eq!(c.detect(&never()).await.unwrap().mode, ServerMode::List);
    for _ in 0..3 {
        c.models(&never()).await.unwrap();
        c.prepare(&never(), "Delta3.8-27B").await.unwrap();
    }
    assert!(server.seen().iter().all(|r| r.path() != "/props"));
}

/// Each protocol recognises its own server's refusal of a prompt longer than
/// the window, and nothing else's.
#[tokio::test]
async fn overflow_is_recognised() {
    let (llama, openai) = (
        fixture("llamacpp-overflow.json"),
        fixture("openai-overflow.json"),
    );
    let other = br#"{"error":{"code":400,"message":"bad"}}"#.to_vec();
    for (protocol, body, want) in [
        ("llamacpp", &llama, ErrorKind::ContextOverflow),
        ("chat", &openai, ErrorKind::ContextOverflow),
        ("responses", &openai, ErrorKind::ContextOverflow),
        ("llamacpp", &openai, ErrorKind::BadRequest),
        ("chat", &llama, ErrorKind::BadRequest),
        ("llamacpp", &other, ErrorKind::BadRequest),
    ] {
        let body = body.clone();
        let server = Server::start(move |_| Answer::new(400, body.clone())).await;
        let end = chat(&client(&server, protocol), &ask("hi")).await.2;
        assert_eq!(kind(&end), want, "{protocol}");
    }
}

/// A server that closes a kept connection when the next request arrives on
/// it. The client sends the request again on a new one.
#[tokio::test]
async fn a_request_on_a_closed_connection_is_sent_again() {
    use gohttp::testing::read_request;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let dropped = Arc::new(AtomicUsize::new(0));
    let count = dropped.clone();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            let count = count.clone();
            tokio::spawn(async move {
                let mut conn = BufReader::new(conn);
                read_request(&mut conn).await.unwrap();
                let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                conn.write_all(reply.as_bytes()).await.unwrap();
                conn.flush().await.unwrap();
                if read_request(&mut conn).await.is_some() {
                    count.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    let c = Client::new(&url, "", "chat");
    for _ in 0..3 {
        let (reply, _, end) = chat(&c, &ask("x")).await;
        end.unwrap();
        assert_eq!(reply.content, "hi");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(dropped.load(Ordering::SeqCst) > 0, "nothing was sent again");
}
