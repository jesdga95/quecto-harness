//! Turns, tools, permissions, the request and the session file.

use super::*;
use crate::todos::{check_order, parse_todos, todo_note};
use config::{Effort, Mode, Toolset, WorkMode};
use perms::{Decision, DecisionKind};
use serde_json::json;
use store::CallUsage;

pub(super) fn once() -> Decision {
    Decision::once()
}

pub(super) fn deny(reason: &str) -> Decision {
    Decision {
        kind: DecisionKind::Deny,
        reason: reason.into(),
        ..Decision::default()
    }
}

/// The reply a turn's totals belong on.
pub(super) fn last_assistant(s: &Session) -> Entry {
    of_kind(s, "assistant").pop().unwrap_or_default()
}

pub(super) fn last_entry(s: &Session) -> Entry {
    entries(s).pop().unwrap_or_default()
}

pub(super) fn num(e: &Entry, key: &str) -> Option<i64> {
    crate::session::meta_int(e, key)
}

pub(super) fn tool_entries(s: &Session) -> Vec<Entry> {
    of_kind(s, "tool")
}

pub(super) fn call(id: &str, name: &str, arguments: &str) -> llm::ToolCall {
    llm::ToolCall {
        id: id.into(),
        kind: "function".into(),
        function: llm::FunctionCall {
            name: name.into(),
            arguments: arguments.into(),
        },
    }
}

pub(super) fn one_pixel_png() -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01".to_vec();
    png.extend_from_slice(&[0x08, 0x06, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89]);
    png
}

#[test]
fn a_plain_reply() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    h.turn(&s, "what is here");

    let all = entries(&s);
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].kind, "assistant");
    assert!(all[1].content.contains("cmd, internal and web"));
    assert_eq!(s.lock().doc.title, "Read the project layout");
    assert!(s.lock().compute_fill() > 0);
    h.settle();
    assert_eq!(
        h.rec.states(),
        [
            "preflight",
            "loading",
            "preflight",
            "streaming",
            "final",
            "idle"
        ]
    );
    assert_eq!(h.rec.of_type("delta").len(), 2);
    let usage = h.rec.of_type("usage");
    assert_eq!(usage.len(), 2);
    assert_eq!(field(&usage[0], "n_ctx"), json!(131072));
    assert_eq!(field(&usage[0], "prompt_tokens"), json!(0));
    assert_eq!(h.rec.of_type("done").len(), 1);
}

#[test]
fn turn_totals_come_from_the_records_of_its_calls() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    let s = h.session();
    h.send(&s, "list the files here");
    h.decide(&h.wait_card(&s), once());
    wait_idle(&s);
    h.settle();

    let last = last_entry(&s);
    assert_eq!(last.kind, "assistant");
    assert_eq!(num(&last, "tokens"), Some(70));
    assert_eq!(num(&last, "requests"), Some(2));
    assert_eq!(num(&last, "input_tokens"), Some(4360));
    assert_eq!(num(&last, "cached_tokens"), Some(384));
    for key in ["llm_ms", "gen_ms", "first_ms", "tool_ms", "ms"] {
        let ms = last.meta.get(key).and_then(Value::as_u64);
        assert!(ms.is_some(), "{key}: {:?}", last.meta);
    }
    let each = last.meta["per_request"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(each.len(), 2);
    for (row, (window, tokens)) in each.iter().zip([(410, 22), (3950, 48)]) {
        assert_eq!(row["window_tokens"], json!(window));
        assert_eq!(row["tokens"], json!(tokens));
    }
    let records: Vec<CallUsage> = entries(&s).into_iter().filter_map(|e| e.usage).collect();
    assert_eq!(records.len(), 2);
    for (u, (prompt, completion, cached)) in records.iter().zip([(410, 22, 384), (3950, 48, 0)]) {
        assert!(u.reported && !u.stopped && !u.compaction, "{u:?}");
        assert_eq!(
            (u.prompt, u.completion, u.cached),
            (prompt, completion, Some(cached))
        );
    }
    assert!(records[0].tool_tokens > 0);
    assert!(last.meta["tok_per_s"].as_f64().is_some_and(|r| r > 0.0));
    let done = h.rec.of_type("done");
    assert_eq!(done.len(), 1);
    assert_eq!(field(&done[0], "tokens"), json!(70));
}

#[test]
fn an_unparsed_tool_call_is_noted() {
    let h = Harness::new(&["stream_leaked_tool_call.txt"]);
    let s = h.session();
    h.turn(&s, "write the tests");
    h.settle();
    let last = last_entry(&s);
    assert_eq!(last.kind, "status");
    assert!(last.content.contains("did not parse"), "{}", last.content);
    assert!(!last.in_context);
    assert_eq!(h.rec.of_type("status_entry").len(), 1);
}

#[test]
fn a_plain_answer_is_not_noted() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    h.turn(&s, "what is here");
    h.settle();
    assert!(h.rec.of_type("status_entry").is_empty());
}

#[test]
fn preserve_reasoning_decides_what_goes_back() {
    for keep in [true, false] {
        let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
        let s = h.session();
        h.set_agent(|a| a.preserve_reasoning = keep);
        h.send(&s, "list the files here");
        h.decide(&h.wait_card(&s), once());
        wait_idle(&s);
        let sent = h.replay.body(1)["messages"].to_string();
        assert_eq!(sent.contains("reasoning_content"), keep);
    }
}

#[test]
fn the_outcome_lands_on_the_entry() {
    let h = Harness::new(&["stream_malformed.txt"]);
    let s = h.session();
    h.turn(&s, "go");
    let last = last_entry(&s);
    assert_eq!(last.meta["finish_reason"], json!("stop"));
    assert_eq!(num(&last, "dropped"), Some(2));
}

#[test]
fn a_stopped_turn_counts_the_calls_it_made() {
    let h = Harness::new(&["stream_sleep.txt"]);
    let s = h.session();
    h.send(&s, "sleep");
    h.wait_card(&s);
    h.stop(&s);
    wait_idle(&s);
    h.settle();

    let last = last_assistant(&s);
    assert!(
        last.usage.as_ref().is_some_and(|u| !u.reported),
        "{:?}",
        last.usage
    );
    assert_eq!(num(&last, "requests"), Some(1));
    assert_eq!(num(&last, "unrecorded"), Some(1));
    assert!(!last.meta.contains_key("stopped"));
    assert_eq!(num(&last, "tokens"), Some(0));
    let done = h.rec.of_type("done");
    assert_eq!(done.len(), 1);
    assert_eq!(field(&done[0], "finish_reason"), json!("stopped"));
    assert_eq!(field(&done[0], "requests"), json!(1));
    assert_eq!(field(&done[0], "unrecorded"), json!(1));
}

