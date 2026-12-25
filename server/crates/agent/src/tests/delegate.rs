//! Subagents and the messages between agents.

use super::agent::{approve_plan, call, last_entry, once, tool_entries};
use super::*;
use crate::brief::{Brief, role};
use crate::delegate::{answer_of, find_agent, waits};
use config::{Config, Mode, Toolset};
use serde_json::json;

/// A harness with a second agent the first one may hand work to. The two answer
/// on different models, so each has its own scripts.
pub(super) fn launcher() -> (Harness, Agent) {
    let h = Harness::new(&[]);
    let reviewer = h.add_agent("Reviewer", &h.url, "Beta-30B");
    h.set_agent(|a| a.calls = vec![reviewer.id.clone()]);
    (h, reviewer)
}

const PLAIN: &str = "stream_plain.txt";
const ALPHA: &str = "Alpha-12B";
const BETA: &str = "Beta-30B";
const ANSWER: &str = "The repository has cmd, internal and web.";

/// The usual scripts: the launcher delegates and replies, the subagent answers.
fn delegating(h: &Harness) {
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &[PLAIN]);
}

pub(super) fn child_of(h: &Harness, parent: &Session) -> Arc<Session> {
    let find = || {
        let mut all = h.engine.live_sessions().into_iter();
        all.find(|s| s.parent == parent.id)
    };
    until("a subagent", || find().is_some());
    find().expect("still held")
}

/// What one tool call answered with, once it has.
fn tool_output(s: &Session, name: &str) -> String {
    let find = || tool_entries(s).into_iter().rfind(|e| e.tool_name == name);
    until(name, || find().is_some());
    find().expect("still there").content
}

fn entries_from(s: &Session, from: &str) -> Vec<Entry> {
    entries(s).into_iter().filter(|e| e.from == from).collect()
}

pub(super) fn wait_from(s: &Session, from: &str, n: usize) -> Vec<Entry> {
    until(&format!("{n} messages from {from}"), || {
        entries_from(s, from).len() >= n
    });
    entries_from(s, from)
}

fn start_delegating(h: &Harness, text: &str) -> (Arc<Session>, Arc<Session>) {
    let s = h.session();
    h.send(&s, text);
    let child = child_of(h, &s);
    (s, child)
}

/// The last system prompt and the last message from an agent one model was sent.
fn texts_for(h: &Harness, model: &str) -> (String, String) {
    let (mut system, mut message) = (String::new(), String::new());
    for body in h.replay.bodies().iter().filter(|b| b["model"] == model) {
        for m in messages(body) {
            let text = content(&m);
            if m["role"] == "system" {
                system = text;
            } else if text.starts_with("Message from ") {
                message = text;
            }
        }
    }
    (system, message)
}

fn edit(h: &Harness, id: &str, change: impl FnOnce(&mut Agent)) {
    h.cfg.update_agent(id, change).expect("an edit");
}

#[test]
fn a_background_subagent_reports_back() {
    let (h, _) = launcher();
    let gate = h.replay.hold(BETA);
    delegating(&h);
    let (s, child) = start_delegating(&h, "have the reviewer look at internal/llm");
    wait_idle(&s);
    assert_ne!(child.state(), TurnState::Idle);
    let out = tool_output(&s, "subagent");
    assert!(
        out.contains("started Reviewer") && out.contains(&child.id),
        "{out}"
    );
    let result = tool_entries(&s).pop().expect("a result");
    assert_eq!(result.meta.get("background"), Some(&json!(true)));

    gate.release();
    let got = wait_from(&s, "Reviewer", 1).remove(0);
    assert_eq!(got.content, ANSWER);
    let records = got.meta["reports"].as_array().cloned().unwrap_or_default();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["session"], json!(child.id));
    assert_eq!(records[0]["agent"], json!("Reviewer"));
    assert_eq!(records[0]["text"], json!(got.content));
    until("the report's turn", || h.replay.count() >= 4);
    wait_idle(&s);
    let (_, sent) = texts_for(&h, ALPHA);
    assert!(
        sent.contains("Message from Reviewer") && sent.contains("cmd, internal and web"),
        "{sent}"
    );
}

