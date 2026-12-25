use super::*;
use crate::protocols::responses::{build_body, content};

/// A call is announced under an item id and summarised under a call id, and
/// its result goes back under the second.
#[tokio::test]
async fn one_call_is_gathered_under_two_ids() {
    let (reply, events, end) = frames(
        "responses",
        &[
            r#"data: {"type":"response.output_item.added","item_id":"fc_1","item":{"id":"fc_1","type":"function_call","call_id":"call_abc","name":"read"}}"#,
            r#"data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","delta":"{\"path\":"}"#,
            r#"data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","delta":"\"/etc/hosts\"}"}"#,
            r#"data: {"type":"response.output_item.done","item_id":"fc_1","item":{"id":"fc_1","type":"function_call","call_id":"call_abc","name":"read","arguments":"{\"path\":\"/etc/hosts\"}"}}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_abc","name":"read","arguments":"{\"path\":\"/etc/hosts\"}"}],"usage":{"input_tokens":60,"input_tokens_details":{"cached_tokens":48},"output_tokens":21,"output_tokens_details":{"reasoning_tokens":0},"total_tokens":81}}}"#,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!(
        reply.tool_calls,
        [ToolCall::function(
            "call_abc",
            "read",
            r#"{"path":"/etc/hosts"}"#
        )]
    );
    assert_eq!(reply.finish_reason, FINISH_TOOL_CALLS);
    let usage = reply.usage.unwrap();
    assert_eq!(
        (
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens
        ),
        (60, 21, Some(48))
    );
    assert!(matches!(events[0], Event::ToolCall { .. }));
}

#[tokio::test]
async fn a_call_is_taken_from_the_summary_alone() {
    let (reply, _, end) = frames(
        "responses",
        &[r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_z","name":"list_dir","arguments":"{}"}]}}"#],
    )
    .await;
    end.unwrap();
    assert_eq!(
        reply.tool_calls,
        [ToolCall::function("call_z", "list_dir", "{}")]
    );
}

#[tokio::test]
async fn text_and_thinking_are_streamed() {
    let (reply, events, end) = frames(
        "responses",
        &[
            r#"data: {"type":"response.reasoning_summary_text.delta","delta":"Weighing "}"#,
            r#"data: {"type":"response.reasoning_summary_text.delta","delta":"the two."}"#,
            r#"data: {"type":"response.output_text.delta","delta":"Hel"}"#,
            r#"data: {"type":"response.output_text.delta","delta":"lo"}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":5,"output_tokens":2,"total_tokens":7}}}"#,
        ],
    )
    .await;
    end.unwrap();
    assert_eq!(
        (reply.content.as_str(), reply.reasoning.as_str()),
        ("Hello", "Weighing the two.")
    );
    assert_eq!(reply.finish_reason, FINISH_STOP);
    let count = |f: fn(&Event) -> bool| events.iter().filter(|e| f(e)).count();
    assert_eq!(count(|e| matches!(e, Event::Reasoning(_))), 2);
    assert_eq!(count(|e| matches!(e, Event::Content(_))), 2);
}

#[tokio::test]
async fn running_out_of_room_is_the_limit() {
    let (reply, _, end) = frames(
        "responses",
        &[
            r#"data: {"type":"response.output_text.delta","delta":"half"}"#,
            r#"data: {"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"}}}"#,
        ],
    )
    .await;
    end.unwrap();
    assert!(cut_off(&reply.finish_reason));
}

#[tokio::test]
async fn a_failed_turn_is_reported() {
    let (_, _, end) = frames(
        "responses",
        &[r#"data: {"type":"response.failed","response":{"status":"failed","error":{"code":"server_error","message":"the model gave out"}}}"#],
    )
    .await;
    assert_eq!(kind(&end), ErrorKind::Upstream);
    assert!(end.unwrap_err().message.contains("the model gave out"));
}

fn body(req: &ChatRequest) -> Value {
    parsed(&build_body(req).unwrap())
}

/// The system prompt is a field of its own, and the two halves of a tool
/// exchange are items.
#[test]
fn the_input_is_flattened() {
    let mut said = Message::new("assistant", "On it.");
    said.tool_calls = vec![ToolCall::function("call_1", "read", r#"{"path":"/x"}"#)];
    let mut result = Message::new("tool", "the bytes");
    "call_1".clone_into(&mut result.tool_call_id);
    let got = body(&ChatRequest {
        messages: vec![
            Message::new("system", "Be terse."),
            Message::new("user", "Read it."),
            said,
            result,
        ],
        ..ChatRequest::default()
    });
    assert_eq!(
        (&got["instructions"], &got["store"]),
        (&"Be terse.".into(), &false.into())
    );
    let items = got["input"].as_array().unwrap();
    let kinds: Vec<&str> = items
        .iter()
        .map(|i| i["type"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(kinds, ["", "", "function_call", "function_call_output"]);
    assert_eq!(
        (&items[2]["call_id"], &items[2]["name"]),
        (&"call_1".into(), &"read".into())
    );
    assert_eq!(
        (&items[3]["call_id"], &items[3]["output"]),
        (&"call_1".into(), &"the bytes".into())
    );
}

/// Asking for thinking also asks for its summary, the only readable form.
#[test]
fn effort_asks_for_a_summary() {
    for (effort, want, summary) in [
        ("auto", None, false),
        ("off", Some("none"), false),
        ("low", Some("low"), true),
        ("high", Some("high"), true),
        ("xhigh", Some("xhigh"), true),
    ] {
        let got = body(&ChatRequest {
            effort: Effort::from(effort),
            ..ChatRequest::default()
        });
        assert_eq!(got["reasoning"]["effort"].as_str(), want, "{effort}");
        assert_eq!(got.get("reasoning").is_some(), want.is_some());
        assert_eq!(
            got["reasoning"].get("summary").is_some(),
            summary,
            "{effort}"
        );
    }
}

#[test]
fn tools_and_the_cap_are_flat() {
    let got = body(&ChatRequest {
        max_tokens: 512,
        tools: vec![read_tool()],
        ..ChatRequest::default()
    });
    assert_eq!(got["max_output_tokens"], 512);
    assert!(got.get("max_tokens").is_none());
    let tools = got["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(
        (&tools[0]["name"], &tools[0]["type"]),
        (&"read".into(), &"function".into())
    );
    assert!(tools[0].get("function").is_none());
}

fn picture(role: &str) -> Message {
    Message {
        role: role.to_owned(),
        parts: vec![Part::text("look"), Part::image("image/png", &[1, 2, 3])],
        tool_call_id: "c1".to_owned(),
        ..Message::default()
    }
}

#[test]
fn image_parts_are_renamed() {
    let got = body(&ChatRequest {
        messages: vec![picture("user"), picture("tool")],
        ..ChatRequest::default()
    });
    let parts = got["input"][0]["content"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(
        (&parts[0]["type"], &parts[1]["type"]),
        (&"input_text".into(), &"input_image".into())
    );
    assert!(
        parts[1]["image_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );

    let result = &got["input"][1];
    assert_eq!(result["type"], "function_call_output");
    assert_eq!(result["output"].as_array().unwrap().len(), 2);
    assert_eq!(result["output"][1]["type"], "input_image");
}

#[test]
fn documents_and_videos_have_their_own_shapes() {
    let doc = Part::document("a.pdf", "application/pdf", b"%PDF-1");
    let vid = Part::video("video/mp4", b"v");
    let mut m = Message::new("user", "");
    m.parts = vec![Part::text("x"), doc.clone(), vid.clone()];
    assert_eq!(
        gojson::to_string(&m).unwrap(),
        concat!(
            r#"{"role":"user","content":[{"type":"text","text":"x"},"#,
            r#"{"type":"file","file":{"filename":"a.pdf","file_data":"data:application/pdf;base64,JVBERi0x"}},"#,
            r#"{"type":"video_url","video_url":{"url":"data:video/mp4;base64,dg=="}}]}"#
        )
    );
    m.parts = vec![doc, vid];
    assert_eq!(
        String::from_utf8(content(&m)).unwrap(),
        concat!(
            r#"[{"file_data":"data:application/pdf;base64,JVBERi0x","filename":"a.pdf","type":"input_file"},"#,
            r#"{"type":"input_video","video_url":"data:video/mp4;base64,dg=="}]"#
        )
    );
}