#[test]
fn a_call_stopped_mid_stream_keeps_its_usage() {
    let h = Harness::new(&["stream_hold_usage.txt"]);
    let s = h.session();
    h.send(&s, "start talking");
    until("the hold", || h.replay.paused() > 0);
    until("a delta", || !h.rec.of_type("delta").is_empty());
    std::thread::sleep(Duration::from_millis(50));
    h.stop(&s);
    wait_idle(&s);
    h.settle();

    let last = last_assistant(&s);
    assert_eq!(last.meta.get("interrupted"), Some(&json!(true)));
    let u = last.usage.expect("a record of the cut call");
    assert!(u.reported && u.stopped, "{u:?}");
    assert_eq!((u.prompt, u.completion, u.cached), (3950, 48, Some(1024)));
    assert!(u.per_second > 0.0);
    let done = h.rec.of_type("done");
    assert_eq!(done.len(), 1);
    for (key, want) in [
        ("requests", 1),
        ("tokens", 48),
        ("input_tokens", 3950),
        ("cached_tokens", 1024),
    ] {
        assert_eq!(field(&done[0], key), json!(want), "{key}");
    }
    assert!(done[0].value("unrecorded").is_none());
    assert!(done[0].value("stopped").is_none());
}

#[test]
fn a_compaction_counts_as_a_model_call() {
    let h = Harness::new(&["stream_summary.txt", "stream_plain.txt"]);
    let s = h.session();
    h.set_agent(|a| a.max_context = Some(8192));
    seed(&s, "user", &"x".repeat(40000));
    h.turn(&s, "carry on");

    let summary = of_kind(&s, "compaction").pop().and_then(|e| e.usage);
    let summary = summary.expect("a compaction record");
    assert!(summary.reported && summary.compaction, "{summary:?}");
    assert_eq!((summary.prompt, summary.completion), (12200, 18));
    let last = last_assistant(&s);
    for (key, want) in [
        ("requests", 2),
        ("tokens", 66),
        ("input_tokens", 16150),
        ("window_tokens", 3950),
        ("cached_tokens", 11008),
    ] {
        assert_eq!(num(&last, key), Some(want), "{key}");
    }
    assert!(!last.meta.contains_key("unrecorded"));
    assert_eq!(s.lock().compute_fill(), 3998);
}

#[test]
fn effort_reaches_the_request_body() {
    let h = Harness::new(&["stream_plain.txt"]);
    h.set_agent(|a| a.effort = Effort::High);
    let s = h.session();
    h.turn(&s, "hello");
    let body = h.replay.body(0);
    assert_eq!(body["reasoning_budget"], json!(-1));
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(body["reasoning_format"], json!("deepseek"));
    let sent = body["tools"].as_array().map_or(0, Vec::len);
    assert_eq!(sent, tools::schemas(&top_brief().offer).len());
    let msgs = messages(&body);
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["role"], json!("system"));
    assert!(content(&msgs[0]).contains(&h.project));
}

#[test]
fn the_first_request_is_shaped_by_the_template() {
    let h = Harness::new(&["stream_plain.txt"]);
    h.set_agent(|a| a.preserve_reasoning = false);
    let s = h.session_with("Delta3.8-27B Q5");
    h.turn(&s, "first");
    let first = h.replay.body(0);
    assert_eq!(
        first["chat_template_kwargs"]["preserve_reasoning"],
        json!(false)
    );
    assert_eq!(first["reasoning_effort"], json!("medium"));
    assert!(first.get("reasoning_budget").is_none());
}

#[test]
fn the_request_shape_does_not_change_mid_turn() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    let s = h.session_with("Delta3.8-27B Q5");
    h.send(&s, "list the files here");
    h.decide(&h.wait_card(&s), once());
    wait_idle(&s);
    let (first, second) = (h.replay.body(0), h.replay.body(1));
    for name in [
        "reasoning_effort",
        "reasoning_budget",
        "chat_template_kwargs",
    ] {
        assert_eq!(first.get(name), second.get(name), "{name}");
    }
}

#[test]
fn a_single_tool_call_with_approval() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    let s = h.session();
    h.send(&s, "list the files here");
    h.decide(&h.wait_card(&s), once());
    wait_idle(&s);
    h.settle();

    let all = entries(&s);
    assert_eq!(all.len(), 4, "{all:?}");
    assert!(!all[1].reasoning.is_empty());
    let tool = &all[2];
    assert_eq!(
        (tool.kind.as_str(), tool.tool_call_id.as_str()),
        ("tool", "call_0")
    );
    assert_eq!(tool.exit_code, Some(0));
    let decision = tool.permission.as_ref().map(|p| p.decision.as_str());
    assert_eq!(decision, Some("once"));
    assert!(tool.content.contains("file.txt"), "{}", tool.content);
    assert_eq!(h.rec.of_type("tool_output").len(), 1);
    let second = h.replay.body(1).to_string();
    assert!(second.contains("The user wants a directory listing"));
}

#[test]
fn tool_events_carry_the_index_and_the_deadline() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    let s = h.session();
    h.send(&s, "list");
    h.decide(&h.wait_card(&s), once());
    wait_idle(&s);
    h.settle();
    for kind in ["tool_call", "tool_output"] {
        let all = h.rec.of_type(kind);
        assert!(all.iter().all(|e| e.value("index").is_some()), "{kind}");
    }
    let started = h.rec.of_type("tool_start");
    assert_eq!(started.len(), 1);
    assert_eq!(field(&started[0], "name"), json!("bash"));
    assert_eq!(field(&started[0], "timeout_s"), json!(120));
}

#[test]
fn a_denied_call_never_starts_and_the_model_is_told() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    let s = h.session();
    h.send(&s, "list");
    h.decide(&h.wait_card(&s), deny("wrong directory"));
    wait_idle(&s);
    h.settle();

    assert!(h.rec.of_type("tool_start").is_empty());
    let tool = entries(&s)[2].clone();
    let want = "denied by user: wrong directory\n";
    assert!(tool.content.starts_with(want), "{}", tool.content);
    assert_eq!(tool.permission.map(|p| p.decision), Some("deny".into()));
    let second = h.replay.body(1).to_string();
    assert!(second.contains("denied by user: wrong directory"));
}

#[test]
fn two_tool_calls_run_in_order() {
    let h = Harness::new(&["stream_two_tools.txt", "stream_plain.txt"]);
    h.allow("echo");
    let s = h.session();
    h.turn(&s, "echo twice");
    let outputs: Vec<String> = tool_entries(&s).into_iter().map(|e| e.content).collect();
    assert_eq!(outputs.len(), 2);
    assert!(
        outputs[0].contains("one") && outputs[1].contains("two"),
        "{outputs:?}"
    );
}

#[test]
fn always_writes_the_allowlist() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    let s = h.session();
    h.send(&s, "list");
    let card = h.wait_card(&s);
    let always = Decision {
        kind: DecisionKind::Always,
        prefix: "ls".into(),
        ..Decision::default()
    };
    h.decide(&card, always);
    wait_idle(&s);
    assert!(h.cfg.allow_match(&h.project, "ls -la").is_some());
    let raw = std::fs::read_to_string(&h.paths.allowlist).expect("an allowlist");
    assert!(raw.contains("\"ls\""), "{raw}");
}

