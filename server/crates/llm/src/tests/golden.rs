use super::*;
use crate::protocols::{anthropic, chat as completions, llamacpp, responses};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;

gostd::go_struct! {
    pub struct BodyRow {
        pub case: i64 => "case",
        pub request: Asked => "request",
        pub llamacpp: String => "llamacpp",
        pub chat: String => "chat",
        pub responses: String => "responses",
        pub anthropic: String => "anthropic",
    }
    pub struct Asked {
        pub model: String => "model",
        pub messages: Vec<Said> => "messages",
        pub tools: Vec<Offered> => "tools",
        pub effort: String => "effort",
        pub preserve: bool => "preserve",
        pub temperature: Option<f64> => "temperature",
        pub top_p: Option<f64> => "top_p",
        pub seed: Option<i64> => "seed",
        pub top_k: Option<i64> => "top_k",
        pub repeat_penalty: Option<f64> => "repeat_penalty",
        pub known: bool => "known",
        pub reasons: bool => "reasons",
        pub preserves: bool => "preserves",
        pub max_tokens: i64 => "max_tokens",
    }
    pub struct Said {
        pub role: String => "role",
        pub content: String => "content",
        pub parts: Vec<Piece> => "parts",
        pub reasoning: String => "reasoning",
        pub calls: Vec<ToolCall> => "calls",
        pub call_id: String => "call_id",
        pub name: String => "name",
        pub replay: String => "replay",
    }
    pub struct Piece {
        pub kind: String => "kind",
        pub text: String => "text",
        pub name: String => "name",
        pub mime: String => "mime",
        pub data: String => "data",
        pub url: String => "url",
    }
    pub struct Offered {
        pub name: String => "name",
        pub description: String => "description",
        pub parameters: String => "parameters",
    }
    pub struct StreamRow {
        pub case: i64 => "case",
        pub protocol: String => "protocol",
        pub kind: String => "type",
        pub raw: String => "raw",
        pub result: String => "result",
        pub events: String => "events",
        pub error: String => "kind",
        pub message: String => "message",
        pub status: i64 => "status",
    }
    pub struct RefusalRow {
        pub case: i64 => "case",
        pub status: i64 => "status",
        pub body: String => "body",
        pub protocol: String => "protocol",
        pub model: String => "model",
        pub retry: String => "retry",
        pub kind: String => "kind",
        pub message: String => "message",
        pub reason: String => "reason",
        pub retry_after: i64 => "retry_after",
    }
}

fn table<T: gostd::Field + Default>(name: &str) -> Vec<T> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(name);
    gostd::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn optional(text: &str) -> gostd::Raw {
    if text.is_empty() {
        gostd::Raw::default()
    } else {
        raw(text)
    }
}

fn part(p: &Piece) -> Part {
    let data = STANDARD.decode(&p.data).unwrap();
    match p.kind.as_str() {
        "text" => Part::text(&p.text),
        "image" => Part::image(&p.mime, &data),
        "document" => Part::document(&p.name, &p.mime, &data),
        "video" => Part::video(&p.mime, &data),
        "image_at" => Part {
            kind: "image_url".to_owned(),
            image_url: Some(MediaUrl { url: p.url.clone() }),
            ..Part::default()
        },
        _ => Part {
            kind: "other".to_owned(),
            text: p.text.clone(),
            ..Part::default()
        },
    }
}

fn request(a: &Asked) -> ChatRequest {
    let messages = a.messages.iter().map(|m| Message {
        role: m.role.clone(),
        content: m.content.clone(),
        parts: m.parts.iter().map(part).collect(),
        reasoning_content: m.reasoning.clone(),
        tool_calls: m.calls.clone(),
        tool_call_id: m.call_id.clone(),
        name: m.name.clone(),
        replay: optional(&m.replay),
    });
    ChatRequest {
        model: a.model.clone(),
        messages: messages.collect(),
        tools: a
            .tools
            .iter()
            .map(|t| Tool::function(&t.name, &t.description, optional(&t.parameters)))
            .collect(),
        effort: Effort::from(a.effort.as_str()),
        preserve_reasoning: a.preserve,
        temperature: a.temperature,
        top_p: a.top_p,
        seed: a.seed,
        top_k: a.top_k,
        repeat_penalty: a.repeat_penalty,
        caps: Caps {
            known: a.known,
            reasoning_effort: a.reasons,
            preserve_reasoning: a.preserves,
            ..Caps::default()
        },
        max_tokens: a.max_tokens,
        ..ChatRequest::default()
    }
}

