use super::*;

async fn props_server(name: &'static str) -> Server {
    Server::start(move |_| json(200, fixture(name))).await
}

#[tokio::test]
async fn features_are_read_from_props() {
    let server = props_server("props-basalt.json").await;
    let c = client(&server, "basalt");
    let info = c.detect(&never()).await.unwrap();
    assert_eq!(
        (info.mode, info.model.as_str(), info.n_ctx),
        (ServerMode::Single, "Qwen 3.8 FN", 262_144)
    );
    let want = Features {
        answer_now: true,
        documents: true,
        video: true,
    };
    let props = c.props(&never(), "Qwen 3.8 FN").await.unwrap();
    assert_eq!(
        (props.features, props.caps.known, props.total_slots),
        (want, true, 4)
    );
    let ready = c.prepare(&never(), "Qwen 3.8 FN").await.unwrap();
    assert_eq!((ready.features, ready.n_ctx), (want, 262_144));
}

/// The capabilities hold lists beside the flags.
#[tokio::test]
async fn capabilities_that_are_not_flags_are_passed_over() {
    let server = props_server("props-basalt-efforts.json").await;
    let c = client(&server, "basalt");
    let info = c.detect(&never()).await.unwrap();
    assert_eq!((info.model.as_str(), info.n_ctx), ("Hy4.1 Flash", 131_072));
    let caps = c.props(&never(), "Hy4.1 Flash").await.unwrap().caps;
    assert!(caps.known && caps.tool_calls && caps.reasoning_effort);
}

#[tokio::test]
async fn a_model_without_video_says_so() {
    let server = props_server("props-basalt-novideo.json").await;
    let props = client(&server, "basalt")
        .props(&never(), "DeepSeek V4.1 Flash")
        .await
        .unwrap();
    let want = Features {
        answer_now: true,
        documents: true,
        video: false,
    };
    assert_eq!(props.features, want);
}

#[tokio::test]
async fn llamacpp_finds_no_features() {
    let server = props_server("props-basalt.json").await;
    let c = client(&server, "llamacpp");
    let props = c.props(&never(), "Qwen 3.8 FN").await.unwrap();
    assert_eq!(
        (props.features, props.model.as_str()),
        (Features::default(), "Qwen 3.8 FN")
    );
    assert!(!c.answer_now(&never(), "qh-1").await.unwrap());
}

#[tokio::test]
async fn only_basalt_is_sent_the_session_and_request() {
    let server = Server::start(|_| {
        event_stream("data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\",\"index\":0}]}\n\ndata: [DONE]\n\n")
    })
    .await;
    let req = ChatRequest {
        session: "sess_1".to_owned(),
        request_id: "qh-abc".to_owned(),
        ..ask("hi")
    };
    for protocol in ["llamacpp", "basalt"] {
        chat(&client(&server, protocol), &req).await.2.unwrap();
    }
    let [llama, basalt] = server.seen().try_into().unwrap();
    assert_eq!(
        (
            llama.header("x-session-id"),
            llama.header("x-client-request-id")
        ),
        ("", "")
    );
    assert_eq!(
        (
            basalt.header("x-session-id"),
            basalt.header("x-client-request-id")
        ),
        ("sess_1", "qh-abc")
    );
    assert_eq!(llama.text(), basalt.text());
}

#[tokio::test]
async fn answer_now_reads_what_the_server_says() {
    for (status, body, took, fails) in [
        (
            200,
            r#"{"object":"answer_now","request_id":"qh-1","state":"thinking"}"#,
            true,
            false,
        ),
        (
            409,
            r#"{"error":{"code":"not_thinking","state":"answering","message":"request qh-1 is already answering"}}"#,
            false,
            false,
        ),
        (
            404,
            r#"{"error":{"code":"unknown_request","message":"no running or recent request qh-1"}}"#,
            false,
            false,
        ),
        (
            400,
            r#"{"error":{"code":"no_target","message":"name the request"}}"#,
            false,
            false,
        ),
        (500, r#"{"error":{"message":"boom"}}"#, false, true),
    ] {
        let server = Server::start(move |_| Answer::new(status, body)).await;
        let got = Client::new(&server.url, "key", "basalt")
            .answer_now(&never(), "qh-1")
            .await;
        assert_eq!(
            (got.is_err(), got.unwrap_or(false)),
            (fails, took),
            "{status}"
        );
        let sent = server.last();
        assert_eq!(
            (sent.path(), sent.header("authorization")),
            ("/v1/answer_now", "Bearer key")
        );
        assert_eq!(parsed(&sent.body)["request_id"], "qh-1");
    }
}

/// Basalt adds logprobs to the chunks of every API. They are not read.
#[tokio::test]
async fn logprobs_are_ignored() {
    let (reply, _, end) = frames(
        "basalt",
        &[
            r#"data: {"id":"chatcmpl-1","choices":[{"index":0,"delta":{"reasoning_content":"hm"},"logprobs":{"content":null,"reasoning_content":[{"token":"hm","logprob":-0.1,"top_logprobs":[]}]}}]}"#,
            r#"data: {"id":"chatcmpl-1","choices":[{"index":0,"delta":{"content":"ok"},"logprobs":{"content":[{"token":"ok","logprob":-0.01,"bytes":[111,107],"top_logprobs":[{"token":"ok","logprob":-0.01}]}],"tool_calls":[]},"finish_reason":"stop"}]}"#,
            "data: [DONE]",
        ],
    )
    .await;
    end.unwrap();
    assert_eq!(
        (
            reply.content.as_str(),
            reply.reasoning.as_str(),
            reply.dropped
        ),
        ("ok", "hm", 0)
    );
}