#[test]
fn full_mode_runs_without_asking() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    h.configure(|c| c.mode = Mode::Full);
    let s = h.session();
    h.turn(&s, "list");
    assert!(h.broker.pending(&s.id).is_empty());
    let tool = entries(&s)[2].clone();
    assert_eq!((tool.kind.as_str(), tool.exit_code), ("tool", Some(0)));
    assert_eq!(tool.permission.map(|p| p.decision), Some("full".into()));
}

#[test]
fn a_stop_during_a_command() {
    let h = Harness::new(&["stream_sleep.txt"]);
    h.allow("sleep");
    let s = h.session();
    h.send(&s, "sleep");
    wait_state(&s, TurnState::Executing);
    h.stop(&s);
    wait_idle(&s);
    let last = last_entry(&s);
    assert_eq!(
        (last.kind.as_str(), last.content.as_str()),
        ("status", "Stopped")
    );
    assert!(!last.in_context);
}

#[test]
fn a_stop_while_waiting_for_a_decision() {
    let h = Harness::new(&["stream_tool.txt"]);
    let s = h.session();
    h.send(&s, "list");
    let card = h.wait_card(&s);
    h.stop(&s);
    wait_idle(&s);
    h.settle();

    let mut results = tool_entries(&s).into_iter();
    let stopped = results.find(|e| e.content == "stopped by user");
    let stopped = stopped.expect("a stopped result");
    assert_eq!(stopped.permission.map(|p| p.id), Some(card.clone()));
    let closed = h.rec.of_type("permission_done");
    assert_eq!(closed.len(), 1);
    assert_eq!(text(&closed[0], "id"), card);
    assert_eq!(text(&closed[0], "decision"), "stopped");
}

#[test]
fn a_stop_on_an_idle_session_does_nothing() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    assert_eq!(h.engine.stop(&s.id), Ok(TurnState::Idle));
    assert!(entries(&s).is_empty());
}

#[test]
fn a_message_sent_while_busy_is_queued() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    let s = h.session();
    h.send(&s, "list");
    h.wait_card(&s);
    assert!(h.send(&s, "again").queued);
    h.stop(&s);
    until("the queued message", || {
        entries(&s).iter().any(|e| e.content == "again")
    });
    wait_idle(&s);
}

#[test]
fn an_upstream_error_is_retried_and_ends_the_turn() {
    let h = Harness::new(&["stream_error.txt", "stream_error.txt", "stream_error.txt"]);
    let s = h.session();
    h.turn(&s, "go");
    h.settle();

    let errors = h.rec.of_type("error");
    let message = text(&errors[0], "message");
    assert!(message.contains("context shift is disabled"), "{errors:?}");
    assert_eq!(h.replay.count(), 3);
    let notes = of_kind(&s, "status");
    let retries = notes.iter().filter(|e| e.content.contains("Trying again"));
    assert_eq!(retries.count(), 2);
    let last = notes.last().expect("a note");
    assert_eq!(
        (last.kind.as_str(), last.content.as_str()),
        ("status", message.as_str())
    );
    assert!(
        last.meta.contains_key("error") && !last.in_context,
        "{last:?}"
    );
    let states = h.rec.states();
    assert_eq!(states[states.len() - 2], "failed", "{states:?}");
}

#[test]
fn malformed_frames_are_reported_without_failing() {
    let h = Harness::new(&["stream_malformed.txt"]);
    let s = h.session();
    h.turn(&s, "go");
    h.settle();
    assert!(entries(&s)[1].content.contains("first and last"));
    let errors = h.rec.of_type("error");
    assert_eq!(errors.len(), 1);
    assert_eq!(text(&errors[0], "kind"), "malformed");
}

#[test]
fn get_resolves_live_then_disk_then_not_found() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    let again = h.engine.session(&s.id).expect("live");
    assert!(Arc::ptr_eq(&again, &s));
    h.forget_live(&s.id);
    let loaded = h.engine.session(&s.id).expect("from disk");
    assert_eq!(loaded.id, s.id);
    assert!(!Arc::ptr_eq(&loaded, &s));
    let unknown = h.engine.session("sess_aaaaaaaaaaaaaaaa").err();
    assert_eq!(unknown, Some(crate::error::not_found()));
}

#[test]
fn create_refuses_what_cannot_start() {
    let h = Harness::new(&[]);
    let create = |p: &str| h.engine.create(p).err();
    assert_eq!(create("/not/a/project"), Some(crate::error::no_project()));
    h.set_agent(|a| a.model.clear());
    assert_eq!(create(&h.project), Some(crate::error::no_model()));
    h.set_agent(|a| a.url.clear());
    assert_eq!(create(&h.project), Some(crate::error::no_address()));
    h.cfg.remove_agent(&h.agent().id).expect("removed");
    assert_eq!(create(&h.project), Some(crate::error::no_agent()));
}

fn reported(prompt: i64, completion: i64) -> Option<CallUsage> {
    Some(CallUsage {
        reported: true,
        prompt,
        completion,
        ..CallUsage::default()
    })
}

#[test]
fn the_fill_before_and_after_usage() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    let mut inner = s.lock();
    inner.append(entry("user", &"x".repeat(400)));
    let estimated = inner.compute_fill();
    let mut answered = entry("assistant", "answered");
    answered.usage = reported(1000, 24);
    inner.append(answered);
    inner.append(entry("tool", &"y".repeat(800)));
    let with_usage = inner.compute_fill();
    for e in &mut inner.doc.entries.0 {
        e.in_context = false;
    }
    inner.doc.entries.0.last_mut().expect("entries").in_context = true;
    let mut summary = entry("compaction", "the story so far");
    summary.usage = reported(90000, 400).map(|u| CallUsage {
        compaction: true,
        ..u
    });
    inner.append(summary);
    assert_eq!(estimated, 100);
    assert_eq!(with_usage, 1024 + 200);
    assert_eq!(inner.compute_fill(), (800 + 16) / 4);
}

#[test]
fn a_session_in_the_old_format_still_loads() {
    let h = Harness::new(&["stream_plain.txt"]);
    let raw = String::from_utf8(fixture("session_old_format.json")).expect("text");
    let project = serde_json::to_string(&h.project).expect("a string");
    let raw = raw.replacen("\"project\": \"\"", &format!("\"project\": {project}"), 1);
    let id = "sess_lkfhm4b2mrwfqz6d";
    std::fs::write(format!("{}/{id}.json", h.paths.sessions), raw).expect("written");

    let s = h.engine.session(id).expect("loaded");
    let all = entries(&s);
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|e| e.usage.is_none()));
    assert_eq!(s.lock().compute_fill(), 7 + 154 + 287 + 1026);
    assert!(s.lock().breakdown().is_none());
    assert_eq!(num(&all[1], "tokens"), Some(118));

    h.turn(&s, "and now");
    let again = entries(&s);
    let last = again.last().expect("a reply");
    assert_eq!(last.kind, "assistant");
    let u = last.usage.as_ref().expect("a record");
    assert_eq!((u.prompt, u.completion), (3950, 48));
    assert_eq!(num(last, "requests"), Some(1));
    assert_eq!(num(last, "input_tokens"), Some(3950));
    assert_eq!(num(&again[1], "requests"), Some(1));
    assert_eq!(num(&again[1], "tokens"), Some(118));
}

