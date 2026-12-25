//! Sending the last message again, and rewinding what followed it.

use super::*;
use crate::error as err;
use config::Toolset;
use serde_json::json;

const PLAIN: &str = "stream_plain.txt";

fn last_user_seq(s: &Session) -> i64 {
    of_kind(s, "user").pop().expect("a user entry").seq
}

#[test]
fn resend_replaces_the_last_turn() {
    let h = Harness::new(&[PLAIN, PLAIN, PLAIN]);
    let s = h.session();
    h.turn(&s, "what is here");
    h.turn(&s, "and the tests");
    let dropped = entries(&s).pop().expect("an entry");

    let text = "and the tests, in one line";
    let seq = h
        .engine
        .resend(&s.id, last_user_seq(&s), Some(text))
        .expect("sent again");
    wait_idle(&s);
    h.settle();

    let all = entries(&s);
    assert_eq!(all.len(), 4);
    let last = &all[2];
    assert_eq!((last.kind.as_str(), last.content.as_str()), ("user", text));
    assert!(last.edited);
    assert!(
        last.seq == seq && last.seq > dropped.seq,
        "{seq} after {}",
        dropped.seq
    );
    assert_eq!(all[3].kind, "assistant");
    let body = h.replay.last_body();
    let joined: String = messages(&body).iter().map(|m| content(m) + "\n").collect();
    assert!(
        joined.contains(text) && !joined.contains("and the tests\n"),
        "{joined}"
    );
    assert_eq!(h.rec.of_type("resync").len(), 1);
}

#[test]
fn resend_without_text_is_a_retry() {
    let h = Harness::new(&[PLAIN, PLAIN]);
    let s = h.session();
    h.turn(&s, "what is here");
    h.engine
        .resend(&s.id, last_user_seq(&s), None)
        .expect("sent again");
    wait_idle(&s);
    let all = entries(&s);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].content, "what is here");
    assert!(!all[0].edited);
}

#[test]
fn resend_keeps_the_attachment() {
    let h = Harness::new(&[PLAIN, PLAIN]);
    let s = h.session();
    let path = format!("{}/file.txt", h.project);
    h.engine
        .send(&s.id, "read this", std::slice::from_ref(&path))
        .expect("sent");
    wait_idle(&s);
    let text = "read this properly";
    h.engine
        .resend(&s.id, last_user_seq(&s), Some(text))
        .expect("sent again");
    wait_idle(&s);
    let files = entries(&s)[0].attachments.clone();
    assert_eq!(files.len(), 1);
    assert!(
        files[0].path == path && files[0].content.contains("one"),
        "{files:?}"
    );
    let sent = content(&messages(&h.replay.last_body())[1]);
    assert!(sent.contains(text) && sent.contains("one\ntwo"), "{sent}");
}

#[test]
fn resend_renames_from_the_opening_message() {
    let h = Harness::new(&[PLAIN, PLAIN]);
    let s = h.session();
    h.turn(&s, "what is here");
    until("the written title", || {
        s.lock().doc.title == "Read the project layout"
    });
    let text = "what is in the internal folder";
    let gate = h.replay.hold("Alpha-12B");
    h.engine
        .resend(&s.id, last_user_seq(&s), Some(text))
        .expect("sent again");
    assert_eq!(s.lock().doc.title, text);
    gate.release();
    wait_idle(&s);
}

#[test]
fn resend_refuses_an_earlier_message() {
    let h = Harness::new(&[PLAIN, PLAIN]);
    let s = h.session();
    h.turn(&s, "what is here");
    let first = last_user_seq(&s);
    h.turn(&s, "and the tests");
    let got = h.engine.resend(&s.id, first, Some("changed my mind"));
    assert_eq!(got, Err(err::not_last()));
    assert_eq!(entries(&s).len(), 4);
}

