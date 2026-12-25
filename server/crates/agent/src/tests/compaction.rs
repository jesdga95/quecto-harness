//! What a compaction takes, keeps and carries.

use super::agent::*;
use super::*;
use crate::session::entry_chars;
use config::{Toolset, WorkMode};
use serde_json::json;

const CARRIED: &str = "Your todo list when this summary was written:\n1 of 3 done, 1 in hand\n- [x] Read the routes\n- [>] Add the handler\n- [ ] Wire the panel\n";
const PLAIN: &str = "stream_plain.txt";
const SUMMARY: &str = "stream_summary.txt";

fn compact(h: &Harness, s: &Session) {
    h.engine.compact(&s.id).expect("compacting");
    wait_idle(s);
}

fn compaction_message(s: &Session) -> String {
    let inner = s.lock();
    let msgs = prompt(&inner, &Agent::default());
    let found = msgs
        .iter()
        .find(|m| m.content.contains("Summary of earlier work:"));
    found.expect("a compaction message").content.clone()
}

#[test]
fn an_unknown_window_never_compacts() {
    let h = Harness::new(&[PLAIN]);
    let s = h.session();
    s.lock().prepared = true;
    h.configure(|c| c.compact_at = 0.05);
    seed(&s, "user", &"x".repeat(40000));
    h.turn(&s, "carry on");
    h.settle();
    assert!(h.rec.of_type("compacted").is_empty());
}

#[test]
fn a_context_override_arms_compaction() {
    let h = Harness::new(&[SUMMARY, PLAIN]);
    let s = h.session();
    h.set_agent(|a| a.max_context = Some(8192));
    seed(&s, "user", &"x".repeat(40000));
    h.turn(&s, "carry on");
    h.settle();
    assert_eq!(h.rec.of_type("compacted").len(), 1);
    let usage = h.rec.of_type("usage");
    let last = usage.last().expect("usage");
    assert_eq!(field(last, "n_ctx"), json!(8192));
}

#[test]
fn too_little_is_not_compacted() {
    let h = Harness::new(&[SUMMARY]);
    let s = h.session();
    let too_short = Err(crate::error::too_short());
    assert_eq!(h.engine.compact(&s.id), too_short);
    seed(&s, "user", &earlier());
    assert!(s.lock().compactable());
    compact(&h, &s);
    assert!(!s.lock().compactable());
    assert_eq!(h.engine.compact(&s.id), too_short);
    assert_eq!(h.replay.count(), 1);
}

#[test]
fn the_whole_conversation_is_sent_for_the_summary() {
    let h = Harness::new(&[SUMMARY]);
    let s = h.session();
    seed(&s, "user", &earlier());
    seed(&s, "assistant", "Done.");
    seed(&s, "user", "the latest message");
    let want = prompt(&s.lock(), &Agent::default()).len();
    compact(&h, &s);
    let msgs = messages(&h.replay.body(0));
    assert_eq!(msgs.len(), want + 1);
    assert_eq!(content(&msgs[want - 1]), "the latest message");
    let ask = content(&msgs[want]);
    assert!(
        ask.starts_with("Write a summary") && !ask.contains("kept word for word"),
        "{ask}"
    );
}

#[test]
fn compaction_rewrites_what_is_in_context_only() {
    let h = Harness::new(&[SUMMARY]);
    let s = h.session();
    seed(&s, "user", &earlier());
    compact(&h, &s);
    h.settle();
    let all = entries(&s);
    for e in &all[..all.len() - 1] {
        assert!(!e.in_context && e.visible, "{e:?}");
    }
    let last = all.last().expect("entries");
    assert_eq!(last.kind, "compaction");
    assert!(last.in_context);
    assert_eq!(
        last.content,
        "Read file.txt, was denied a command, wrote out.txt. Next: report."
    );
    let msgs = prompt(&s.lock(), &Agent::default());
    let sent = msgs.last().expect("messages");
    assert_eq!(sent.role, "user");
    assert!(
        sent.content.contains("Summary of earlier work:") && sent.content.contains("wrote out.txt")
    );
    assert!(last.meta.contains_key("before") && last.meta.contains_key("after"));
    assert_eq!(num(last, "n"), Some(1));
    assert_eq!(s.lock().doc.compactions, 1);
    let body = h.replay.body(0);
    assert!(body.get("tools").is_some());
    assert_ne!(body["reasoning_budget"], json!(0));
    assert_eq!(h.rec.of_type("compacted").len(), 1);
}

