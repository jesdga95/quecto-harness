//! Messages typed while a turn runs.

use super::agent::one_pixel_png;
use super::*;
use crate::Sent;
use crate::error as err;
use crate::session::Steer;
use serde_json::json;
use store::Attachment;

const PLAIN: &str = "stream_plain.txt";

/// Sends a message while the model is answering.
fn queue(h: &Harness, s: &Session, text: &str, files: &[String]) -> Sent {
    wait_state(s, TurnState::Streaming);
    let sent = h.engine.send(&s.id, text, files).expect("sent");
    assert!(sent.queued, "{text} started a turn of its own");
    sent
}

fn slowed(fixtures: &[&str], millis: u64) -> (Harness, Arc<Session>) {
    let h = Harness::new(fixtures);
    h.replay.set(|r| r.delay = Duration::from_millis(millis));
    let s = h.session();
    (h, s)
}

fn kinds(s: &Session) -> String {
    let all: Vec<String> = entries(s).into_iter().map(|e| e.kind).collect();
    all.join(",")
}

fn file(h: &Harness) -> String {
    format!("{}/file.txt", h.project)
}

fn wait_entry(s: &Session, text: &str) {
    until(text, || entries(s).iter().any(|e| e.content == text));
}

#[test]
fn a_steer_becomes_the_next_turn() {
    let (h, s) = slowed(&[PLAIN, PLAIN], 20);
    h.send(&s, "what is here");
    queue(&h, &s, "and the tests", &[]);
    wait_idle(&s);
    assert_eq!(kinds(&s), "user,assistant,user,assistant");
    let third = entries(&s)[2].clone();
    assert!(third.content == "and the tests" && third.in_context);
    assert_eq!(h.replay.count(), 2);
    assert!(h.engine.steers(&s.id).is_empty());
}

#[test]
fn a_steer_waits_for_the_tool_batch() {
    let (h, s) = slowed(&["stream_two_tools.txt", PLAIN], 20);
    h.configure(|c| c.mode = config::Mode::Full);
    h.send(&s, "list");
    queue(&h, &s, "read the readme instead", &[]);
    wait_idle(&s);
    assert_eq!(kinds(&s), "user,assistant,tool,tool,user,assistant");
    assert!(
        !of_kind(&s, "tool")
            .iter()
            .any(|e| e.content.starts_with("not run"))
    );
    let sent = messages(&h.replay.body(1));
    let count = |role: &str| sent.iter().filter(|m| m["role"] == role).count();
    assert_eq!((count("tool"), count("user")), (2, 2));
}

#[test]
fn steers_join() {
    let (h, s) = slowed(&[PLAIN, PLAIN], 20);
    h.send(&s, "what is here");
    queue(&h, &s, "one", &[]);
    let sent = queue(&h, &s, "two", &[]);
    let texts: Vec<&str> = sent.steers.iter().map(|q| q.text.as_str()).collect();
    assert_eq!(texts, ["one", "two"]);
    wait_idle(&s);
    h.settle();
    assert_eq!(entries(&s)[2].content, "one\ntwo");
    let messages = h.rec.of_type("message");
    assert_eq!(messages.len(), 1);
    assert_eq!(field(&messages[0], "steer"), json!(true));
}

#[test]
fn a_stop_delivers_the_queue() {
    let h = Harness::new(&["stream_sleep.txt", PLAIN]);
    h.allow("sleep");
    let s = h.session();
    h.send(&s, "sleep");
    wait_state(&s, TurnState::Executing);
    let text = "never mind, what is here";
    assert!(h.send(&s, text).queued);
    h.stop(&s);
    wait_entry(&s, text);
    wait_idle(&s);
    h.settle();
    assert_eq!(entries(&s).pop().expect("an entry").kind, "assistant");
    assert!(h.engine.steers(&s.id).is_empty());
    let messages = h.rec.of_type("message");
    assert_eq!(messages.len(), 1);
    assert_eq!(field(&messages[0], "steer"), json!(false));
}

#[test]
fn a_steer_carries_its_attachment() {
    let (h, s) = slowed(&[PLAIN, PLAIN], 20);
    h.send(&s, "what is here");
    queue(&h, &s, "read this", &[file(&h)]);
    wait_idle(&s);
    assert_eq!(entries(&s)[2].attachments.len(), 1);
    let last = messages(&h.replay.body(1)).pop().expect("a message");
    assert!(content(&last).contains("one\ntwo"), "{last}");
}

#[test]
fn a_steer_over_the_attachment_cap_is_refused() {
    let (h, s) = slowed(&[PLAIN, PLAIN], 20);
    h.send(&s, "what is here");
    let three = vec![file(&h); 3];
    queue(&h, &s, "these", &three);
    assert!(h.engine.send(&s.id, "and these", &three).is_err());
    let held = h.engine.steers(&s.id);
    assert_eq!(held.len(), 1);
    assert_eq!(
        (held[0].text.as_str(), held[0].attachments.len()),
        ("these", 3)
    );
    wait_idle(&s);
}

