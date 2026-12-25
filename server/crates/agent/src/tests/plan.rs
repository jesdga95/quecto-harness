//! Plan mode, its draft and its approval.

use super::agent::{earlier, last_entry, tool_entries};
use super::delegate::launcher;
use super::*;
use crate::Answer;
use crate::plan::{AssignmentArg, check_execution, missing, render_plan};
use config::{Effort, Toolset, WorkMode};
use serde_json::json;
use store::{Assignment, Plan};

const PLAIN: &str = "stream_plain.txt";

fn sent_tools(body: &Value) -> Vec<String> {
    let list = body["tools"].as_array().into_iter().flatten();
    list.map(|t| {
        t["function"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    })
    .collect()
}

fn system_of(body: &Value) -> String {
    messages(body).first().map(content).unwrap_or_default()
}

fn users_of(body: &Value) -> Vec<String> {
    let all = messages(body).into_iter();
    all.filter(|m| m["role"] == "user")
        .map(|m| content(&m))
        .collect()
}

fn answer(h: &Harness, id: &str, option: i64, text: &str) {
    let given = Answer {
        options: vec![option],
        text: text.into(),
    };
    h.engine.answer(id, given).expect("answered");
}

fn set_mode(h: &Harness, s: &Session, mode: WorkMode) {
    h.engine.set_mode(&s.id, mode).expect("a mode");
}

fn result_of(s: &Session, tool: &str) -> Entry {
    let mut all = tool_entries(s).into_iter();
    all.rfind(|e| e.tool_name == tool).expect("a result")
}

#[test]
fn a_plan_is_revised_then_approved_and_carried_out() {
    let (write, exit) = ("stream_write_plan.txt", "stream_exit_plan_mode.txt");
    let h = Harness::new(&[write, exit, write, exit, PLAIN, PLAIN, PLAIN]);
    let s = h.session();
    set_mode(&h, &s, WorkMode::Plan);
    h.send(&s, "cache the list");

    let first = h.wait_question(&s);
    assert_eq!(first.question, "Cache the list");
    assert_eq!(first.options.len(), 2);
    let body = h.replay.body(0);
    let got = sent_tools(&body);
    assert!(got.iter().any(|n| n == "exit_plan_mode") && got.iter().any(|n| n == "write_plan"));
    assert!(!system_of(&body).contains("plan mode"));
    let users = users_of(&body);
    assert!(
        users[0].contains("now in plan mode") && users[0].ends_with("cache the list"),
        "{users:?}"
    );

    answer(&h, &first.id, 1, "add a test");
    until("a second card", || {
        h.engine
            .pending_question(&s.id)
            .is_some_and(|q| q.id != first.id)
    });
    let second = h.wait_question(&s);
    answer(&h, &second.id, 0, "");
    wait_idle(&s);
    h.settle();

    let results: Vec<String> = tool_entries(&s)
        .into_iter()
        .filter(|e| e.tool_name == "exit_plan_mode")
        .map(|e| e.content)
        .collect();
    assert_eq!(results, ["not approved: add a test", "approved"]);
    let doc = s.lock().doc.clone();
    assert_eq!(doc.mode, WorkMode::Execute);
    let plan = doc.plan.clone().expect("a plan");
    assert_eq!(plan.title, "Cache the list");
    assert_eq!(plan.steps.as_ref().map(Vec::len), Some(2));
    assert_eq!(doc.todos.len(), 2);
    assert_eq!(doc.todos[0].status, "in_progress");
    assert_eq!(doc.todos[1].content, "Test it");

    let kickoffs: Vec<&Entry> = doc
        .entries
        .iter()
        .filter(|e| e.kind == "user" && e.meta.get("kickoff") == Some(&json!(true)))
        .collect();
    assert_eq!(kickoffs.len(), 1);
    let workers = plan.execution.iter().flatten().any(|a| a.agent > 0);
    let want = prompts::plan_approved("Cache the list", &render_plan(&plan), workers);
    assert_eq!(kickoffs[0].content, want);
    assert_eq!(kickoffs[0].meta.get("mode"), Some(&json!("execute")));
    let modes = h.rec.of_type("mode").into_iter();
    assert_eq!(
        modes.filter(|e| field(e, "kickoff") == json!(true)).count(),
        1
    );
    assert_eq!(
        doc.draft.as_ref().map(|d| d.migration.as_str()),
        Some("None")
    );
    assert_eq!(h.rec.of_type("plan_draft").len(), 2);
    assert_eq!(h.replay.count(), 7);
    let exec = h.replay.body(4);
    assert_eq!(sent_tools(&exec), got);
    assert_eq!(system_of(&exec), system_of(&body));
    let kickoff = users_of(&exec).pop().expect("a message");
    for part in [
        "plan mode is over",
        "Plan: Cache the list",
        "Migration: None",
    ] {
        assert!(kickoff.contains(part), "{kickoff}");
    }
}

#[test]
fn plan_mode_answers_a_write_it_did_not_send() {
    let h = Harness::new(&["stream_write.txt", PLAIN]);
    let s = h.session();
    set_mode(&h, &s, WorkMode::Plan);
    h.turn(&s, "write it");
    let result = result_of(&s, "write");
    assert_eq!(result.content, "write is not available in plan mode");
    assert!(result.permission.is_none());
    assert!(!std::path::Path::new(&format!("{}/out.txt", h.project)).exists());
}

fn titled(title: &str) -> Plan {
    Plan {
        title: title.into(),
        steps: Some(vec!["one".into()]),
        ..Plan::default()
    }
}

#[test]
fn a_picked_mode_drops_the_plan_and_an_unknown_one_is_refused() {
    let h = Harness::new(&[]);
    let s = h.session();
    let bad = h.engine.set_mode(&s.id, WorkMode::from("design"));
    assert_eq!(bad, Err(crate::error::bad_mode()));
    assert_eq!(s.lock().doc.mode, WorkMode::Execute);
    {
        let mut inner = s.lock();
        inner.doc.plan = Some(titled("T"));
        inner.doc.draft = Some(titled("T"));
    }
    set_mode(&h, &s, WorkMode::Plan);
    let inner = s.lock();
    assert!(inner.doc.plan.is_none() && inner.doc.draft.is_none());
}

#[test]
fn plan_mode_needs_the_plan_tools() {
    let h = Harness::new(&[]);
    h.configure(|c| c.toolset = Toolset::Minimal);
    let s = h.session();
    let refused = h
        .engine
        .set_mode(&s.id, WorkMode::Plan)
        .expect_err("refused");
    assert!(refused.message.contains("minimal"), "{refused}");
    assert_eq!(s.lock().doc.mode, WorkMode::Execute);
}

#[test]
fn a_session_keeps_the_toolset_it_was_created_with() {
    let h = Harness::new(&[PLAIN]);
    let s = h.session();
    h.configure(|c| c.toolset = Toolset::Minimal);
    h.turn(&s, "go");
    let sent = sent_tools(&h.replay.last_body());
    assert!(sent.iter().any(|n| n == "grep"), "{sent:?}");
    set_mode(&h, &s, WorkMode::Plan);
    assert_eq!(h.session().lock().doc.toolset, Toolset::Minimal);
}

#[test]
fn write_plan_merges_sections() {
    let h = Harness::new(&[]);
    let s = h.session();
    assert!(h.engine.write_plan(&s, "{}").is_err());
    let res = h
        .engine
        .write_plan(&s, r#"{"title":" T ","steps":[" one ",""],"extra":1}"#);
    let res = res.expect("written");
    assert!(res.output.contains("wrote title, steps"), "{}", res.output);
    let empty = "still empty: goal, code, tests, validation, migration, risks, execution";
    assert!(res.output.contains(empty), "{}", res.output);
    let rest = r#"{"goal":"g","code":["c"],"tests":["t"],"validation":["v"],"migration":"None","risks":["r"],"execution":[{"agent":0,"label":"Whole change","goal":"All of it in a.go"}]}"#;
    let res = h.engine.write_plan(&s, rest).expect("written");
    assert!(res.output.contains("call exit_plan_mode"), "{}", res.output);
    let draft = s.lock().doc.draft.clone().expect("a draft");
    assert_eq!((draft.title.as_str(), draft.goal.as_str()), ("T", "g"));
    assert_eq!(draft.steps, Some(vec!["one".to_owned()]));
    assert!(h.engine.write_plan(&s, "{").is_err());
}

#[test]
fn an_incomplete_draft_is_not_submitted() {
    let h = Harness::new(&["stream_exit_plan_mode.txt", PLAIN]);
    let s = h.session();
    set_mode(&h, &s, WorkMode::Plan);
    h.turn(&s, "plan it");
    assert!(
        result_of(&s, "exit_plan_mode")
            .content
            .contains("there is no draft")
    );
    let one = |text: &str| Some(vec![text.to_owned()]);
    let full = Plan {
        title: "T".into(),
        goal: "g".into(),
        code: one("c"),
        tests: one("t"),
        validation: one("v"),
        migration: "None".into(),
        risks: one("r"),
        steps: one("s"),
        execution: Some(vec![Assignment {
            agent: 0,
            label: "l".into(),
            goal: "g".into(),
        }]),
        ..Plan::default()
    };
    assert!(missing(&full).is_empty());
    let bare = Plan {
        title: "T".into(),
        ..Plan::default()
    };
    assert_eq!(
        missing(&bare),
        [
            "goal",
            "code",
            "tests",
            "validation",
            "migration",
            "risks",
            "steps",
            "execution"
        ]
    );
}

#[test]
fn a_subagent_keeps_its_launchers_mode() {
    let (h, _) = launcher();
    let doc = store::Session {
        id: "sess_kid".into(),
        parent: "sess_top".into(),
        project: h.project.clone(),
        agent: h.agent().id,
        mode: WorkMode::Plan,
        toolset: Toolset::Full,
        ..store::Session::default()
    };
    let child = Session::new(doc);
    let b = h
        .engine
        .brief_for(&CancellationToken::new(), &child, &h.cfg.config());
    let names = tools::names(&b.offer);
    assert_eq!(b.offer.mode, WorkMode::Plan);
    assert!(
        !names.contains(&"exit_plan_mode") && !names.contains(&"write_plan"),
        "{names:?}"
    );
    assert!(!b.offer.in_mode("write"));
}

fn planning(ask: bool, search: bool) -> Brief {
    Brief {
        offer: tools::Offer {
            mode: WorkMode::Plan,
            ask,
            search,
            ..tools::Offer::default()
        },
        ..Brief::default()
    }
}

fn blank() -> Session {
    Session::new(store::Session {
        id: "sess_carry".into(),
        toolset: Toolset::Full,
        ..store::Session::default()
    })
}

fn sent_in(kind: &str, text: &str, mode: &str) -> Entry {
    let mut e = entry(kind, text);
    e.meta.insert("mode".into(), json!(mode));
    e
}

#[test]
fn a_compaction_carries_the_mode_and_the_plan() {
    let s = blank();
    let mut inner = s.lock();
    let b = planning(true, false);
    inner.append(sent_in("user", "plan it", "plan"));
    assert_eq!(inner.mode_at(0, false), WorkMode::Plan);
    assert!(
        inner
            .carry_for(&WorkMode::Plan, &b, 0, false)
            .contains("now in plan mode")
    );
    inner.doc.plan = Some(titled("Cache the list"));
    let mut approved = sent_in("user", "approved", "execute");
    approved.meta.insert("kickoff".into(), json!(true));
    let at = inner.append(approved);
    let kickoff = inner.doc.entries.0[at].seq;
    assert_eq!(inner.mode_at(0, false), WorkMode::Execute);
    assert!(
        inner
            .carry_for(&WorkMode::Execute, &b, 0, false)
            .contains("Plan: Cache the list")
    );
    assert_eq!(inner.carry_for(&WorkMode::Execute, &b, kickoff, true), "");
}

/// A session whose history was summarised, with the meta the summary kept.
fn compacted_in_plan(meta: &[(&str, &str)]) -> Session {
    let s = blank();
    let mut inner = s.lock();
    let mut first = sent_in("user", "plan it", "plan");
    first.in_context = false;
    inner.append(first);
    let mut summary = entry("compaction", "Read the code.");
    for (k, v) in meta {
        summary.meta.insert((*k).to_owned(), json!(v));
    }
    inner.append(summary);
    drop(inner);
    s
}

fn sent(s: &Session, b: &Brief) -> Vec<llm::Message> {
    let inner = s.lock();
    let end = inner.doc.entries.len();
    inner.context_messages(&Agent::default(), "", b, &Default::default(), end)
}

#[test]
fn compacted_plan_rules_follow_the_turn() {
    let stale = "STORED RULES";
    let (with, without) = (planning(true, true), planning(true, false));
    let s = compacted_in_plan(&[("mode", "plan"), ("carry", stale)]);
    let (on, off) = (
        sent(&s, &with)[1].content.clone(),
        sent(&s, &without)[1].content.clone(),
    );
    assert!(!on.contains(stale) && !off.contains(stale), "{on}");
    assert!(
        on.contains("now in plan mode") && on.contains("web_search"),
        "{on}"
    );
    assert!(!off.contains("web_search"), "{off}");
    assert_eq!(sent(&s, &with)[1].content, on);
    let old = compacted_in_plan(&[("carry", stale)]);
    assert!(sent(&old, &with)[1].content.contains(stale));
}

#[test]
fn an_approval_after_a_compaction_keeps_the_prefix() {
    let mut b = planning(true, true);
    let s = compacted_in_plan(&[("mode", "plan")]);
    s.lock().append(sent_in("user", "and the tests", "plan"));
    let before = sent(&s, &b);
    let plan = titled("Cache the list");
    {
        let mut inner = s.lock();
        inner.doc.plan = Some(plan.clone());
        inner.doc.mode = WorkMode::Execute;
        let text = prompts::plan_approved(&plan.title, &render_plan(&plan), false);
        let mut approved = sent_in("user", &text, "execute");
        approved.meta.insert("kickoff".into(), json!(true));
        inner.append(approved);
    }
    b.offer.mode = WorkMode::Execute;
    let after = sent(&s, &b);
    assert_eq!(after.len(), before.len() + 1);
    // The system message names the tools of its mode, so the messages after it
    // are what the approval must leave alone.
    for (old, new) in before.iter().zip(&after).skip(1) {
        assert_eq!(old.content, new.content);
    }
    let rendered = render_plan(&plan);
    let found: usize = after
        .iter()
        .map(|m| m.content.matches(&rendered).count())
        .sum();
    assert_eq!(found, 1);
}

#[test]
fn a_sessions_effort_replaces_the_agents() {
    let h = Harness::new(&[PLAIN]);
    let s = h.session_with("Delta3.8-27B Q5");
    assert!(h.engine.set_effort(&s.id, Effort::from("huge")).is_err());
    h.engine.set_effort(&s.id, Effort::Low).expect("set");
    h.turn(&s, "hello");
    assert_eq!(h.replay.body(0)["reasoning_effort"], json!("low"));
    let cfg = h.cfg.config();
    let agent = cfg.agent_by_id(&h.agent().id).expect("the agent");
    assert_eq!(agent.effort, Effort::Medium);
    let mine = h.agent().id;
    let mut inner = s.lock();
    inner.repoint(&mine, "Other-7B");
    assert_eq!(inner.doc.effort, Effort::Low);
    inner.repoint("another-agent", "Other-7B");
    assert_eq!(inner.doc.effort.as_str(), "");
}

#[test]
fn a_plan_compaction_sends_rules_rendered_on_the_request() {
    let h = Harness::new(&[PLAIN, "stream_summary.txt", PLAIN, PLAIN]);
    let search = |paused: bool| {
        h.configure(|c| {
            c.search.provider = "exa".into();
            c.search.paused = paused;
            c.search.accounts = vec![config::SearchAccount {
                name: "exa".into(),
                url: String::new(),
                key: "test".into(),
            }];
        });
    };
    search(false);
    let s = h.session();
    set_mode(&h, &s, WorkMode::Plan);
    h.turn(&s, &earlier());
    h.engine.compact(&s.id).expect("compacting");
    wait_idle(&s);
    let summary = of_kind(&s, "compaction").pop().expect("a compaction");
    assert_eq!(summary.meta["mode"], json!("plan"));
    assert!(
        summary.meta["carry"]
            .as_str()
            .is_some_and(|c| c.contains("web_search"))
    );
    search(true);
    h.turn(&s, "and the tests");
    h.turn(&s, "and the docs");
    let summary_in = |req: usize| {
        let all = messages(&h.replay.body(req)).into_iter();
        let mut found = all.map(|m| content(&m));
        found
            .find(|c| c.contains("Summary of earlier work:"))
            .expect("a summary")
    };
    let (first, second) = (summary_in(2), summary_in(3));
    assert!(
        first.contains("now in plan mode") && !first.contains("web_search"),
        "{first}"
    );
    assert_eq!(first, second);
    assert_eq!(last_entry(&s).kind, "assistant");
}

#[test]
fn assignments_are_checked() {
    let arg = |agent: i64, label: &str, goal: &str| AssignmentArg {
        agent,
        label: label.into(),
        goal: goal.into(),
    };
    let got = check_execution(&[arg(1, " Sky ", " sky "), arg(0, "Glue", "glue")], 3);
    let got = got.expect("accepted");
    assert_eq!(got[0].agent, 0);
    assert_eq!(
        (got[1].goal.as_str(), got[1].label.as_str()),
        ("sky", "Sky")
    );
    for (want, list) in [
        ("outside 0 to 2", vec![arg(3, "l", "g")]),
        ("two entries", vec![arg(1, "l", "g"), arg(1, "l", "h")]),
        ("needs a goal", vec![arg(0, "l", "")]),
        ("needs a label", vec![arg(0, "", "g")]),
    ] {
        let error = check_execution(&list, 3).expect_err(want);
        assert!(error.contains(want), "{error}");
    }
    let error = check_execution(&[arg(1, "l", "g")], 1).expect_err("one slot");
    assert!(error.contains("all the work is agent 0's"), "{error}");
}
