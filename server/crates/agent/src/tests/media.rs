//! Documents and video.

use super::features::{DOCS, VIDEO, basalt};
use super::replay::carries;
use super::*;

/// The parts of the newest user message of a request.
fn user_parts(body: &Value) -> Vec<Value> {
    let msgs = messages(body);
    let user = msgs
        .iter()
        .rfind(|m| m["role"] == "user")
        .expect("a user message");
    user["content"].as_array().cloned().unwrap_or_default()
}

fn written(h: &Harness, name: &str, data: &[u8]) -> String {
    let path = h.home.path(name);
    std::fs::write(&path, data).expect("a file");
    path
}

const PDF: &[u8] = b"%PDF-1.7\nbody";
const MP4: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0";

#[test]
fn a_document_goes_as_a_part() {
    let h = Harness::new(&["stream_plain.txt"]);
    basalt(&h, DOCS);
    let s = h.session();
    let pdf = written(&h, "paper.pdf", PDF);
    h.engine
        .send(&s.id, "what does it say", &[pdf])
        .expect("sent");
    wait_idle(&s);
    let parts = user_parts(&h.replay.body(0));
    assert_eq!(parts.len(), 2, "{parts:?}");
    assert_eq!(parts[1]["type"], "file");
    assert_eq!(parts[1]["file"]["filename"], "paper.pdf");
    let data = parts[1]["file"]["file_data"].as_str().unwrap_or_default();
    assert!(data.starts_with("data:application/pdf;base64,"));
    let held = entries(&s)[0].attachments.clone();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].kind, "document");
    assert!(!held[0].file.is_empty());
}

#[test]
fn llama_cpp_takes_no_documents() {
    let h = Harness::new(&[]);
    let key: Value = serde_json::from_str(VIDEO).expect("json");
    h.replay.set(|r| r.basalt = Some(key));
    let s = h.session();
    let pdf = written(&h, "paper.pdf", PDF);
    let refused = h.engine.send(&s.id, "read", &[pdf]).expect_err("refused");
    assert!(
        refused.message.contains("does not read documents"),
        "{refused}"
    );
}

#[test]
fn video_needs_the_video_feature() {
    let h = Harness::new(&["stream_plain.txt"]);
    basalt(&h, DOCS);
    let s = h.session();
    let clip = written(&h, "clip.mp4", MP4);
    let refused = h.engine.send(&s.id, "watch", &[clip]).expect_err("refused");
    assert!(refused.message.contains("does not read video"), "{refused}");

    let h = Harness::new(&["stream_plain.txt"]);
    basalt(&h, VIDEO);
    let s = h.session();
    let clip = written(&h, "clip.mp4", MP4);
    h.engine.send(&s.id, "watch", &[clip]).expect("sent");
    wait_idle(&s);
    let parts = user_parts(&h.replay.body(0));
    let url = parts.last().and_then(|p| p["video_url"]["url"].as_str());
    assert!(
        url.is_some_and(|u| u.starts_with("data:video/mp4;base64,")),
        "{parts:?}"
    );
}

#[test]
fn a_refused_document_is_not_sent_again() {
    let h = Harness::new(&["stream_plain.txt"]);
    basalt(&h, DOCS);
    let reason = "document paper.pdf: password-protected";
    h.replay.set(|r| r.refuse_files = reason.into());
    let s = h.session();
    let pdf = written(&h, "paper.pdf", PDF);
    h.engine.send(&s.id, "read", &[pdf]).expect("sent");
    wait_idle(&s);
    assert_eq!(entries(&s)[0].attachments[0].refused, reason);
    h.turn(&s, "then just say hi");
    let body = h.replay.last_body();
    assert!(!carries(&body, "file"));
    let first = content(&messages(&body)[1]);
    assert!(
        first.contains(&format!("paper.pdf was not sent: {reason}")),
        "{first}"
    );
}

#[test]
fn a_document_is_named_where_the_server_reads_none() {
    let s = Session::new(store::Session::default());
    let mut e = entry("user", "look");
    e.attachments = vec![store::Attachment {
        path: "/x/paper.pdf".into(),
        kind: "document".into(),
        mime: "application/pdf".into(),
        file: "file_aaaaaaaaaaaaaaaa".into(),
        ..store::Attachment::default()
    }];
    s.lock().append(e);
    let m = prompt(&s.lock(), &Agent::default())
        .pop()
        .expect("a message");
    assert!(m.parts.is_empty(), "{m:?}");
    assert!(
        m.content
            .contains("paper.pdf was not sent: the model server does not read documents"),
        "{}",
        m.content
    );
}