#[test]
fn choosing_an_agent_repoints_and_resets() {
    let h = Harness::new(&[]);
    let s = h.session();
    {
        let mut inner = s.lock();
        inner.doc.n_ctx = 131072;
        inner.doc.n_ctx_source = "props".into();
        let mut answered = entry("assistant", "answered");
        answered.usage = reported(100, 20);
        inner.append(answered);
    }
    let other = h.add_agent("Other", &h.url, "Delta3.8-27B Q5");
    h.cfg.select_agent(&other.id).expect("selected");
    h.engine.set_agent();
    h.settle();

    let usage = h.rec.of_type("usage");
    assert_eq!(usage.last().map(|u| field(u, "n_ctx")), Some(json!(0)));
    let inner = s.lock();
    assert_eq!(inner.doc.agent, other.id);
    assert_eq!(inner.doc.model, "Delta3.8-27B Q5");
    assert_eq!(inner.state, TurnState::Idle);
    assert!(inner.last_measured().is_none());
    assert!(inner.doc.n_ctx_source.is_empty() && !inner.caps.known);
    assert!(locked(&h.replay.state).queries.is_empty());
    let mut all = inner.doc.entries.0.iter();
    assert!(!all.any(|e| e.kind == "status" && e.content.contains("odel")));
}

#[test]
fn opening_a_session_reads_nothing() {
    let h = Harness::new(&["stream_plain.txt"]);
    let id = h.session_with("Delta3.8-27B Q5").id.clone();
    h.forget_live(&id);
    h.engine.open(&id).expect("opened");
    let opened = h.engine.session(&id).expect("held");
    assert_eq!(opened.state(), TurnState::Idle);
    assert!(locked(&h.replay.state).queries.is_empty());
    h.turn(&opened, "hello");
    assert_eq!(locked(&h.replay.state).loads, ["Delta3.8-27B Q5"]);
}

#[test]
fn a_session_takes_the_model_at_its_next_turn() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    let id = h.agent().id;
    let change = |a: &mut config::Agent| a.model = "Delta3.8-27B Q5".into();
    h.cfg.update_agent(&id, change).expect("edited");
    h.turn(&s, "hello");
    assert_eq!(h.replay.body(0)["model"], json!("Delta3.8-27B Q5"));
    assert_eq!(s.lock().doc.model, "Delta3.8-27B Q5");
}

#[test]
fn only_a_load_carries_autoload_true() {
    let h = Harness::new(&["stream_plain.txt", "stream_plain.txt"]);
    let loaded = h.session_with("Alpha-12B");
    h.turn(&loaded, "hello");
    {
        let state = locked(&h.replay.state);
        assert!(!state.queries.is_empty());
        let mut queries = state.queries.iter();
        assert!(
            queries.all(|q| q.contains("autoload=false")),
            "{:?}",
            state.queries
        );
        assert!(state.loads.is_empty());
    }
    let unloaded = h.session_with("Delta3.8-27B Q5");
    h.turn(&unloaded, "hello");
    assert_eq!(locked(&h.replay.state).loads, ["Delta3.8-27B Q5"]);
}

#[test]
fn a_message_typed_while_the_model_loads_is_queued() {
    let h = Harness::new(&["stream_plain.txt", "stream_plain.txt"]);
    h.replay.set(|r| r.props_delay = Duration::from_millis(300));
    let s = h.session_with("Delta3.8-27B Q5");
    h.send(&s, "first");
    wait_state(&s, TurnState::Loading);
    assert!(h.send(&s, "second").queued);
    wait_idle(&s);
    let texts: Vec<String> = of_kind(&s, "user").into_iter().map(|e| e.content).collect();
    assert_eq!(texts, ["first", "second"]);
}