#[test]
fn a_steer_is_not_stored() {
    let (h, s) = slowed(&[PLAIN, PLAIN], 20);
    h.send(&s, "what is here");
    queue(&h, &s, "and the tests", &[]);
    let doc = h.store.load(&s.id).expect("stored");
    assert!(!doc.entries.iter().any(|e| e.content == "and the tests"));
    wait_idle(&s);
}

#[test]
fn a_steer_is_edited_and_deleted() {
    let (h, s) = slowed(&[PLAIN, PLAIN], 30);
    h.send(&s, "what is here");
    queue(&h, &s, "one", &[]);
    let sent = queue(&h, &s, "two", &[]);
    assert_eq!(sent.steers.len(), 2);
    let (first, second) = (&sent.steers[0].id, &sent.steers[1].id);
    h.engine.edit_steer(&s.id, first, "uno").expect("edited");
    h.engine.delete_steer(&s.id, second).expect("deleted");
    assert_eq!(h.engine.delete_steer(&s.id, second), Err(err::steer_gone()));
    assert_eq!(
        h.engine.edit_steer(&s.id, first, " "),
        Err(err::empty_text())
    );
    wait_idle(&s);
    assert_eq!(entries(&s)[2].content, "uno");
    assert_eq!(
        h.engine.edit_steer(&s.id, first, "late"),
        Err(err::steer_gone())
    );
}

#[test]
fn send_now_cuts_the_reply() {
    let (h, s) = slowed(&[PLAIN, PLAIN, PLAIN], 60);
    h.send(&s, "what is here");
    queue(&h, &s, "later", &[]);
    let sent = queue(&h, &s, "now", &[]);
    until("some of the reply", || !h.rec.of_type("delta").is_empty());
    let cut = h.engine.send_now(&s.id, &sent.steers[1].id).expect("taken");
    assert!(cut, "no reply was cut");
    wait_entry(&s, "now");
    wait_idle(&s);
    let users: Vec<String> = of_kind(&s, "user").into_iter().map(|e| e.content).collect();
    assert_eq!(users, ["what is here", "now", "later"]);
    let first = entries(&s)[1].clone();
    assert_eq!(first.kind, "assistant");
    assert_eq!(first.meta.get("interrupted"), Some(&json!(true)));
}

#[test]
fn send_now_leaves_a_command_running() {
    let h = Harness::new(&["stream_sleep.txt", PLAIN]);
    h.allow("sleep");
    let s = h.session();
    h.send(&s, "sleep");
    wait_state(&s, TurnState::Executing);
    let sent = h.send(&s, "after");
    assert!(sent.queued);
    assert_eq!(h.engine.send_now(&s.id, &sent.steers[0].id), Ok(false));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(s.state(), TurnState::Executing);
    assert_eq!(h.engine.steers(&s.id).len(), 1);
    h.stop(&s);
    wait_idle(&s);
}

fn held(id: &str, text: &str, attachments: Vec<Attachment>) -> Steer {
    Steer {
        id: id.into(),
        text: text.into(),
        attachments,
        ..Steer::default()
    }
}

fn image(file: &str) -> Attachment {
    Attachment {
        kind: "image".into(),
        file: file.into(),
        ..Attachment::default()
    }
}

#[test]
fn deleting_a_queued_message_removes_its_files() {
    let h = Harness::new(&[]);
    let s = h.session();
    let (id, _) = h.files.put_bytes(&one_pixel_png()).expect("stored");
    s.lock().steers = vec![held("q1", "look", vec![image(&id)])];
    h.engine.delete_steer(&s.id, "q1").expect("deleted");
    assert!(h.files.read(&id).is_err());
}

#[test]
fn deleting_a_queued_message_sets_aside_a_file_that_stays() {
    let h = Harness::new(&[]);
    let s = h.session();
    let ids: Vec<String> = (0..2)
        .map(|_| h.files.put_bytes(&one_pixel_png()).expect("stored").0)
        .collect();
    // A folder with something in it cannot be deleted, and can be renamed.
    let second = h.files.path(&ids[1]).expect("a path");
    std::fs::remove_file(&second).expect("removed");
    std::fs::create_dir_all(format!("{second}/kept")).expect("a folder");
    s.lock().steers = vec![held("q1", "look", ids.iter().map(|i| image(i)).collect())];
    let notice = h.engine.delete_steer(&s.id, "q1").expect("deleted");
    assert!(h.engine.steers(&s.id).is_empty());
    assert!(h.files.read(&ids[0]).is_err());
    let aside = format!("{second}.removing");
    assert!(std::path::Path::new(&aside).exists());
    assert!(notice.contains(&aside), "{notice}");
    assert!(h.rec.of_type("error").is_empty());
}

#[test]
fn a_flush_leaves_the_queue_of_a_new_turn() {
    let h = Harness::new(&[]);
    let s = h.session();
    {
        let mut inner = s.lock();
        inner.state = TurnState::Streaming;
        inner.steers = vec![held("q1", "one", Vec::new()), held("q2", "two", Vec::new())];
    }
    h.engine.flush_steer(&s);
    let ids: Vec<String> = h.engine.steers(&s.id).into_iter().map(|q| q.id).collect();
    assert_eq!(ids, ["q1", "q2"]);
    let mut inner = s.lock();
    inner.state = TurnState::Idle;
    inner.steers.clear();
}