#[test]
fn a_child_runs_on_its_named_agent() {
    let (h, reviewer) = launcher();
    delegating(&h);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_from(&s, "Reviewer", 1);
    {
        let inner = child.lock();
        assert_eq!(
            (inner.doc.agent.clone(), inner.doc.model.as_str()),
            (reviewer.id.clone(), BETA)
        );
        assert!(inner.doc.named);
        assert_eq!(inner.doc.title, "Review internal/llm");
    }
    h.engine.set_agent();
    assert_eq!(child.lock().doc.agent, reviewer.id);
}

#[test]
fn a_child_is_offered_neither_subagent_nor_ask() {
    let (h, _) = launcher();
    delegating(&h);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_from(&s, "Reviewer", 1);
    let bodies = h.replay.bodies();
    let body = bodies
        .iter()
        .rfind(|b| b["model"] == BETA)
        .expect("a request");
    let names: Vec<String> = body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            t["function"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    for banned in ["subagent", "ask_user_question"] {
        assert!(!names.iter().any(|n| n == banned), "{banned}");
    }
    for want in ["send_message", "read", "bash"] {
        assert!(names.iter().any(|n| n == want), "{want}");
    }
    assert_eq!(child.parent, s.id);
}

#[test]
fn a_childs_message_reaches_its_launcher_and_it_still_reports() {
    let (h, _) = launcher();
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN, PLAIN]);
    h.replay.for_model(BETA, &["stream_send_parent.txt", PLAIN]);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_from(&s, "Reviewer", 2);
    wait_idle(&child);
    wait_idle(&s);
    let said = entries_from(&s, "Reviewer");
    assert_eq!(said.len(), 2);
    assert!(
        said[0].content.contains("which package did you mean"),
        "{}",
        said[0].content
    );
    assert!(!said[0].meta.contains_key("reports"));
    assert!(said[1].meta.contains_key("reports"));
    assert!(said[1].content.contains("has cmd, internal and web"));
    assert!(tool_output(&child, "send_message").starts_with("sent"));
}

#[test]
fn a_launcher_is_told_its_files_moved() {
    let (h, _) = launcher();
    h.configure(|c| c.mode = Mode::Full);
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN]);
    h.replay
        .for_model(BETA, &["stream_read.txt", "stream_write_once.txt", PLAIN]);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_idle(&child);
    wait_from(&s, "Reviewer", 1);
    wait_idle(&s);
    assert!(!h.rec.of_type("changed").is_empty());
}

#[test]
fn a_launcher_is_told_when_a_subagent_goes_idle() {
    let (h, _) = launcher();
    delegating(&h);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_idle(&child);
    wait_idle(&s);
    let last = || {
        let all = h.rec.of_type("child").into_iter();
        let mut mine = all.filter(|e| text(e, "session") == child.id);
        mine.next_back()
    };
    until("an idle report", || {
        last().is_some_and(|e| text(&e, "state") == "idle")
    });
    let fill = last().and_then(|e| field(&e, "fill").as_i64());
    assert!(fill.is_some_and(|f| f > 0), "{fill:?}");
}

#[test]
fn a_message_to_an_idle_launcher_is_published() {
    let (h, _) = launcher();
    let gate = h.replay.hold(BETA);
    delegating(&h);
    let (s, _child) = start_delegating(&h, "delegate it");
    wait_idle(&s);
    gate.release();
    let got = wait_from(&s, "Reviewer", 1).remove(0);
    until("the report's turn", || h.replay.count() >= 4);
    wait_idle(&s);
    let drawn = h.rec.of_type("message");
    assert!(
        drawn
            .iter()
            .any(|e| text(e, "from") == "Reviewer" && field(e, "entry") == json!(got.seq))
    );
    assert!(drawn.iter().all(|e| !text(e, "from").is_empty()));
}