/// Fails with the first few rows that differ and how many there were.
fn none_differ(wrong: &[String], of: usize) {
    let shown = wrong.iter().take(4).cloned().collect::<Vec<_>>().join("\n");
    assert!(wrong.is_empty(), "{} of {of} differ:\n{shown}", wrong.len());
}

/// Both texts from a little before the first byte that differs.
fn parting(got: &[u8], want: &[u8]) -> String {
    let same = got.iter().zip(want).take_while(|(a, b)| a == b).count();
    let near =
        |b: &[u8]| gostd::lossy(&b[same.saturating_sub(60)..b.len().min(same + 120)]).into_owned();
    format!(" got {}\nwant {}", near(got), near(want))
}

#[test]
fn request_bodies_are_the_bytes_go_sends() {
    let rows: Vec<BodyRow> = table("bodies.json");
    assert_eq!(rows.len(), 574);
    let mut wrong = Vec::new();
    for row in &rows {
        let req = request(&row.request);
        let built = [
            (
                "llamacpp",
                llamacpp::build_body(&req).unwrap(),
                &row.llamacpp,
            ),
            ("chat", completions::build_body(&req).unwrap(), &row.chat),
            (
                "responses",
                responses::build_body(&req).unwrap(),
                &row.responses,
            ),
            ("anthropic", anthropic::build_body(&req, 77), &row.anthropic),
        ];
        for (name, got, want) in built {
            if got != want.as_bytes() {
                wrong.push(format!(
                    "{} {name}\n{}",
                    row.case,
                    parting(&got, want.as_bytes())
                ));
            }
        }
    }
    none_differ(&wrong, rows.len() * 4);
}

#[test]
fn a_number_json_cannot_hold_is_refused() {
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let req = ChatRequest {
            temperature: Some(v),
            ..ask("x")
        };
        assert!(llamacpp::build_body(&req).is_err());
        assert!(completions::build_body(&req).is_err());
        assert!(responses::build_body(&req).is_err());
    }
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct GoEvent<'a> {
    kind: i64,
    text: &'a str,
    index: i64,
    #[serde(rename = "ID")]
    id: &'a str,
    name: &'a str,
    arguments: &'a str,
    finish_reason: &'a str,
    usage: Option<&'a Usage>,
    timings: Option<GoTimings>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct GoTimings {
    prompt_n: i64,
    prompt_per_second: f64,
    predicted_n: i64,
    predicted_per_second: f64,
    cache_n: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct GoResult<'a> {
    content: &'a str,
    reasoning: &'a str,
    tool_calls: Option<&'a [ToolCall]>,
    finish_reason: &'a str,
    usage: Option<&'a Usage>,
    timings: Option<GoTimings>,
    chunks: usize,
    dropped: usize,
    replay: &'a gostd::Raw,
}

fn go_timings(t: &Timings) -> GoTimings {
    GoTimings {
        prompt_n: t.prompt_n,
        prompt_per_second: t.prompt_per_second,
        predicted_n: t.predicted_n,
        predicted_per_second: t.predicted_per_second,
        cache_n: t.cache_n,
    }
}

/// The events as Go writes them.
fn go_events(events: &[Event]) -> String {
    let rows = events.iter().map(|e| {
        let mut out = GoEvent {
            kind: 0,
            text: "",
            index: 0,
            id: "",
            name: "",
            arguments: "",
            finish_reason: "",
            usage: None,
            timings: None,
        };
        match e {
            Event::Content(t) => out.text = t,
            Event::Reasoning(t) => (out.kind, out.text) = (1, t),
            Event::ToolCall {
                index,
                id,
                name,
                arguments,
            } => {
                (out.kind, out.index, out.id, out.name, out.arguments) =
                    (2, *index, id, name, arguments)
            }
            Event::Finish(r) => (out.kind, out.finish_reason) = (3, r),
            Event::Usage(u) => (out.kind, out.usage) = (4, Some(u)),
            Event::Timings(t) => (out.kind, out.timings) = (5, Some(go_timings(t))),
        }
        out
    });
    gojson::to_string(&rows.collect::<Vec<_>>()).unwrap()
}

