//! What a Basalt server is sent beyond the wire format.

use super::*;

pub(super) const DOCS: &str =
    r#"{"version":"0.3.3","capabilities":["answer_now","logprobs","documents"]}"#;
pub(super) const VIDEO: &str =
    r#"{"version":"0.3.3","capabilities":["answer_now","logprobs","documents","video"]}"#;

fn carries_key(h: &Harness, key: &str) {
    let key: Value = serde_json::from_str(key).expect("a capability list");
    h.replay.set(|r| r.basalt = Some(key));
}

/// Puts the harness's agent on the Basalt protocol, with /props carrying the
/// key.
pub(super) fn basalt(h: &Harness, key: &str) {
    carries_key(h, key);
    h.set_agent(|a| a.protocol = "basalt".into());
}

fn header(h: &Harness, name: &str) -> String {
    locked(&h.replay.state).raw[0].header(name).to_owned()
}

#[test]
fn basalt_is_sent_the_session_and_request() {
    let h = Harness::new(&["stream_plain.txt"]);
    basalt(&h, DOCS);
    let s = h.session();
    h.turn(&s, "hello");
    assert_eq!(header(&h, "X-Session-Id"), s.id);
    assert!(header(&h, "X-Client-Request-Id").starts_with("qh-"));
}

#[test]
fn llama_cpp_is_sent_no_headers() {
    let h = Harness::new(&["stream_plain.txt"]);
    carries_key(&h, VIDEO);
    let s = h.session();
    h.turn(&s, "hello");
    assert_eq!(header(&h, "X-Session-Id"), "");
    assert_eq!(header(&h, "X-Client-Request-Id"), "");
}

#[test]
fn answer_now_names_the_request_under_way() {
    let h = Harness::new(&["stream_thinking_hold.txt"]);
    basalt(&h, DOCS);
    let s = h.session();
    h.send(&s, "think");
    until("the hold", || h.replay.paused() > 0);
    until("an answer_now event", || {
        !h.rec.of_type("answer_now").is_empty()
    });
    let cancel = CancellationToken::new();
    let ask = || h.rt.block_on(h.engine.answer_now(&cancel, &s.id));
    assert_eq!(ask(), Ok(true));
    let sent = header(&h, "X-Client-Request-Id");
    assert_eq!(locked(&h.replay.state).answered, [sent]);
    h.stop(&s);
    wait_idle(&s);
    assert_eq!(ask(), Ok(false));
    assert_eq!(locked(&h.replay.state).answered.len(), 1);
}