#[test]
fn an_unanswered_tool_call_is_repaired() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    let mut inner = s.lock();
    inner.append(entry("user", "go"));
    let mut asked = entry("assistant", "");
    asked.tool_calls = vec![call("call_x", "bash", r#"{"command":"ls"}"#)];
    inner.append(asked);
    let msgs = prompt(&inner, &Default::default());
    let last = msgs.last().expect("messages");
    let paired = (last.role.as_str(), last.tool_call_id.as_str());
    assert_eq!(paired, ("tool", "call_x"));
    assert_eq!(last.content, prompts::not_run());
}

#[test]
fn interrupted_calls_are_closed_on_load() {
    let h = Harness::new(&["stream_plain.txt"]);
    let s = h.session();
    let doc = {
        let mut inner = s.lock();
        inner.append(entry("user", "go"));
        let mut asked = entry("assistant", "");
        asked.meta.insert("started".into(), json!(["call_a"]));
        asked.tool_calls = vec![
            call("call_a", "bash", r#"{"command":"make"}"#),
            call("call_b", "bash", r#"{"command":"ls"}"#),
        ];
        inner.append(asked);
        inner.snapshot()
    };
    h.store.save(&doc).expect("saved");
    h.forget_live(&s.id);
    let loaded = h.engine.session(&s.id).expect("loaded");
    let got = entries(&loaded);
    let result = |id: &str| {
        let mut all = got.iter();
        let found = all.find(|e| e.kind == "tool" && e.tool_call_id == id);
        found.map(|e| e.content.clone()).unwrap_or_default()
    };
    assert_eq!(result("call_a"), prompts::outcome_unknown());
    assert_eq!(result("call_b"), prompts::not_run());
    let mut notes = got.iter().filter(|e| e.kind == "status");
    assert!(notes.any(|e| e.content.starts_with("Interrupted")));
    h.settle();
    let saved = h.store.load(&s.id).expect("on disk");
    assert_eq!(saved.entries.0.len(), got.len());
}

#[test]
fn delete_needs_an_idle_session() {
    let h = Harness::new(&["stream_tool.txt"]);
    let s = h.session();
    h.send(&s, "list");
    h.wait_card(&s);
    assert_eq!(h.engine.delete(&s.id), Err(crate::error::busy()));
    h.stop(&s);
    wait_idle(&s);
    h.engine.delete(&s.id).expect("deleted");
    let gone = h.engine.session(&s.id).err();
    assert_eq!(gone, Some(crate::error::not_found()));
}

#[test]
fn the_tool_call_limit_ends_in_an_answer() {
    let two = "stream_two_tools.txt";
    let h = Harness::new(&[two, two, "stream_plain.txt"]);
    h.allow("echo");
    h.configure(|c| c.max_tool_calls = 4);
    let s = h.session();
    h.turn(&s, "loop forever");
    assert_eq!(h.replay.count(), 3);
    let mut noted = of_kind(&s, "status").into_iter();
    assert!(noted.any(|e| e.content.contains("Tool call limit reached after 4 calls")));
    let last = last_entry(&s);
    assert_eq!(last.kind, "assistant");
    assert!(last.tool_calls.is_empty());
}

#[test]
fn calls_past_the_limit_are_refused_and_the_turn_ends() {
    let two = "stream_two_tools.txt";
    let h = Harness::new(&[two, two, two, "stream_plain.txt"]);
    h.allow("echo");
    h.configure(|c| c.max_tool_calls = 2);
    let s = h.session();
    h.turn(&s, "loop forever");
    assert_eq!(h.replay.count(), 3);
    assert!(h.replay.body(2).get("tools").is_some());
    let results = tool_entries(&s).into_iter();
    let refused = results.filter(|e| e.content == prompts::budget_spent());
    assert_eq!(refused.count(), 4);
}

#[test]
fn a_third_identical_call_is_noted() {
    let read = "stream_read.txt";
    let h = Harness::new(&[read, read, read, "stream_plain.txt", "stream_plain.txt"]);
    let s = h.session();
    h.turn(&s, "read it");
    let results = tool_entries(&s);
    assert_eq!(results.len(), 3);
    for (i, r) in results.iter().enumerate() {
        let noted = r.content.contains("3 read calls in a row");
        assert_eq!(noted, i == 2, "{}", r.content);
    }
}

#[test]
fn todo_write_keeps_the_plan() {
    let h = Harness::new(&["stream_todos.txt", "stream_plain.txt", "stream_plain.txt"]);
    let s = h.session();
    h.turn(&s, "plan the work");
    h.settle();
    let todos = s.lock().doc.todos.clone();
    let statuses: Vec<&str> = todos.iter().map(|t| t.status.as_str()).collect();
    assert_eq!(statuses, ["completed", "in_progress", "pending"]);
    assert_eq!(todos[1].content, "Add the handler");
    let mut results = tool_entries(&s).into_iter();
    let result = results
        .find(|e| e.tool_name == "todo_write")
        .expect("a result");
    assert!(result.content.contains("1 of 3 done"), "{}", result.content);
    assert!(result.content.contains("[>] Add the handler"));
    assert_eq!(result.permission.map(|p| p.decision), Some("auto".into()));
    assert_eq!(h.rec.of_type("todos").len(), 1);
}

#[test]
fn a_finished_list_is_cleared_at_the_next_turn() {
    let plain = "stream_plain.txt";
    let h = Harness::new(&[
        "stream_todos.txt",
        plain,
        plain,
        "stream_todos_finished.txt",
        plain,
        plain,
    ]);
    let s = h.session();
    let count = || s.lock().doc.todos.len();
    h.turn(&s, "plan the work");
    h.turn(&s, "carry on");
    assert_eq!(count(), 3);
    h.settle();
    assert_eq!(h.rec.of_type("todos").len(), 1);
    h.turn(&s, "finish it");
    assert_eq!(count(), 3);
    h.turn(&s, "something else");
    assert_eq!(count(), 0);
    h.settle();
    let events = h.rec.of_type("todos");
    assert_eq!(events.len(), 3);
    let last = field(&events[2], "todos");
    assert!(last.as_array().is_none_or(Vec::is_empty), "{last}");
}

#[test]
fn todo_write_refuses_what_it_would_have_to_guess() {
    for (args, want) in [
        (
            r#"{"todos":[{"text":"Read","status":"pending"}]}"#,
            r#"unknown field "text""#,
        ),
        (
            r#"{"todos":[{"content":"Read","status":"pending","id":1}]}"#,
            r#"unknown field "id""#,
        ),
        (
            r#"{"todos":[{"content":"Read","status":"complete"}]}"#,
            r#"status "complete""#,
        ),
        (r#"{"todos":[{"content":"Read"}]}"#, r#"status """#),
        (
            r#"{"todos":[{"content":"  ","status":"pending"}]}"#,
            "item 1 has no content",
        ),
        (
            r#"{"todos":[{"content":"R","status":"pending"},{"content":"R","status":"completed"}]}"#,
            "listed twice",
        ),
        ("{}", "todos is missing"),
        (r#"{"todos":["#, "not valid JSON"),
    ] {
        let error = parse_todos(args).expect_err(args);
        assert!(error.contains(want), "{args}: {error}");
    }
    let ok = r#"{"todos":[{"content":" Read ","status":"completed"},{"content":"Write","status":"in_progress"}]}"#;
    let todos = parse_todos(ok).expect("a list");
    assert_eq!(todos.len(), 2);
    let first = (todos[0].content.as_str(), todos[0].status.as_str());
    assert_eq!(first, ("Read", "completed"));
    assert_eq!(parse_todos(r#"{"todos":[]}"#), Ok(vec![]));
}

#[test]
fn todo_write_refuses_a_plan_out_of_order() {
    let list = |steps: &[(&str, &str)]| {
        let item = |(c, s): &(&str, &str)| json!({"content": c, "status": s});
        let items: Vec<Value> = steps.iter().map(item).collect();
        let parsed = parse_todos(&json!({ "todos": items }).to_string());
        check_order(&parsed.expect("a list"))
    };
    let refused: [(&[(&str, &str)], &str); 3] = [
        (
            &[("A", "in_progress"), ("B", "in_progress")],
            "both in_progress",
        ),
        (
            &[("A", "pending"), ("B", "in_progress")],
            r#""B" is in_progress but comes after "A""#,
        ),
        (
            &[("A", "in_progress"), ("B", "completed")],
            r#""B" is completed"#,
        ),
    ];
    for (steps, want) in refused {
        let error = list(steps).expect_err(want);
        assert!(error.contains(want), "{error}");
    }
    let accepted: [&[(&str, &str)]; 4] = [
        &[("A", "completed"), ("B", "in_progress"), ("C", "pending")],
        &[("A", "completed"), ("B", "completed")],
        &[("A", "pending"), ("B", "pending")],
        &[],
    ];
    for ok in accepted {
        list(ok).expect("in order");
    }
}

/// A session in the middle of a request whose own todo_write left a plan with
/// one step in hand.
fn planned_session() -> Session {
    let doc = store::Session {
        id: store::new_id(),
        toolset: Toolset::Full,
        ..store::Session::default()
    };
    let s = Session::new(doc);
    let args = r#"{"todos":[{"content":"Read the routes","status":"completed"},{"content":"Add the handler","status":"in_progress"}]}"#;
    let todos = parse_todos(args).expect("a list");
    let mut inner = s.lock();
    inner.append(entry("user", "wire the panel"));
    let mut asked = entry("assistant", "");
    asked.tool_calls = vec![call("call_1", "todo_write", args)];
    inner.append(asked);
    let mut result = entry("tool", &crate::todos::render_todos(&todos));
    result.tool_call_id = "call_1".into();
    result.tool_name = "todo_write".into();
    inner.doc.todos = todos;
    inner.append(result);
    drop(inner);
    s
}

const IN_HAND: &str =
    "In hand: Add the handler. If that is finished, mark it with todo_write before moving on.";

fn offer(set: Toolset, mode: WorkMode) -> tools::Offer {
    tools::Offer {
        set,
        mode,
        ..tools::Offer::default()
    }
}

#[test]
fn the_todo_note_names_the_step_in_hand() {
    let s = planned_session();
    let full = offer(Toolset::Full, WorkMode::Execute);
    for _ in 0..3 {
        assert_eq!(todo_note(&s, "read", &full), IN_HAND);
    }
    assert_eq!(todo_note(&s, "todo_write", &full), "");
    for t in &mut s.lock().doc.todos {
        t.status = "completed".into();
    }
    assert_eq!(todo_note(&s, "read", &full), "");
}

#[test]
fn the_todo_note_follows_only_its_own_request() {
    let s = planned_session();
    let full = offer(Toolset::Full, WorkMode::Execute);
    assert_ne!(todo_note(&s, "read", &full), "");
    s.lock().append(entry("user", "what is in the file"));
    assert_eq!(todo_note(&s, "read", &full), "");
}

#[test]
fn the_todo_note_names_only_a_tool_the_turn_runs() {
    let s = planned_session();
    let note = |set, mode| todo_note(&s, "bash", &offer(set, mode));
    assert_eq!(note(Toolset::Full, WorkMode::Plan), "");
    assert_eq!(note(Toolset::Minimal, WorkMode::Execute), "");
    assert_ne!(note(Toolset::Full, WorkMode::Execute), "");
}

/// What every recorded request sent for one tool result, oldest first.
fn sent_for(h: &Harness, id: &str) -> Vec<String> {
    let bodies = h.replay.bodies();
    let all = bodies.iter().flat_map(messages);
    all.filter(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .map(|m| content(&m))
        .collect()
}

#[test]
fn the_todo_note_rides_beside_the_result() {
    let plain = "stream_plain.txt";
    let h = Harness::new(&["stream_todos.txt", "stream_read.txt", plain, plain]);
    let s = h.session();
    h.turn(&s, "plan the work");
    h.turn(&s, "and now");
    h.settle();
    let mut results = tool_entries(&s).into_iter();
    let read = results.find(|e| e.tool_name == "read").expect("a read");
    assert_eq!(read.todo_note, IN_HAND);
    assert!(!read.content.contains("In hand"));
    for e in h.rec.of_type("tool_output") {
        if text(&e, "id") == read.tool_call_id {
            assert!(!text(&e, "output").contains("In hand"));
        }
    }
    let sent = sent_for(&h, &read.tool_call_id);
    assert!(sent.len() >= 2, "{sent:?}");
    let want = format!("{}\n\n{IN_HAND}", read.content);
    assert!(sent.iter().all(|c| *c == want), "{sent:?}");
}

#[test]
fn the_todo_note_stops_with_the_request_that_set_the_plan() {
    let (read, plain) = ("stream_read.txt", "stream_plain.txt");
    let h = Harness::new(&["stream_todos.txt", read, plain, read, plain]);
    let s = h.session();
    h.turn(&s, "plan the work");
    h.turn(&s, "what is in the file");
    assert_eq!(s.lock().doc.todos.len(), 3);
    let results = tool_entries(&s).into_iter();
    let reads: Vec<Entry> = results.filter(|e| e.tool_name == "read").collect();
    assert_eq!(reads.len(), 2);
    assert!(!reads[0].todo_note.is_empty() && reads[1].todo_note.is_empty());
}

#[test]
fn an_attachment_reaches_the_prompt() {
    let h = Harness::new(&["stream_plain.txt", "stream_plain.txt"]);
    let s = h.session();
    let path = h.home.path("notes.md");
    std::fs::write(&path, "the plan is to ship").expect("a file");
    let files = std::slice::from_ref(&path);
    h.engine.send(&s.id, "read this", files).expect("sent");
    wait_idle(&s);
    let first = entries(&s)[0].clone();
    assert_eq!(first.attachments.len(), 1);
    assert_eq!(first.attachments[0].path, path);
    assert_eq!(first.content, "read this");
    let user = messages(&h.replay.body(0)).pop().expect("a message");
    assert!(content(&user).contains("the plan is to ship"));
    assert!(content(&user).contains(&path));

    let gone = h.home.path("gone.md");
    assert!(h.engine.send(&s.id, "and this", &[gone]).is_err());
    assert!(!entries(&s).iter().any(|e| e.content == "and this"));
}

/// A session and a picture written beside it.
fn with_picture(h: &Harness) -> (Arc<Session>, String) {
    let s = h.session();
    let png = format!("{}/shot.png", h.project);
    std::fs::write(&png, one_pixel_png()).expect("a file");
    (s, png)
}

#[test]
fn an_image_alone_has_no_text_part() {
    let h = Harness::new(&["stream_plain.txt", "stream_plain.txt"]);
    let (s, png) = with_picture(&h);
    h.engine.send(&s.id, "", &[png]).expect("sent");
    wait_idle(&s);
    let user = messages(&h.replay.body(0)).pop().expect("a message");
    let parts = user["content"].as_array().cloned().unwrap_or_default();
    assert_eq!(parts.len(), 1, "{user}");
    assert_eq!(parts[0]["type"], json!("image_url"));
}

#[test]
fn an_image_reaches_the_prompt_as_parts() {
    let h = Harness::new(&["stream_plain.txt", "stream_plain.txt"]);
    let (s, png) = with_picture(&h);
    h.engine.send(&s.id, "what is this", &[png]).expect("sent");
    wait_idle(&s);
    let att = entries(&s)[0].attachments.clone();
    assert_eq!(att.len(), 1);
    assert_eq!(att[0].kind, "image");
    assert!(!att[0].file.is_empty() && att[0].content.is_empty());
    let stored = h.files.read(&att[0].file).expect("stored");
    assert_eq!(stored.len() as i64, att[0].bytes);
    let user = messages(&h.replay.body(0)).pop().expect("a message");
    let words = json!({"type": "text", "text": "what is this"});
    assert_eq!(user["content"][0], words);
    assert_eq!(user["content"][1]["type"], json!("image_url"));
    let url = user["content"][1]["image_url"]["url"]
        .as_str()
        .unwrap_or_default();
    assert!(url.starts_with("data:image/png;base64,"), "{url}");

    h.stop(&s);
    h.settle();
    h.engine.delete(&s.id).expect("deleted");
    assert!(h.files.read(&att[0].file).is_err());
}

#[test]
fn read_image_sends_the_picture_it_read() {
    let plain = "stream_plain.txt";
    let h = Harness::new(&["stream_read_image.txt", plain, plain]);
    let (s, png) = with_picture(&h);
    h.turn(&s, "look at it");
    let tool = tool_entries(&s).pop().expect("a result");
    assert_eq!(tool.attachments.len(), 1);
    assert_eq!(tool.meta["image"], json!(tool.attachments[0].file));
    assert!(tool.content.contains("shot.png, PNG"), "{}", tool.content);
    std::fs::write(png, "not an image").expect("a file");
    let last = messages(&h.replay.body(1)).pop().expect("a message");
    assert_eq!(last["role"], json!("tool"));
    assert_eq!(last["tool_call_id"], json!("call_i"));
    let want = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJ";
    assert_eq!(last["content"][1]["image_url"]["url"], json!(want));
}

#[test]
fn a_refused_image_is_a_tool_error() {
    let plain = "stream_plain.txt";
    let h = Harness::new(&["stream_read_image.txt", plain, plain]);
    h.replay.set(|r| r.no_vision = true);
    let (s, _) = with_picture(&h);
    h.turn(&s, "look at it");
    let tool = tool_entries(&s).pop().expect("a result");
    assert!(tool.attachments.is_empty());
    assert_eq!(tool.meta.get("error"), Some(&json!(true)));
    assert!(
        tool.content.contains("shot.png was not sent"),
        "{}",
        tool.content
    );
    assert!(tool.content.contains("Vision is disabled"));
    assert_eq!(last_entry(&s).kind, "assistant");
    assert_eq!(h.replay.count(), 3);
    assert!(!super::replay::carries(&h.replay.body(2), "image_url"));
}

#[test]
fn a_rate_limit_retries_the_same_request() {
    let h = Harness::new(&["stream_read_image.txt", "stream_plain.txt"]);
    h.replay.set(|r| r.busy = vec![1]);
    let (s, _) = with_picture(&h);
    h.turn(&s, "look at it");
    assert!(tool_entries(&s).iter().all(|e| e.attachments.len() == 1));
    assert_eq!(last_entry(&s).kind, "assistant");
    assert_eq!(h.replay.count(), 3);
    assert!(super::replay::carries(&h.replay.body(2), "image_url"));
}

#[test]
fn the_title_is_asked_for_before_the_first_reply() {
    let h = Harness::new(&["stream_plain.txt", "stream_plain.txt"]);
    let s = h.session();
    h.turn(&s, "what is in this project");
    assert_eq!(s.lock().doc.title, "Read the project layout");
    assert!(!s.lock().doc.named);

    let titles = locked(&h.replay.state).titles.clone();
    assert_eq!(titles.len(), 1);
    let turn = h.replay.body(0);
    let msgs = messages(&titles[0]);
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0], messages(&turn)[0]);
    for k in ["tools", "reasoning_budget", "chat_template_kwargs"] {
        assert_eq!(titles[0].get(k), turn.get(k), "{k}");
    }
    assert_eq!(msgs[1]["role"], json!("user"));
    assert!(content(&msgs[1]).contains("Six words or fewer"));
    assert!(content(&msgs[1]).contains("what is in this project"));

    h.engine.rename(&s.id, "Mine").expect("renamed");
    h.turn(&s, "and now");
    assert_eq!(s.lock().doc.title, "Mine");
    assert!(s.lock().doc.named);
    assert_eq!(locked(&h.replay.state).titles.len(), 1);
    assert_eq!(h.replay.count(), 2);
}

fn minimal_brief() -> Brief {
    let mut brief = top_brief();
    brief.offer.set = Toolset::Minimal;
    brief
}

/// The length of the system message a brief renders, dated today.
fn system_chars(h: &Harness, s: &Session, brief: &Brief) -> i64 {
    let (y, mo, d, ..) = gostd::Time::now().civil();
    let date = format!("{y:04}-{mo:02}-{d:02}");
    let agent = h.agent();
    let message = s.lock().system_message(&agent, &date, brief);
    message.content.len() as i64
}

#[test]
fn the_breakdown_is_estimated_from_the_prompt() {
    let h = Harness::new(&["stream_plain.txt", "stream_title.txt"]);
    h.configure(|c| c.toolset = Toolset::Minimal);
    let s = h.session();
    h.turn(&s, "what is in this project");
    assert_eq!(h.replay.order(), ["title", "chat"]);
    let base = system_chars(&h, &s, &minimal_brief());
    let schemas = gojson::to_vec(&tools::schemas(&minimal_brief().offer));
    let schemas = schemas.expect("schemas").len() as i64;
    let parts = s.lock().breakdown().expect("a breakdown");
    assert_eq!(parts.system, base / 4);
    assert_eq!(parts.rules, 0);
    assert_eq!(parts.tools, schemas / 4);
    assert_eq!(parts.messages, 3950 + 48 - parts.system - parts.tools);
}

#[test]
fn a_turn_keeps_the_agent_it_started_with() {
    let h = Harness::new(&["stream_tool.txt", "stream_plain.txt"]);
    h.configure(|c| c.mode = Mode::Full);
    let s = h.session();
    let gate = h.replay.hold("Alpha-12B");
    h.send(&s, "list");
    wait_state(&s, TurnState::Streaming);
    h.set_agent(|a| a.model = "Delta3.8-27B Q5".into());
    gate.release();
    wait_idle(&s);
    assert!(h.replay.count() >= 2);
    assert!(h.replay.bodies().iter().all(|b| b["model"] == "Alpha-12B"));
}

#[test]
fn sampling_and_instructions_reach_the_request() {
    let h = Harness::new(&["stream_plain.txt"]);
    h.set_agent(|a| {
        (a.temperature, a.top_p) = (Some(0.35), Some(0.9));
        a.instructions = "Answer in Latin.".into();
    });
    let s = h.session();
    h.turn(&s, "hello");
    let body = h.replay.body(0);
    assert_eq!(body["temperature"], json!(0.35));
    assert_eq!(body["top_p"], json!(0.9));
    let system = content(&messages(&body)[0]);
    assert!(system.ends_with("Answer in Latin."), "{system}");
    assert!(system.contains("read"));
}

const MARKER: &str = "Never use tabs.";

fn with_rules(name: &str, rules: &str, fixtures: &[&str]) -> Harness {
    let h = Harness::new(fixtures);
    std::fs::write(format!("{}/{name}", h.project), rules).expect("rules");
    h
}

fn first_system(h: &Harness) -> String {
    content(&messages(&h.replay.body(0))[0])
}

#[test]
fn project_rules_reach_the_request() {
    let h = with_rules("AGENTS.md", MARKER, &["stream_plain.txt"]);
    let s = h.session();
    h.turn(&s, "what is in this project");
    let want = format!("Rules for this project, from AGENTS.md at its root:\n{MARKER}");
    assert!(first_system(&h).contains(&want));
}

#[test]
fn project_rules_are_read_in_any_case() {
    let h = with_rules("agents.md", MARKER, &["stream_plain.txt"]);
    let s = h.session();
    h.turn(&s, "hello");
    let system = first_system(&h);
    assert!(system.contains(MARKER));
    assert!(system.contains("Rules for this project, from agents.md at its root:"));
}

fn rules_brief(rules: &str) -> Brief {
    let mut brief = minimal_brief();
    brief.rules = rules.into();
    brief.rules_name = "AGENTS.md".into();
    brief
}

#[test]
fn the_breakdown_includes_project_rules_and_follows_the_file() {
    let plain = "stream_plain.txt";
    let h = with_rules("AGENTS.md", MARKER, &[plain, plain]);
    h.configure(|c| c.toolset = Toolset::Minimal);
    let s = h.session();
    h.turn(&s, "one");
    let first = s.lock().breakdown().expect("a breakdown");
    let base = system_chars(&h, &s, &minimal_brief());
    let ruled = system_chars(&h, &s, &rules_brief(MARKER));
    assert_eq!(first.rules, (ruled - base) / 4);
    assert!(first.rules > 0);
    let fixed = first.system + first.rules + first.tools;
    assert_eq!(first.messages, 3950 + 48 - fixed);

    let grown = format!("{MARKER}\nAnd never use semicolons.");
    std::fs::write(format!("{}/AGENTS.md", h.project), &grown).expect("rules");
    h.turn(&s, "two");
    let second = s.lock().breakdown().expect("a breakdown");
    let ruled = system_chars(&h, &s, &rules_brief(&grown));
    assert_eq!(second.rules, (ruled - base) / 4);
    assert!(second.rules >= first.rules);
}

#[test]
fn project_rules_over_the_limit_are_left_out_and_noted_once() {
    let big = "x ".repeat((tools::MAX_ATTACHMENT as usize + 2048) / 2);
    let plain = "stream_plain.txt";
    let h = with_rules("AGENTS.md", &big, &[plain, plain]);
    h.configure(|c| c.toolset = Toolset::Minimal);
    let s = h.session();
    h.turn(&s, "what is in this project");
    h.turn(&s, "and again");
    assert!(!first_system(&h).contains("Rules for this project"));
    let want = "AGENTS.md is 258 kb, the limit is 256 kb: it is not in the prompt";
    let notes = of_kind(&s, "status").into_iter();
    let about: Vec<Entry> = notes.filter(|e| e.content.contains("AGENTS.md")).collect();
    assert_eq!(about.len(), 1, "{about:?}");
    assert_eq!(about[0].content, want);
    assert_eq!(s.lock().breakdown().map(|p| p.rules), Some(0));
}

#[test]
fn forgetting_an_agent_drops_what_was_read_from_it() {
    let h = Harness::new(&[]);
    let s = h.session();
    {
        let mut inner = s.lock();
        inner.doc.n_ctx = 131072;
        inner.doc.n_ctx_source = "props".into();
        inner.prepared = true;
        let mut answered = entry("assistant", "answered");
        answered.usage = reported(100, 20);
        inner.append(answered);
    }
    h.engine.forget("agt_someone_else");
    assert_eq!(s.lock().doc.n_ctx_source, "props");
    h.engine.forget(&h.agent().id);
    let inner = s.lock();
    assert!(inner.doc.n_ctx_source.is_empty() && !inner.caps.known);
    assert!(inner.last_measured().is_some());
}

#[test]
fn reads_in_one_reply_run_together() {
    let plain = "stream_plain.txt";
    let h = Harness::new(&["stream_two_reads.txt", plain, plain]);
    std::fs::write(format!("{}/other.txt", h.project), "other contents\n").expect("a file");
    let s = h.session();
    h.turn(&s, "read both");
    h.settle();
    let got = tool_entries(&s);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].tool_call_id, "call_0");
    assert_eq!(got[1].tool_call_id, "call_1");
    assert!(got[0].content.contains("one"));
    assert!(got[1].content.contains("other contents"));
    assert_eq!(h.rec.of_type("tool_start").len(), 2);
    assert_eq!(h.rec.of_type("tool_output").len(), 2);
}

#[test]
fn an_empty_tool_result_is_not_sent_empty() {
    let h = Harness::new(&[]);
    let s = h.session();
    let mut inner = s.lock();
    let mut asked = entry("assistant", "");
    asked.tool_calls = vec![call("call_1", "bash", "{}")];
    inner.append(asked);
    let mut result = entry("tool", "");
    result.tool_call_id = "call_1".into();
    result.tool_name = "bash".into();
    inner.append(result);
    let msgs = prompt(&inner, &Default::default());
    assert_eq!(msgs.last().map(|m| m.content.as_str()), Some("(no output)"));
}

#[test]
fn a_read_is_permitted_on_the_path_it_runs_on() {
    let cases: [(&str, &[&str]); 2] = [
        ("stream_read.txt", &["file.txt"]),
        ("stream_two_reads.txt", &["file.txt", "other.txt"]),
    ];
    for (name, paths) in cases {
        let h = Harness::new(&[name, "stream_plain.txt"]);
        h.replay.rewrite(r#"{\"pat"#, r#"{\"text\":[],\"pat"#);
        for path in paths {
            let body = format!("Content of {path}");
            std::fs::write(format!("{}/{path}", h.project), body).expect("a file");
        }
        let s = h.session();
        h.turn(&s, "Read the files");
        h.settle();
        let reads = tool_entries(&s);
        assert_eq!(reads.len(), paths.len());
        for (e, path) in reads.iter().zip(paths) {
            let permitted = e.permission.as_ref().map(|p| p.path.as_str());
            assert_eq!(permitted, Some(*path));
            assert!(e.content.contains(&format!("Content of {path}")));
        }
        let events: Vec<&str> = h
            .rec
            .all()
            .into_iter()
            .map(|(_, e)| e.kind)
            .filter(|k| *k == "tool_start" || *k == "tool_output")
            .collect();
        let started = vec!["tool_start"; paths.len()];
        let ended = vec!["tool_output"; paths.len()];
        assert_eq!(events, [started, ended].concat());
    }
}

#[test]
fn a_malformed_read_gets_no_permission() {
    let h = Harness::new(&["stream_two_reads.txt", "stream_plain.txt"]);
    h.replay
        .rewrite(r#"other.txt\"}"#, r#"other.txt\",\"offset\":false}"#);
    let s = h.session();
    h.turn(&s, "Read the files");
    h.settle();
    let started = h.rec.of_type("tool_start");
    assert_eq!(started.len(), 1);
    assert_eq!(text(&started[0], "id"), "call_0");
    let mut results = tool_entries(&s).into_iter();
    let refused = results
        .find(|e| e.tool_call_id == "call_1")
        .expect("a result");
    assert!(refused.permission.is_none());
    assert_eq!(refused.meta.get("error"), Some(&json!(true)));
    assert!(refused.content.contains("offset"));
}

#[test]
fn the_record_of_a_reply_goes_back_with_it() {
    let h = Harness::new(&[]);
    let s = h.session();
    let record = r#"{"protocol":"anthropic","content":[]}"#;
    let mut inner = s.lock();
    inner.append(entry("user", "hi"));
    let mut answered = entry("assistant", "hello");
    let raw = serde_json::value::RawValue::from_string(record.to_owned());
    answered.replay = gostd::Raw::from(raw.expect("a record"));
    inner.append(answered);
    let mut agent = h.agent();
    let kept = prompt(&inner, &agent).pop().expect("a message");
    assert_eq!(kept.replay.get(), record);
    agent.preserve_reasoning = false;
    let dropped = prompt(&inner, &agent).pop().expect("a message");
    assert!(!dropped.replay.is_some());
}

/// Runs a plan turn to its approval and through the execute reply after it.
pub(super) fn approve_plan(h: &Harness, s: &Session) {
    h.engine.set_mode(&s.id, WorkMode::Plan).expect("plan mode");
    h.send(s, &earlier());
    let question = h.wait_question(s);
    let first = crate::Answer {
        options: vec![0],
        ..Default::default()
    };
    h.engine.answer(&question.id, first).expect("answered");
    wait_idle(s);
}

/// A history long enough to be worth compacting.
pub(super) fn earlier() -> String {
    "Earlier work. ".repeat(300)
}