#[test]
fn concurrency_bounds_live_children() {
    let (h, reviewer) = launcher();
    edit(&h, &reviewer.id, |a| a.concurrency = 1);
    let gate = h.replay.hold(BETA);
    h.replay
        .for_model(ALPHA, &["stream_subagent_two.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &[PLAIN]);
    let (s, _child) = start_delegating(&h, "launch two");
    wait_idle(&s);
    let outs: Vec<String> = tool_entries(&s).into_iter().map(|e| e.content).collect();
    assert_eq!(outs.len(), 2);
    assert!(outs[0].contains("started Reviewer"), "{}", outs[0]);
    assert!(outs[1].contains("runs up to 1 at a time"), "{}", outs[1]);
    gate.release();
}

fn alone(h: &Harness, concurrency: i64) -> Agent {
    h.set_agent(|a| {
        a.name = "Alpha".into();
        a.concurrency = concurrency;
        a.calls = vec![a.id.clone()];
    })
}

#[test]
fn an_agent_with_one_slot_will_not_take_its_own_work() {
    let h = Harness::new(&[]);
    alone(&h, 1);
    h.replay
        .for_model(ALPHA, &["stream_subagent_self.txt", PLAIN]);
    let s = h.session();
    h.turn(&s, "hand it to yourself");
    let out = tool_output(&s, "subagent");
    assert!(out.contains("runs up to 1 at a time"), "{out}");
    assert!(h.engine.live_children(&s.id).is_empty());
}

#[test]
fn an_agent_can_take_its_own_work() {
    let h = Harness::new(&[]);
    let mine = alone(&h, 2);
    h.replay
        .for_model(ALPHA, &["stream_subagent_self.txt", PLAIN, PLAIN, PLAIN]);
    let (s, child) = start_delegating(&h, "hand it to yourself");
    wait_idle(&s);
    wait_idle(&child);
    let out = tool_output(&s, "subagent");
    assert!(
        out.contains("started Alpha") && out.contains(&child.id),
        "{out}"
    );
    {
        let inner = child.lock();
        assert_eq!(
            (&inner.doc.agent, &inner.doc.model),
            (&mine.id, &mine.model)
        );
    }
    let got = wait_from(&s, "Alpha", 1).remove(0);
    assert_eq!(got.content, ANSWER);
    wait_idle(&s);
    assert_eq!(h.engine.busy_on(&mine.id), 0);
}

#[test]
fn the_prompt_names_the_runs_an_agent_takes() {
    let (h, reviewer) = launcher();
    edit(&h, &reviewer.id, |a| {
        a.description = "Reviews Go and does not write it.".into();
        a.concurrency = 3;
    });
    h.replay.for_model(ALPHA, &[PLAIN]);
    let s = h.session();
    h.turn(&s, "what is here");
    let (system, _) = texts_for(&h, ALPHA);
    assert!(
        system.contains("- Reviewer (up to 3 at a time): Reviews Go and does not write it."),
        "{system}"
    );
}

#[test]
fn a_started_run_counts_the_slots_in_use() {
    let (h, reviewer) = launcher();
    edit(&h, &reviewer.id, |a| a.concurrency = 3);
    let gate = h.replay.hold(BETA);
    h.replay
        .for_model(ALPHA, &["stream_subagent_two.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &[PLAIN, PLAIN]);
    let (s, _child) = start_delegating(&h, "launch two");
    wait_idle(&s);
    let outs: Vec<String> = tool_entries(&s).into_iter().map(|e| e.content).collect();
    assert_eq!(outs.len(), 2);
    assert!(outs[0].contains("Do not wait for it"), "{}", outs[0]);
    assert!(outs[0].contains("1 of its 3 slots in use"), "{}", outs[0]);
    assert!(outs[1].contains("2 of its 3 slots in use"), "{}", outs[1]);
    gate.release();
}

#[test]
fn a_childs_card_is_drawn_in_the_launcher() {
    let (h, _) = launcher();
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &["stream_tool.txt", PLAIN]);
    let (s, child) = start_delegating(&h, "delegate it");
    let id = h.wait_card(&s);
    let req = h.broker.lookup(&id).expect("a card");
    assert_eq!((&req.session, &req.route), (&child.id, &s.id));
    assert_eq!(req.agent, "Reviewer");
    assert!(h.broker.pending(&child.id).is_empty());
    h.decide(&id, once());
    wait_from(&s, "Reviewer", 1);
}

#[test]
fn launching_an_agent_is_not_carded() {
    let (h, _) = launcher();
    for tool in ["subagent", "send_message"] {
        let got = h
            .broker
            .evaluate(&h.project, tool, "", "", false, &Mode::Ask);
        assert_eq!(got, perms::Action::Allow, "{tool}");
    }
}

#[test]
fn a_stop_cascades_to_children() {
    let (h, _) = launcher();
    h.replay.set(|r| r.delay = Duration::from_millis(30));
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", "stream_sleep.txt"]);
    h.replay.for_model(BETA, &["stream_sleep.txt"]);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_state(&child, TurnState::Streaming);
    h.stop(&s);
    wait_idle(&child);
    let notes = of_kind(&child, "status");
    assert!(
        notes.iter().any(|e| e.content.contains("Stopped")),
        "{notes:?}"
    );
}

#[test]
fn delete_removes_children() {
    let (h, _) = launcher();
    delegating(&h);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_from(&s, "Reviewer", 1);
    until("the report's turn", || h.replay.count() >= 4);
    wait_idle(&s);
    wait_idle(&child);
    h.settle();
    let kids = h.store.children(&s.id);
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].id, child.id);
    let listed = h.store.list(&h.project);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, s.id);
    h.engine.delete(&s.id).expect("deleted");
    assert!(h.store.load(&child.id).is_err());
}