#[test]
fn compaction_carries_the_plan_of_the_request() {
    let h = Harness::new(&[
        "stream_todos.txt",
        PLAIN,
        SUMMARY,
        "stream_todos_finished.txt",
        PLAIN,
    ]);
    let s = h.session();
    h.turn(&s, &earlier());
    compact(&h, &s);
    let sent = compaction_message(&s);
    assert!(sent.contains(CARRIED), "{sent}");
    let summary = of_kind(&s, "compaction").pop().expect("a compaction");
    let todos = summary.meta["todos"].as_str().expect("a plan").to_owned();
    {
        let inner = s.lock();
        let kept = inner
            .doc
            .entries
            .iter()
            .filter(|e| e.in_context && e.kind != "compaction");
        let kept: i64 = kept.map(entry_chars).sum();
        let base = inner.doc.context_base.as_ref();
        let fixed = base.map_or(0, |b| b.system + b.rules + b.tools);
        let chars = summary.content.len() as i64 + todos.len() as i64 + kept;
        assert_eq!(inner.compute_fill(), chars / 4 + fixed);
    }
    h.turn(&s, "carry on");
    let after = entries(&s);
    let at = after
        .iter()
        .position(|e| e.kind == "compaction")
        .expect("a compaction");
    assert!(
        after[at..]
            .iter()
            .any(|e| e.kind == "tool" && e.tool_name == "todo_write")
    );
    assert!(s.lock().doc.todos.iter().all(|t| t.status == "completed"));
    assert_eq!(compaction_message(&s), sent);
}

#[test]
fn a_plan_from_an_earlier_request_is_not_carried() {
    let h = Harness::new(&["stream_todos.txt", PLAIN, PLAIN, SUMMARY]);
    let s = h.session();
    h.turn(&s, &earlier());
    h.turn(&s, "now something else");
    compact(&h, &s);
    assert!(!compaction_message(&s).contains("todo list"));
}

#[test]
fn a_failed_todo_write_carries_no_earlier_plan() {
    let h = Harness::new(&[
        "stream_todos.txt",
        PLAIN,
        "stream_todos_broken.txt",
        PLAIN,
        SUMMARY,
    ]);
    let s = h.session();
    h.turn(&s, &earlier());
    h.turn(&s, "now something else");
    let last = tool_entries(&s)
        .into_iter()
        .rfind(|e| e.tool_name == "todo_write");
    let last = last.expect("a result");
    assert!(last.content.contains("not valid JSON"), "{}", last.content);
    compact(&h, &s);
    assert!(!compaction_message(&s).contains("todo list"));
}

#[test]
fn a_steer_does_not_drop_the_plan() {
    let h = Harness::new(&["stream_todos.txt", PLAIN, SUMMARY]);
    h.replay.set(|r| r.delay = Duration::from_millis(8));
    let s = h.session();
    h.send(&s, &earlier());
    wait_state(&s, TurnState::Streaming);
    assert!(h.send(&s, "also check the tests").queued);
    wait_idle(&s);
    let steer = entries(&s)
        .into_iter()
        .find(|e| e.content == "also check the tests");
    assert_eq!(
        steer.expect("the steer").meta.get("steer"),
        Some(&json!(true))
    );
    compact(&h, &s);
    let sent = compaction_message(&s);
    assert!(sent.contains(CARRIED), "{sent}");
}

#[test]
fn a_message_from_an_agent_does_not_drop_the_plan() {
    let h = Harness::new(&["stream_todos.txt", PLAIN, SUMMARY]);
    let s = h.session();
    h.turn(&s, &earlier());
    let mut said = entry("user", "the routes are read");
    said.from = "Reviewer".into();
    said.from_session = "sess_reviewer".into();
    s.lock().append(said);
    compact(&h, &s);
    assert!(compaction_message(&s).contains(CARRIED));
}

#[test]
fn compaction_carries_the_approved_plans_progress() {
    let h = Harness::new(&[
        "stream_write_plan.txt",
        "stream_exit_plan_mode.txt",
        PLAIN,
        PLAIN,
        PLAIN,
        SUMMARY,
    ]);
    let s = h.session();
    approve_plan(&h, &s);
    compact(&h, &s);
    let want = "Your todo list when this summary was written:\n0 of 2 done, 1 in hand\n- [>] Add the cache\n- [ ] Test it\n";
    let sent = compaction_message(&s);
    assert!(sent.contains(want), "{sent}");
}

#[test]
fn an_approved_plan_is_left_after_a_new_request() {
    let h = Harness::new(&[
        "stream_write_plan.txt",
        "stream_exit_plan_mode.txt",
        PLAIN,
        PLAIN,
        PLAIN,
        PLAIN,
        SUMMARY,
    ]);
    let s = h.session();
    approve_plan(&h, &s);
    h.turn(&s, "now something else");
    compact(&h, &s);
    assert!(!compaction_message(&s).contains("todo list"));
}

