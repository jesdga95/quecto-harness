//! Questions a turn puts to the person.

use super::agent::tool_entries;
use super::*;
use crate::Answer;
use serde_json::json;

const PLAIN: &str = "stream_plain.txt";

fn asking(fixture: &str, text: &str) -> (Harness, Arc<Session>) {
    let h = Harness::new(&[fixture, PLAIN, PLAIN]);
    let s = h.session();
    h.send(&s, text);
    (h, s)
}

fn chosen(options: &[i64]) -> Answer {
    Answer {
        options: options.to_vec(),
        ..Answer::default()
    }
}

fn result(s: &Session) -> Entry {
    let mut all = tool_entries(s).into_iter();
    all.rfind(|e| e.tool_name == "ask_user_question")
        .expect("a result")
}

fn gone() -> Result<(), crate::Error> {
    Err(crate::error::no_question())
}

#[test]
fn a_question_blocks_until_answered() {
    let (h, s) = asking("stream_ask.txt", "add a cache");
    let q = h.wait_question(&s);
    assert_eq!(q.question, "Where should the cache live?");
    assert_eq!(q.options.len(), 2);
    assert_eq!(q.options[1].label, "On disk");
    assert_eq!(q.options[1].description, "Kept between runs");
    assert_eq!(q.call_id, "call_0");
    until("the card", || !h.rec.of_type("question").is_empty());
    assert_eq!(s.state(), TurnState::Deciding);
    let asked = h.rec.of_type("question");
    assert_eq!(asked.len(), 1);
    assert_eq!(text(&asked[0], "ask"), q.id);
    assert_eq!(text(&asked[0], "id"), "call_0");

    h.engine.answer(&q.id, chosen(&[1])).expect("answered");
    wait_idle(&s);
    let got = result(&s);
    assert_eq!(got.content, "On disk");
    assert_eq!(got.permission.map(|p| p.decision), Some("auto".into()));
    assert!(h.replay.body(1).to_string().contains("On disk"));
    assert!(h.engine.pending_question(&s.id).is_none());
}

#[test]
fn typed_words_are_an_answer() {
    let (h, s) = asking("stream_ask.txt", "add a cache");
    let q = h.wait_question(&s);
    let words = Answer {
        text: "neither, drop the cache".into(),
        ..Answer::default()
    };
    h.engine.answer(&q.id, words).expect("answered");
    wait_idle(&s);
    assert_eq!(result(&s).content, "neither, drop the cache");
}

#[test]
fn several_answers_are_joined() {
    let (h, s) = asking("stream_ask_multi.txt", "commit it");
    let q = h.wait_question(&s);
    assert!(q.multi_select);
    h.engine.answer(&q.id, chosen(&[0, 2])).expect("answered");
    wait_idle(&s);
    assert_eq!(result(&s).content, "gofmt, go test -race");
}

#[test]
fn one_option_is_refused() {
    let (h, s) = asking("stream_ask_bad.txt", "ship it");
    wait_idle(&s);
    h.settle();
    assert!(result(&s).content.contains("two to four options"));
    assert!(h.rec.of_type("question").is_empty());
}

#[test]
fn a_stop_under_a_question() {
    let (h, s) = asking("stream_ask.txt", "add a cache");
    let q = h.wait_question(&s);
    h.stop(&s);
    wait_idle(&s);
    h.settle();
    assert_eq!(result(&s).content, "no answer: the session was stopped");
    assert!(h.engine.pending_question(&s.id).is_none());
    let closed = h.rec.of_type("tool_output");
    assert_eq!(closed.len(), 1);
    assert_eq!(text(&closed[0], "id"), q.call_id);
}

#[test]
fn a_second_answer_is_refused() {
    let (h, s) = asking("stream_ask.txt", "add a cache");
    let q = h.wait_question(&s);
    h.engine.answer(&q.id, chosen(&[0])).expect("answered");
    assert_eq!(h.engine.answer(&q.id, chosen(&[1])), gone());
    wait_idle(&s);
}

fn next_question(h: &Harness, s: &Session, index: i64) -> Question {
    until("the next question", || {
        h.engine
            .pending_question(&s.id)
            .is_some_and(|q| q.index == index)
    });
    h.wait_question(s)
}

#[test]
fn several_questions_run_in_order() {
    let (h, s) = asking("stream_ask_many.txt", "add a cache");
    let first = next_question(&h, &s, 0);
    assert_eq!(first.question, "Where should the cache live?");
    h.engine.answer(&first.id, chosen(&[1])).expect("answered");
    assert_eq!(h.engine.answer(&first.id, chosen(&[0])), gone());
    let second = next_question(&h, &s, 1);
    assert_eq!(second.question, "Which checks before the commit?");
    h.engine
        .answer(&second.id, chosen(&[0, 2]))
        .expect("answered");
    wait_idle(&s);
    h.settle();
    let want = "1. Where should the cache live? On disk\n2. Which checks before the commit? gofmt, go test -race";
    assert_eq!(result(&s).content, want);
    let asked = h.rec.of_type("question");
    assert_eq!(asked.len(), 2);
    assert_eq!(field(&asked[0], "index"), json!(0));
    assert_eq!(field(&asked[1], "index"), json!(1));
    assert!(h.engine.pending_question(&s.id).is_none());
}

#[test]
fn too_many_questions_are_refused() {
    let (h, s) = asking("stream_ask_toomany.txt", "ship it");
    wait_idle(&s);
    h.settle();
    assert!(result(&s).content.contains("at most 5"));
    assert!(h.rec.of_type("question").is_empty());
}