#[test]
fn an_unknown_agent_is_a_tool_error() {
    let (h, _) = launcher();
    h.replay
        .for_model(ALPHA, &["stream_subagent_bad.txt", PLAIN, PLAIN]);
    let s = h.session();
    h.turn(&s, "delegate it");
    let out = tool_output(&s, "subagent");
    assert!(
        out.contains("no agent named") && out.contains("Reviewer"),
        "{out}"
    );
    assert!(h.engine.live_children(&s.id).is_empty());
    assert_eq!(last_entry(&s).kind, "assistant");
}

fn brief_of(h: &Harness, s: &Session) -> Brief {
    h.engine
        .brief_for(&CancellationToken::new(), s, &h.cfg.config())
}

fn loose(h: &Harness, parent: &str, from: &str) -> Session {
    let mut doc = store::Session {
        id: store::new_id(),
        project: h.project.clone(),
        agent: h.agent().id,
        model: ALPHA.into(),
        toolset: Toolset::Full,
        parent: parent.into(),
        ..store::Session::default()
    };
    if !from.is_empty() {
        let mut task = entry("user", "do it");
        task.from = from.into();
        doc.entries.0.push(task);
    }
    Session::new(doc)
}

#[test]
fn the_brief_follows_the_parent() {
    let (h, _) = launcher();
    let b = brief_of(&h, &loose(&h, "", ""));
    assert!(
        b.offer.agents && b.offer.ask && b.launcher.is_empty(),
        "{b:?}"
    );
    assert_eq!(b.agents.len(), 1);
    assert_eq!(
        (b.agents[0].name.as_str(), b.agents[0].slots),
        ("Reviewer", 1)
    );
    let b = brief_of(&h, &loose(&h, "sess_top", "Local"));
    assert!(!b.offer.agents && !b.offer.ask && b.offer.message, "{b:?}");
    assert_eq!(b.launcher, "sess_top");
    assert!(tools::schemas(&b.offer).len() < tools::schemas(&top_brief().offer).len());
}

#[test]
fn the_brief_lists_the_caller_when_a_slot_is_free() {
    let h = Harness::new(&[]);
    let mine = h.set_agent(|a| a.calls = vec![a.id.clone()]);
    let top = loose(&h, "", "");
    let b = brief_of(&h, &top);
    assert!(b.agents.is_empty() && !b.offer.agents, "{b:?}");
    h.set_agent(|a| a.concurrency = 2);
    let b = brief_of(&h, &top);
    assert_eq!(b.agents.len(), 1);
    assert_eq!((&b.agents[0].name, b.agents[0].slots), (&mine.name, 1));
    assert!(b.offer.agents);
}

#[test]
fn a_role_is_one_line_and_the_description_outranks_the_instructions() {
    let with = |description: &str, instructions: &str| {
        role(&Agent {
            description: description.into(),
            instructions: instructions.into(),
            ..Agent::default()
        })
    };
    for (given, want) in [
        ("", ""),
        ("  Reviews Go.  ", "Reviews Go."),
        ("Reviews Go.\nDoes not write it.", "Reviews Go."),
        ("\n\nReviews Go.", "Reviews Go."),
    ] {
        assert_eq!(with("", given), want, "{given:?}");
    }
    assert_eq!(
        with("Used for design work.", "Answer in British English."),
        "Used for design work."
    );
}

/// Starts a subagent from a call with these arguments, as the tool would.
fn start(h: &Harness, s: &Session, args: &str) -> Result<String, String> {
    let c = call("call_t", "subagent", args);
    h.engine
        .start_agent(s, &c, None)
        .map(|started| started.child)
}

fn children(h: &Harness, s: &Session) -> usize {
    h.engine
        .live_sessions()
        .iter()
        .filter(|c| c.parent == s.id)
        .count()
}