#[test]
fn a_compaction_refuses_a_stop() {
    let h = Harness::new(&[SUMMARY]);
    let s = h.session();
    h.replay.set(|r| r.delay = Duration::from_millis(200));
    seed(&s, "user", &earlier());
    h.engine.compact(&s.id).expect("compacting");
    wait_state(&s, TurnState::Compacting);
    h.wait_requests(1);
    assert_eq!(h.engine.stop(&s.id), Err(crate::error::compacting()));
    wait_idle(&s);
    h.settle();
    assert_eq!(s.lock().doc.compactions, 1);
    assert_eq!(last_entry(&s).kind, "compaction");
    assert!(h.rec.of_type("error").is_empty());
    assert!(h.rec.of_type("status_entry").is_empty());
}

#[test]
fn a_message_queued_during_a_compaction_is_delivered() {
    let h = Harness::new(&[SUMMARY, PLAIN]);
    let s = h.session();
    h.replay.set(|r| r.delay = Duration::from_millis(200));
    seed(&s, "user", &earlier());
    h.engine.compact(&s.id).expect("compacting");
    wait_state(&s, TurnState::Compacting);
    assert!(h.send(&s, "and now this").queued);
    h.wait_requests(2);
    wait_idle(&s);
    assert!(s.lock().steers.is_empty());
    let kinds: Vec<String> = entries(&s).into_iter().map(|e| e.kind).collect();
    assert_eq!(kinds, ["user", "compaction", "user", "assistant"]);
}

#[test]
fn a_busy_session_is_not_compacted() {
    let h = Harness::new(&["stream_tool.txt"]);
    let s = h.session();
    h.send(&s, "list");
    h.wait_card(&s);
    assert_eq!(h.engine.compact(&s.id), Err(crate::error::busy()));
    h.stop(&s);
    wait_idle(&s);
}

#[test]
fn a_turn_reads_runs_writes_and_compacts() {
    let h = Harness::new(&[
        "stream_read.txt",
        "stream_tool.txt",
        "stream_write.txt",
        SUMMARY,
        PLAIN,
    ]);
    let s = h.session();
    seed(&s, "user", &earlier());
    h.send(&s, "read, run, write");
    h.decide(&h.wait_card(&s), deny("not that one"));
    let id = h.wait_card(&s);
    h.configure(|c| c.compact_at = 0.05);
    s.lock().doc.n_ctx = 200;
    h.decide(&id, once());
    wait_idle(&s);
    h.settle();

    let written = std::fs::read_to_string(format!("{}/out.txt", h.project));
    assert_eq!(written.expect("out.txt"), "written by the model\n");
    let doc = h.store.load(&s.id).expect("on disk");
    assert_eq!(doc.compactions, 1);
    let at = doc
        .entries
        .iter()
        .position(|e| e.kind == "compaction")
        .expect("a divider");
    let summary = &doc.entries.0[at];
    let tail = num(summary, "tail").unwrap_or(i64::MAX);
    for e in &doc.entries.0[..at] {
        assert!(!(e.in_context && e.seq < tail) && e.visible, "{e:?}");
    }
    let rows = doc
        .entries
        .iter()
        .rev()
        .find_map(|e| e.meta.get("per_request"));
    let rows = rows.and_then(Value::as_array).cloned().unwrap_or_default();
    let shape: Vec<&str> = rows
        .iter()
        .filter_map(|row| {
            let measured = row.get("window_tokens").is_some();
            let cut = row["before"].as_i64().is_some_and(|b| b > 0)
                && row["after"].as_i64().is_some_and(|a| a > 0)
                && row["seq"] == json!(summary.seq);
            match (cut, measured) {
                (true, false) => Some("compaction"),
                (false, true) => Some("request"),
                _ => None,
            }
        })
        .collect();
    assert_eq!(shape, ["request", "compaction", "request"], "{rows:?}");
    let events = h.rec.of_type("compacted");
    assert_eq!(events.len(), 1);
    assert_eq!(field(&events[0], "entry"), json!(summary.seq));
    assert!(
        h.replay
            .body(2)
            .to_string()
            .contains("denied by user: not that one")
    );
    let before = h.replay.body(2)["messages"].to_string().len();
    let after = h.replay.last_body()["messages"].to_string().len();
    assert!(after < before, "{after} {before}");
}

fn tailed() -> Session {
    Session::new(store::Session {
        id: "sess_tail".into(),
        toolset: Toolset::Full,
        ..store::Session::default()
    })
}