/// The reply as Go writes it.
fn go_result(r: &Reply) -> String {
    let out = GoResult {
        content: &r.content,
        reasoning: &r.reasoning,
        tool_calls: (!r.tool_calls.is_empty()).then_some(&r.tool_calls),
        finish_reason: &r.finish_reason,
        usage: r.usage.as_ref(),
        timings: r.timings.as_ref().map(go_timings),
        chunks: r.chunks,
        dropped: r.dropped,
        replay: &r.replay,
    };
    gojson::to_string(&out).unwrap()
}

#[tokio::test]
async fn streams_decode_as_go_decodes_them() {
    let rows: Vec<StreamRow> = table("streams.json");
    assert_eq!(rows.len(), 765);
    let mut wrong = Vec::new();
    for row in &rows {
        let bytes = STANDARD.decode(&row.raw).unwrap();
        let (sent, kind) = (bytes.clone(), row.kind.clone());
        let server =
            Server::start(move |_| Answer::new(200, sent.clone()).header("Content-Type", &kind))
                .await;
        let req = ChatRequest {
            max_tokens: 1,
            messages: Vec::new(),
            ..ask("")
        };
        let (reply, events, end) = chat(&client(&server, &row.protocol), &req).await;
        let e = end.err().unwrap_or_default();
        let got = (
            go_result(&reply),
            go_events(&events),
            e.kind.as_str().to_owned(),
            e.message,
            e.status,
        );
        let want = (
            row.result.clone(),
            row.events.clone(),
            row.error.clone(),
            row.message.clone(),
            row.status,
        );
        if got != want {
            wrong.push(format!(
                "{} {}\n{}\n got {got:?}\nwant {want:?}",
                row.case,
                row.protocol,
                String::from_utf8_lossy(&bytes)
            ));
        }
    }
    none_differ(&wrong, rows.len());
}

#[tokio::test]
async fn refusals_read_as_go_words_them() {
    let rows: Vec<RefusalRow> = table("refusals.json");
    assert_eq!(rows.len(), 265);
    let mut wrong = Vec::new();
    for row in &rows {
        let body = STANDARD.decode(&row.body).unwrap();
        let (status, retry) = (row.status, row.retry.clone());
        let server = Server::start(move |_| {
            let answer = Answer::new(u16::try_from(status).unwrap(), body.clone());
            if retry.is_empty() {
                answer
            } else {
                answer.header("Retry-After", &retry)
            }
        })
        .await;
        let req = ChatRequest {
            model: row.model.clone(),
            max_tokens: 1,
            ..ChatRequest::default()
        };
        let e = chat(&client(&server, &row.protocol), &req)
            .await
            .2
            .err()
            .unwrap();
        let got = (
            e.kind.as_str().to_owned(),
            e.message.replace(&server.url, "BASE"),
            e.reason(),
            i64::try_from(e.retry_after.as_secs()).unwrap(),
            e.status,
        );
        let want = (
            row.kind.clone(),
            row.message.clone(),
            row.reason.clone(),
            row.retry_after,
            row.status,
        );
        if got != want {
            wrong.push(format!(
                "{} {}\n got {got:?}\nwant {want:?}",
                row.case, row.protocol
            ));
        }
    }
    none_differ(&wrong, rows.len());
}

/// The conformance table names every field, so it is compared as JSON values.
#[tokio::test]
async fn the_stream_table_holds() {
    let rows = parsed(&std::fs::read(repo("conformance/tables/stream_decoding.json")).unwrap());
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 76);
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let protocol = row["protocol"].as_str().unwrap();
        let mut sent = row["stream"].as_str().unwrap().to_owned();
        if name == "oversize_frame" {
            sent = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{\"content\":\"after\"}},\"finish_reason\":\"stop\"}}]}}\n\n",
                "a".repeat(1 << 20)
            );
        }
        let server = Server::start(move |_| event_stream(sent.clone())).await;
        let (reply, events, end) = chat(&client(&server, protocol), &ask("")).await;
        assert_eq!(
            parsed(go_result(&reply).as_bytes()),
            row["result"],
            "{protocol} {name}"
        );
        assert_eq!(
            parsed(go_events(&events).as_bytes()),
            row["events"],
            "{protocol} {name}"
        );
        let (kind, message) = end.err().map_or((Value::Null, Value::Null), |e| {
            (e.kind.as_str().into(), e.message.into())
        });
        assert_eq!(
            (&kind, &message),
            (&row["error"]["kind"], &row["error"]["message"]),
            "{protocol} {name}"
        );
    }
}