#[test]
fn a_wait_that_is_not_a_boolean_is_refused() {
    let (h, _) = launcher();
    let s = h.session();
    let args = r#"{"agent":"Reviewer","title":"Review the package","task":"look","wait":"False"}"#;
    let error = start(&h, &s, args).expect_err("refused");
    assert!(
        error.contains(r#"wait got string "False", expected JSON boolean true or false"#),
        "{error}"
    );
    assert_eq!(children(&h, &s), 0);
}

#[test]
fn a_title_is_required_and_bounded() {
    let (h, _) = launcher();
    let s = h.session();
    let long = format!(
        r#"{{"agent":"Reviewer","title":"{}","task":"look"}}"#,
        "é".repeat(61)
    );
    for (args, want) in [
        (r#"{"agent":"Reviewer","task":"look"}"#, "title is empty"),
        (
            r#"{"agent":"Reviewer","title":"  \n ","task":"look"}"#,
            "title is empty",
        ),
        (long.as_str(), "the most is 60"),
    ] {
        let error = start(&h, &s, args).expect_err("refused");
        assert!(error.contains(want), "{error}");
    }
    assert_eq!(children(&h, &s), 0);
    h.replay.for_model(ALPHA, &[PLAIN]);
    h.replay.for_model(BETA, &[PLAIN]);
    let args = r#"{"agent":"Reviewer","title":"  Review\n  the   llm package ","task":"look"}"#;
    let child = start(&h, &s, args).expect("started");
    let child = h.engine.session(&child).expect("held");
    assert_eq!(child.lock().doc.title, "Review the llm package");
    wait_from(&s, "Reviewer", 1);
    wait_idle(&s);
}

#[test]
fn an_untitled_call_is_a_tool_error() {
    let (h, _) = launcher();
    h.replay
        .for_model(ALPHA, &["stream_subagent_untitled.txt", PLAIN, PLAIN]);
    let s = h.session();
    h.turn(&s, "delegate it");
    assert!(tool_output(&s, "subagent").contains("title is empty"));
    assert_eq!(children(&h, &s), 0);
    assert_eq!(last_entry(&s).kind, "assistant");
}

fn refused_by_name(h: &Harness) {
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN]);
    let s = h.session();
    h.turn(&s, "have the reviewer look at internal/llm");
    assert!(tool_output(&s, "subagent").contains("no agent"));
    assert!(h.engine.live_children(&s.id).is_empty());
}

fn found(cfg: &Config, me: &Agent, name: &str) -> Result<String, String> {
    find_agent(cfg, me, name).map(|a| a.name.clone())
}

#[test]
fn a_disabled_agent_takes_no_work() {
    let (h, reviewer) = launcher();
    edit(&h, &reviewer.id, |a| a.enabled = false);
    let b = brief_of(&h, &loose(&h, "", ""));
    assert!(b.agents.is_empty() && !b.offer.agents, "{b:?}");
    assert!(found(&h.cfg.config(), &h.agent(), "Reviewer").is_err());
    refused_by_name(&h);
}

#[test]
fn an_agent_off_the_list_takes_no_work() {
    let (h, _) = launcher();
    h.set_agent(|a| a.calls.clear());
    let b = brief_of(&h, &loose(&h, "", ""));
    assert!(b.agents.is_empty() && !b.offer.agents, "{b:?}");
    assert!(found(&h.cfg.config(), &h.agent(), "Reviewer").is_err());
    let error = found(&h.cfg.config(), &h.agent(), "Nobody").expect_err("refused");
    assert!(error.contains("no agents to run this"), "{error}");
    refused_by_name(&h);
}

#[test]
fn a_misspelled_call_is_told_the_list_not_the_roster() {
    let (h, _) = launcher();
    h.add_agent("Scout", &h.url, "Gamma-7B");
    let error = found(&h.cfg.config(), &h.agent(), "Nobody").expect_err("refused");
    assert!(
        error.contains("Reviewer") && !error.contains("Scout"),
        "{error}"
    );
}

#[test]
fn an_unnamed_target_still_launches() {
    let (h, _) = launcher();
    let gate = h.replay.hold(BETA);
    delegating(&h);
    let (s, child) = start_delegating(&h, "have the reviewer look at internal/llm");
    wait_idle(&s);
    gate.release();
    wait_from(&s, "Reviewer", 1);
    assert!(tool_output(&s, "subagent").contains(&child.id));
}