#[test]
fn resend_refuses_while_the_turn_runs() {
    let h = Harness::new(&["stream_sleep.txt"]);
    h.allow("sleep");
    let s = h.session();
    h.send(&s, "sleep");
    wait_state(&s, TurnState::Executing);
    let got = h
        .engine
        .resend(&s.id, last_user_seq(&s), Some("never mind"));
    assert_eq!(got, Err(err::busy()));
    h.stop(&s);
    wait_idle(&s);
}

#[test]
fn resend_refuses_while_the_model_loads() {
    let h = Harness::new(&[PLAIN]);
    let s = h.session();
    h.turn(&s, "hello");
    let before = entries(&s).len();
    s.lock().state = TurnState::Loading;
    let got = h.engine.resend(&s.id, last_user_seq(&s), None);
    assert_eq!(got, Err(err::busy()));
    assert_eq!(entries(&s).len(), before);
    s.lock().state = TurnState::Idle;
}

#[test]
fn resend_refuses_an_empty_message() {
    let h = Harness::new(&[PLAIN]);
    let s = h.session();
    h.turn(&s, "what is here");
    let got = h.engine.resend(&s.id, last_user_seq(&s), Some("   "));
    assert_eq!(got, Err(err::empty_text()));
}

fn blank() -> Session {
    Session::new(store::Session {
        id: "sess_rewind".into(),
        toolset: Toolset::Full,
        ..store::Session::default()
    })
}

fn todos(id: &str, arguments: &str) -> Entry {
    Entry {
        tool_calls: vec![super::agent::call(id, "todo_write", arguments)],
        ..entry("assistant", "")
    }
}

fn answered(id: &str) -> Entry {
    Entry {
        tool_call_id: id.into(),
        tool_name: "todo_write".into(),
        ..entry("tool", "0 of 1 done")
    }
}

fn todo(content: &str) -> store::Todo {
    store::Todo {
        content: content.into(),
        status: "pending".into(),
    }
}

#[test]
fn a_rewind_restores_the_context_and_the_plan() {
    let s = blank();
    let mut inner = s.lock();
    inner.append(entry("user", "one"));
    let read = r#"{"todos":[{"content":"Read the routes","status":"in_progress"}]}"#;
    inner.append(todos("call_1", read));
    inner.append(answered("call_1"));
    let second = inner.append(entry("user", "two"));
    let second = inner.doc.entries[second].seq;
    for e in &mut inner.doc.entries.0 {
        e.in_context = false;
    }
    inner.doc.compactions = 1;
    inner.append(entry("compaction", "the story so far"));
    let add = r#"{"todos":[{"content":"Add the handler","status":"pending"}]}"#;
    inner.append(todos("call_2", add));
    inner.append(answered("call_2"));
    inner.doc.todos = vec![todo("Add the handler")];
    let mut done = entry("assistant", "done");
    done.usage = Some(
        serde_json::from_value(json!({
            "reported": true, "prompt": 900, "completion": 100, "tool_tokens": 15
        }))
        .expect("usage"),
    );
    inner.append(done);

    inner.rewind_to(3);

    assert_eq!(inner.doc.entries.len(), 3);
    assert!(inner.doc.entries.iter().all(|e| e.in_context));
    assert_eq!(inner.doc.compactions, 0);
    assert_eq!(inner.doc.todos.len(), 1);
    assert_eq!(inner.doc.todos[0].content, "Read the routes");
    assert!(inner.last_measured().is_none());
    assert_eq!(second, 4);
    let next = inner.append(entry("user", "two again"));
    assert!(inner.doc.entries[next].seq > 7, "a number was used twice");
}

#[test]
fn a_rewind_clears_a_plan_nothing_surviving_set() {
    let s = blank();
    let mut inner = s.lock();
    inner.append(entry("user", "one"));
    inner.append(todos(
        "call_1",
        r#"{"todos":[{"content":"Read","status":"pending"}]}"#,
    ));
    inner.append(answered("call_1"));
    inner.doc.todos = vec![todo("Read")];
    inner.rewind_to(0);
    assert!(inner.doc.entries.is_empty() && inner.doc.todos.is_empty());
}