gostd::go_struct! {
    pub struct Recorded {
        pub model: String => "model",
        pub messages: Vec<RecordedMessage> => "messages",
        pub tools: Vec<RecordedTool> => "tools",
        pub reasoning_effort: String => "reasoning_effort",
        pub reasoning_format: String => "reasoning_format",
        pub reasoning_budget: Option<i64> => "reasoning_budget",
        pub chat_template_kwargs: RecordedKwargs => "chat_template_kwargs",
        pub temperature: Option<f64> => "temperature",
        pub top_p: Option<f64> => "top_p",
        pub seed: Option<i64> => "seed",
        pub top_k: Option<i64> => "top_k",
        pub repeat_penalty: Option<f64> => "repeat_penalty",
        pub max_tokens: i64 => "max_tokens",
    }
    pub struct RecordedKwargs {
        pub enable_thinking: Option<bool> => "enable_thinking",
        pub preserve_reasoning: Option<bool> => "preserve_reasoning",
    }
    pub struct RecordedMessage {
        pub role: String => "role",
        pub content: gostd::Raw => "content",
        pub reasoning_content: String => "reasoning_content",
        pub tool_calls: Vec<ToolCall> => "tool_calls",
        pub tool_call_id: String => "tool_call_id",
        pub name: String => "name",
    }
    pub struct RecordedPart {
        pub kind: String => "type",
        pub text: String => "text",
        pub image_url: Option<RecordedUrl> => "image_url",
        pub video_url: Option<RecordedUrl> => "video_url",
        pub file: Option<RecordedFile> => "file",
    }
    pub struct RecordedUrl {
        pub url: String => "url",
    }
    pub struct RecordedFile {
        pub filename: String => "filename",
        pub file_data: String => "file_data",
    }
    pub struct RecordedTool {
        pub function: RecordedFunction => "function",
    }
    pub struct RecordedFunction {
        pub name: String => "name",
        pub description: String => "description",
        pub parameters: gostd::Raw => "parameters",
    }
}

fn recorded_message(m: RecordedMessage) -> Message {
    let mut out = Message {
        role: m.role,
        reasoning_content: m.reasoning_content,
        tool_calls: m.tool_calls,
        tool_call_id: m.tool_call_id,
        name: m.name,
        ..Message::default()
    };
    let content = m.content.get();
    if content.starts_with('[') {
        let parts: Vec<RecordedPart> = gostd::from_str(content).unwrap();
        out.parts = parts
            .into_iter()
            .map(|p| Part {
                kind: p.kind,
                text: p.text,
                image_url: p.image_url.map(|u| MediaUrl { url: u.url }),
                video_url: p.video_url.map(|u| MediaUrl { url: u.url }),
                file: p.file.map(|f| FileData {
                    filename: f.filename,
                    file_data: f.file_data,
                }),
            })
            .collect();
    } else if !content.is_empty() {
        out.content = gostd::from_str(content).unwrap();
    }
    out
}