#[test]
fn an_agent_that_names_nobody_still_answers() {
    let h = Harness::new(&[PLAIN]);
    let agent = h
        .cfg
        .config()
        .agent_by_id(&h.agent().id)
        .cloned()
        .expect("an agent");
    assert!(agent.calls.is_empty());
    assert!(crate::engine::usable(&agent).is_ok());
    let s = h.session();
    h.turn(&s, "what is here");
    let last = last_entry(&s);
    assert_eq!(last.kind, "assistant");
    assert!(last.content.contains("cmd, internal and web"));
}

#[test]
fn agents_are_addressed_by_handle() {
    let (h, _) = launcher();
    let gate = h.replay.hold(BETA);
    delegating(&h);
    let (s, child) = start_delegating(&h, "have the reviewer look at internal/llm");
    wait_idle(&s);
    gate.release();
    wait_from(&s, "Reviewer", 1);
    until("the report's turn", || h.replay.count() >= 4);
    wait_idle(&s);
    let (system, task) = texts_for(&h, BETA);
    assert!(system.contains(&s.id), "{system}");
    assert!(
        task.contains(&format!("Message from Local ({})", s.id)),
        "{task}"
    );
    let (_, report) = texts_for(&h, ALPHA);
    assert!(
        report.contains(&format!("Message from Reviewer ({})", child.id)),
        "{report}"
    );
}

#[test]
fn a_name_is_not_a_handle() {
    let (h, _) = launcher();
    delegating(&h);
    let (s, child) = start_delegating(&h, "have the reviewer look at internal/llm");
    wait_idle(&s);
    let c = call(
        "c",
        "send_message",
        r#"{"to":"Reviewer","text":"one more thing"}"#,
    );
    let error = h.engine.send_to_agent(&s, &c).expect_err("refused");
    assert!(error.contains(&child.id), "{error}");
}

#[test]
fn an_answer_names_a_cut_off_reply() {
    let mut reply = entry("assistant", "half an answer");
    reply.meta.insert("finish_reason".into(), json!("length"));
    let child = Session::new(store::Session::default());
    child.lock().doc.entries.0 = vec![reply];
    let got = answer_of(&child, None);
    assert!(
        got.starts_with("half an answer\n") && got.contains("ran out of room"),
        "{got}"
    );
    child.lock().doc.entries.0[0]
        .meta
        .insert("finish_reason".into(), json!("stop"));
    assert_eq!(answer_of(&child, None), "half an answer");
}