fn read_call(inner: &mut Inner, content: &str) -> i64 {
    let mut asked = entry("assistant", "");
    asked.tool_calls = vec![call("call_1", "read", r#"{"path":"a.go"}"#)];
    let at = inner.append(asked);
    let seq = inner.doc.entries.0[at].seq;
    let mut result = entry("tool", content);
    result.tool_call_id = "call_1".into();
    result.tool_name = "read".into();
    inner.append(result);
    seq
}

#[test]
fn a_run_too_large_for_the_tail_is_summarised() {
    let s = tailed();
    let mut inner = s.lock();
    inner.append(entry("user", "read it"));
    read_call(&mut inner, &"r".repeat(16000));
    inner.append(entry("assistant", "latest words"));
    assert_eq!(inner.tail_start(), 3);
}

#[test]
fn compaction_keeps_the_tail() {
    let s = tailed();
    let mut inner = s.lock();
    inner.append(entry("user", &"x".repeat(4000)));
    let asked = read_call(&mut inner, &"r".repeat(300));
    inner.append(entry("assistant", "latest words"));
    let start = inner.tail_start();
    assert_eq!(start, 1);
    for e in &mut inner.doc.entries.0[..start] {
        e.in_context = false;
    }
    let mut summary = entry("compaction", "the summary");
    summary.meta.insert("tail".into(), json!(asked));
    inner.append(summary);
    let msgs = prompt(&inner, &Agent::default());
    let roles: Vec<&str> = msgs[1..].iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, ["user", "assistant", "tool", "assistant"]);
    assert!(msgs[1].content.contains("the summary"));
    assert_eq!(
        msgs.last().map(|m| m.content.as_str()),
        Some("latest words")
    );

    // A rewind to past the compaction rebuilds the same context from the tail.
    for e in &mut inner.doc.entries.0 {
        e.in_context = false;
    }
    let all = inner.doc.entries.len();
    inner.rewind_to(all);
    let held: Vec<bool> = inner.doc.entries.iter().map(|e| e.in_context).collect();
    assert_eq!(held[..4], [false, true, true, true]);
    inner.rewind_to(all - 1);
    assert!(inner.doc.entries.0[0].in_context);
}

#[test]
fn a_nudge_carries_on_with_the_plan() {
    let h = Harness::new(&[
        "stream_write_plan.txt",
        "stream_exit_plan_mode.txt",
        PLAIN,
        PLAIN,
        PLAIN,
        PLAIN,
    ]);
    let s = h.session();
    approve_plan(&h, &s);
    assert_eq!(h.replay.count(), 5);
    let all = entries(&s);
    let nudges: Vec<&Entry> = all
        .iter()
        .filter(|e| e.kind == "user" && e.meta.get("continue") == Some(&json!(true)))
        .collect();
    assert_eq!(nudges.len(), 2);
    for n in nudges {
        assert!(!n.visible && n.in_context, "{n:?}");
        assert!(n.content.contains("The next one is: Add the cache"));
    }
    let notes = all
        .iter()
        .filter(|e| e.kind == "status" && e.content.contains("carrying on"));
    assert_eq!(notes.count(), 2);
    {
        let inner = s.lock();
        let last = inner.last_user_entry().expect("a request");
        assert_eq!(
            inner.doc.entries.0[last].meta.get("kickoff"),
            Some(&json!(true))
        );
    }
    assert_eq!(s.lock().doc.mode, WorkMode::Execute);
    h.turn(&s, "now something else");
    assert_eq!(h.replay.count(), 6);
}

/// A server with a small window: it refuses a request over so many bytes.
fn refuse_over(h: &Harness, bytes: usize) {
    h.replay.set(|r| r.window = bytes);
}

#[test]
fn a_result_larger_than_the_window_is_cut_for_the_summary() {
    let h = Harness::new(&[SUMMARY, PLAIN]);
    let s = h.session();
    h.set_agent(|a| a.max_context = Some(32_768));
    refuse_over(&h, 90_000);
    seed(&s, "user", "read it");
    let line = "a line of the result\n";
    read_call(&mut s.lock(), &line.repeat(20_000));
    h.turn(&s, "carry on");
    h.settle();
    assert!(h.rec.of_type("error").is_empty(), "{:?}", entries(&s));
    assert_eq!(h.rec.of_type("compacted").len(), 1);
    let result = of_kind(&s, "tool").pop().expect("the result");
    assert_eq!(result.content.len(), line.len() * 20_000);
    assert!(!result.in_context);
    assert_eq!(entries(&s).pop().expect("a reply").kind, "assistant");
}

#[test]
fn a_summary_refused_with_nothing_to_cut_fails() {
    let h = Harness::new(&[]);
    let s = h.session();
    refuse_over(&h, 1);
    seed(&s, "user", &earlier());
    compact(&h, &s);
    h.settle();
    assert_eq!(h.replay.count(), 1);
    assert_eq!(h.rec.of_type("error").len(), 1);
}