/// Every chat request the Go server was recorded sending, read back into a
/// request and rendered again. A long body recorded only by its hash is left out.
#[test]
fn recorded_chat_requests_render_the_same() {
    let mut count = 0;
    let mut wrong = Vec::new();
    for file in std::fs::read_dir(repo("conformance/golden/darwin")).unwrap() {
        let file = file.unwrap().path();
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        let mut lines = text.split('\n');
        while let Some(line) = lines.next() {
            if !line.starts_with("POST /v1/chat/completions ") {
                continue;
            }
            let body = lines.next().unwrap();
            if body.ends_with(')') && body.contains(" bytes, sha256 ") {
                continue;
            }
            // An angle bracket is escaped in JSON, so a bare one is a placeholder's.
            let body = &body.replace('<', "\\u003c").replace('>', "\\u003e");
            // Go escapes U+FFFD where it stands for a byte that was not UTF-8. A
            // String holds no such byte, so here it is always the character.
            let body = &body.replace("\\ufffd", "\u{FFFD}");
            let r: Recorded =
                gostd::from_str(body).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let llama = !r.reasoning_format.is_empty();
            let known = r.reasoning_budget.is_none();
            let effort = match (r.reasoning_effort.as_str(), r.reasoning_budget) {
                ("none", _) => "off",
                ("", None) => "auto",
                ("", Some(0)) => "off",
                ("", Some(2048)) => "low",
                ("", Some(8192)) => "medium",
                ("", Some(_)) => "high",
                (level, _) => level,
            };
            let req = ChatRequest {
                model: r.model,
                messages: r.messages.into_iter().map(recorded_message).collect(),
                tools: r
                    .tools
                    .into_iter()
                    .map(|t| {
                        Tool::function(
                            t.function.name,
                            t.function.description,
                            t.function.parameters,
                        )
                    })
                    .collect(),
                effort: Effort::from(effort),
                preserve_reasoning: r.chat_template_kwargs.preserve_reasoning == Some(true),
                temperature: r.temperature,
                top_p: r.top_p,
                seed: r.seed,
                top_k: r.top_k,
                repeat_penalty: r.repeat_penalty,
                caps: Caps {
                    known: true,
                    reasoning_effort: known,
                    preserve_reasoning: r.chat_template_kwargs.preserve_reasoning.is_some(),
                    ..Caps::default()
                },
                max_tokens: r.max_tokens,
                ..ChatRequest::default()
            };
            let got = if llama {
                llamacpp::build_body(&req)
            } else {
                completions::build_body(&req)
            }
            .unwrap();
            count += 1;
            if got != body.as_bytes() {
                wrong.push(format!(
                    "{}\n{}",
                    file.display(),
                    parting(&got, body.as_bytes())
                ));
            }
        }
    }
    assert!(count > 600, "only {count} requests were found");
    none_differ(&wrong, count);
}

/// The method, address and headers of each kind of request, as recorded.
#[tokio::test]
async fn request_lines_are_the_ones_recorded() {
    let recorded = |file: &str| {
        let text = std::fs::read(repo("conformance/golden/darwin").join(file)).unwrap();
        String::from_utf8_lossy(&text).into_owned()
    };
    for (protocol, probe) in [
        ("llamacpp", "llamacpp_router.txt"),
        ("basalt", ""),
        ("chat", ""),
        ("responses", ""),
        ("anthropic", "anthropic_model_pages.txt"),
    ] {
        let server = Server::start(|r| match r.path() {
            "/v1/models" if r.query("after_id").is_empty() => json(
                200,
                r#"{"data":[{"id":"claude-opus-5"}],"has_more":true,"last_id":"claude-opus-5"}"#,
            ),
            "/v1/models" | "/props" => json(200, r#"{"data":[]}"#),
            _ => json(500, "{}"),
        })
        .await;
        let c = Client::new(&format!("{}/", server.url), "sk-fake", protocol);
        let _ = c.models(&never()).await;
        let _ = c.detect(&never()).await;
        let _ = c.props(&never(), "Alpha-12B").await;
        let req = ChatRequest {
            session: "<sess:1>".to_owned(),
            request_id: "<req>".to_owned(),
            ..ask("hi")
        };
        let _ = chat(&c, &req).await;
        let mut text = recorded(&format!("{protocol}_turn.txt"));
        if !probe.is_empty() {
            text += &recorded(probe);
        }
        let known: Vec<String> = text
            .lines()
            .filter(|l| l.starts_with("GET ") || l.starts_with("POST "))
            .map(plain)
            .collect();
        for seen in server.seen() {
            let line = plain(&seen.line().replace("Alpha-12B", "test-model"));
            assert!(
                known
                    .iter()
                    .any(|k| k.replace("Alpha-12B", "test-model") == line),
                "{protocol}: {line}\nnone of {known:#?}"
            );
        }
    }
}

/// A recorded line with the ids of one run taken out.
fn plain(line: &str) -> String {
    let mut out = Vec::new();
    for item in line.trim_end_matches(']').split("; ") {
        match item.split_once(": ") {
            Some((name, _)) if name.starts_with("X-Client") || name.starts_with("X-Session") => {
                out.push(name.to_owned())
            }
            _ => out.push(item.to_owned()),
        }
    }
    out.join("; ")
}