#[test]
fn a_subagent_call_can_wait_for_its_result() {
    let (h, _) = launcher();
    h.configure(|c| c.subagent_wait = true);
    h.replay
        .for_model(ALPHA, &["stream_subagent_wait.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &[PLAIN]);
    let (s, child) = start_delegating(&h, "delegate it");
    wait_idle(&s);
    wait_idle(&child);
    let out = tool_output(&s, "subagent");
    assert!(
        tool_entries(&s)
            .iter()
            .all(|e| !e.meta.contains_key("background"))
    );
    assert!(
        out.starts_with("Reviewer finished and will do no further work"),
        "{out}"
    );
    assert!(out.contains(ANSWER), "{out}");
    assert!(entries_from(&s, "Reviewer").is_empty());
}

#[test]
fn sibling_subagents_run_together() {
    let (h, reviewer) = launcher();
    h.configure(|c| c.subagent_wait = true);
    edit(&h, &reviewer.id, |a| a.concurrency = 2);
    let gate = h.replay.hold(BETA);
    h.replay
        .for_model(ALPHA, &["stream_subagent_two_wait.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &[PLAIN, PLAIN]);
    let s = h.session();
    h.send(&s, "launch two");
    until("both subagents", || {
        h.engine.live_children(&s.id).len() == 2
    });
    gate.release();
    wait_idle(&s);
    let results = tool_entries(&s).into_iter();
    let finished = results.filter(|e| e.content.starts_with("Reviewer finished"));
    assert_eq!(finished.count(), 2);
}

#[test]
fn a_silent_call_waits_as_the_setting_says() {
    for (args, by_default, want) in [
        (r#"{"agent":"A"}"#, true, true),
        (r#"{"agent":"A"}"#, false, false),
        (r#"{"wait":true}"#, false, true),
        (r#"{"wait":false}"#, true, false),
        ("{", false, false),
    ] {
        assert_eq!(
            waits(&call("c", "subagent", args), by_default),
            want,
            "{args}"
        );
    }
}

#[test]
fn an_empty_agent_name_lists_the_agents() {
    let named = |id: &str, name: &str| Agent {
        id: id.into(),
        name: name.into(),
        ..Agent::default()
    };
    let h = Harness::new(&[]);
    let mut cfg = h.cfg.config();
    cfg.agents = vec![named("a", "Alpha"), named("b", "Beta")];
    let me = Agent {
        calls: vec!["a".into(), "b".into()],
        ..Agent::default()
    };
    let error = found(&cfg, &me, "  ").expect_err("refused");
    assert!(
        error.contains("agent is empty") && error.contains("Alpha, Beta"),
        "{error}"
    );
}

#[test]
fn a_subagent_cannot_remember() {
    let (h, _) = launcher();
    h.configure(|c| c.mode = Mode::Full);
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &["stream_remember.txt", PLAIN]);
    let (s, child) = start_delegating(&h, "have the reviewer look at internal/llm");
    let out = tool_output(&child, "remember");
    assert_eq!(out, "remember is not available in this conversation");
    wait_idle(&child);
    wait_from(&s, "Reviewer", 1);
    wait_idle(&s);
    assert!(h.cfg.memory().expect("notes").is_empty());
}

#[test]
fn a_subagent_starts_no_subagent() {
    let (h, reviewer) = launcher();
    let id = reviewer.id.clone();
    edit(&h, &reviewer.id, |a| a.calls = vec![id]);
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN]);
    h.replay.for_model(BETA, &["stream_subagent.txt", PLAIN]);
    let (s, child) = start_delegating(&h, "have the reviewer look at internal/llm");
    let out = tool_output(&child, "subagent");
    assert!(out.contains("hands work to nobody"), "{out}");
    wait_idle(&child);
    wait_from(&s, "Reviewer", 1);
    wait_idle(&s);
    assert!(h.engine.live_children(&child.id).is_empty());
}

#[test]
fn an_agent_enabled_mid_turn_waits_for_the_next_turn() {
    let (h, reviewer) = launcher();
    edit(&h, &reviewer.id, |a| a.enabled = false);
    let gate = h.replay.hold(ALPHA);
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", PLAIN, PLAIN]);
    let s = h.session();
    h.send(&s, "have the reviewer look at internal/llm");
    wait_state(&s, TurnState::Streaming);
    edit(&h, &reviewer.id, |a| a.enabled = true);
    gate.release();
    wait_idle(&s);
    assert!(tool_output(&s, "subagent").contains("no agent"));
    assert!(h.engine.live_children(&s.id).is_empty());
}

#[test]
fn a_limit_raised_mid_turn_waits_for_the_next_turn() {
    let h = Harness::new(&[]);
    let mine = alone(&h, 1);
    let gate = h.replay.hold(ALPHA);
    h.replay
        .for_model(ALPHA, &["stream_subagent_self.txt", PLAIN]);
    let s = h.session();
    h.send(&s, "hand it to yourself");
    wait_state(&s, TurnState::Streaming);
    edit(&h, &mine.id, |a| a.concurrency = 2);
    gate.release();
    wait_idle(&s);
    assert!(tool_output(&s, "subagent").contains("runs up to 1 at a time"));
    assert!(h.engine.live_children(&s.id).is_empty());
}

/// How often a session was sent back to its plan.
fn nudges(s: &Session) -> usize {
    let all = entries(s);
    all.iter()
        .filter(|e| e.kind == "user" && e.meta.get("continue") == Some(&json!(true)))
        .count()
}

#[test]
fn the_plan_waits_for_running_subagents() {
    let (h, _) = launcher();
    let gate = h.replay.hold(BETA);
    h.replay.for_model(
        ALPHA,
        &[
            "stream_write_plan.txt",
            "stream_exit_plan_mode.txt",
            "stream_subagent.txt",
            PLAIN,
            PLAIN,
            PLAIN,
            PLAIN,
        ],
    );
    h.replay.for_model(BETA, &[PLAIN]);
    let s = h.session();
    approve_plan(&h, &s);
    let child = child_of(&h, &s);
    assert_ne!(child.state(), TurnState::Idle);
    assert_eq!(nudges(&s), 0);
    gate.release();
    wait_from(&s, "Reviewer", 1);
    until("a nudge", || nudges(&s) > 0);
    wait_idle(&s);
}
