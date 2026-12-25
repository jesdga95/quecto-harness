//! What a stop holds back, and what a launch takes from the turn making it.

use super::agent::{call, once};
use super::delegate::{child_of, launcher, wait_from};
use super::*;
use crate::{Class, Process};
use config::{Mode, WorkMode};
use serde_json::Value;

const PLAIN: &str = "stream_plain.txt";
const ALPHA: &str = "Alpha-12B";
const BETA: &str = "Beta-30B";

fn ended(session: &str) -> Process {
    Process {
        id: "p-9".into(),
        session: session.into(),
        call: String::new(),
        command: "make".into(),
        pid: 0,
        status: "done".into(),
        started_at: 0,
        ended_at: 0,
        exit_code: Some(0),
        bytes: 0,
        tail: Some(Vec::new()),
        truncated: false,
        spill: String::new(),
    }
}

fn last(s: &Session) -> Entry {
    entries(s).pop().expect("an entry")
}

/// The turn a held message would have started never ran.
fn assert_held(h: &Harness, s: &Session, from: &str, requests: usize) {
    h.settle();
    assert_eq!(s.state(), TurnState::Idle);
    let entry = last(s);
    assert_eq!(
        (entry.from.as_str(), entry.in_context),
        (from, true),
        "{:?}",
        entries(s)
    );
    assert_eq!(h.replay.count(), requests, "a turn started after the stop");
}

/// The next message of the user's wakes the session, which reads what waited.
fn assert_read_next(h: &Harness, s: &Session, text: &str) {
    h.replay.for_model(ALPHA, &[PLAIN]);
    h.turn(s, "carry on");
    let sent = messages(&h.replay.last_body());
    assert!(sent.iter().any(|m| content(m).contains(text)), "{sent:?}");
    assert_eq!(last(s).kind, "assistant");
}

#[test]
fn a_report_after_a_stop_starts_no_turn() {
    let (h, _) = launcher();
    h.replay
        .for_model(ALPHA, &["stream_subagent.txt", "stream_sleep.txt"]);
    let _child = h.replay.hold(BETA);
    let s = h.session();
    h.send(&s, "delegate it");
    h.wait_card(&s);
    let made = h.replay.count();
    h.stop(&s);
    wait_from(&s, "Reviewer", 1);
    wait_idle(&s);
    assert_held(&h, &s, "Reviewer", made);
    assert_read_next(&h, &s, "nothing to report");
}

#[test]
fn a_report_to_a_stopped_idle_launcher_starts_no_turn() {
    let (h, _) = launcher();
    h.replay.for_model(ALPHA, &["stream_subagent.txt", PLAIN]);
    h.replay.for_model(BETA, &[PLAIN]);
    let gate = h.replay.hold(BETA);
    let s = h.session();
    h.send(&s, "delegate it");
    let child = child_of(&h, &s);
    wait_idle(&s);
    let made = h.replay.count();
    h.stop(&s);
    gate.release();
    wait_idle(&child);
    wait_from(&s, "Reviewer", 1);
    // The child's own request is the one more.
    assert_held(&h, &s, "Reviewer", made + 1);
}

#[test]
fn an_exit_notice_after_a_stop_starts_no_turn() {
    let h = Harness::new(&[PLAIN]);
    let s = h.session();
    h.turn(&s, "go");
    h.stop(&s);
    h.engine.tell_exit(&ended(&s.id));
    assert_held(&h, &s, "Background process", 1);
}

#[test]
fn a_notice_waiting_at_a_stop_starts_no_turn() {
    let h = Harness::new(&["stream_sleep.txt"]);
    let s = h.session();
    h.send(&s, "go");
    h.wait_card(&s);
    h.engine.tell_exit(&ended(&s.id));
    h.stop(&s);
    wait_from(&s, "Background process", 1);
    assert_held(&h, &s, "Background process", 1);
}

#[test]
fn a_message_waiting_at_a_stop_still_starts_a_turn() {
    let h = Harness::new(&["stream_sleep.txt", PLAIN]);
    let s = h.session();
    h.send(&s, "go");
    h.wait_card(&s);
    h.engine.tell_exit(&ended(&s.id));
    h.send(&s, "what now");
    h.stop(&s);
    until("the message", || {
        entries(&s).iter().any(|e| e.content.contains("what now"))
    });
    wait_idle(&s);
    h.settle();
    assert_eq!(last(&s).kind, "assistant");
}

/// Changes something while the launcher's request is held, so that it lands in
/// the middle of the turn that then launches.
fn launched_after(
    h: &Harness,
    change: impl FnOnce(&Arc<Session>),
    before: WorkMode,
) -> Arc<Session> {
    h.replay.for_model(ALPHA, &["stream_subagent.txt", PLAIN]);
    let gate = h.replay.hold(ALPHA);
    let s = h.session();
    h.engine.set_mode(&s.id, before).expect("a mode");
    h.send(&s, "delegate it");
    wait_state(&s, TurnState::Streaming);
    change(&s);
    gate.release();
    child_of(h, &s)
}

#[test]
fn a_subagent_takes_the_mode_of_the_turn_that_launches_it() {
    let (h, _) = launcher();
    h.replay.for_model(BETA, &[PLAIN]);
    let leave = |s: &Arc<Session>| {
        h.engine
            .set_mode(&s.id, WorkMode::Execute)
            .expect("left plan mode");
    };
    let child = launched_after(&h, leave, WorkMode::Plan);
    assert_eq!(child.lock().doc.mode, WorkMode::Plan);
}

#[test]
fn a_subagent_takes_no_wider_permissions_than_its_launching_turn() {
    let (h, _) = launcher();
    h.replay.for_model(BETA, &["stream_sleep.txt", PLAIN]);
    let widen = |_: &Arc<Session>| h.configure(|c| c.mode = Mode::Full);
    let child = launched_after(&h, widen, WorkMode::Execute);
    // A subagent's card is drawn in its launcher.
    let launcher = h.engine.session(&child.parent).expect("held");
    let card = h.wait_card(&launcher);
    h.decide(&card, once());
    h.stop(&child);
}

fn launched_and_held() -> (Harness, Arc<Session>, Arc<Session>, super::replay::Gate) {
    let (h, _) = launcher();
    h.replay.for_model(ALPHA, &["stream_subagent.txt", PLAIN]);
    let gate = h.replay.hold(BETA);
    let s = h.session();
    h.send(&s, "delegate it");
    let child = child_of(&h, &s);
    wait_idle(&s);
    (h, s, child, gate)
}

#[test]
fn deleting_a_launcher_stops_its_running_subagent() {
    let (h, s, child, _gate) = launched_and_held();
    let made = h.replay.count();
    h.engine.delete(&s.id).expect("deleted");
    h.settle();
    assert!(!h.store.has(&s.id) && !h.store.has(&child.id));
    assert_eq!(h.replay.count(), made);
}

#[test]
fn a_launcher_whose_subagent_cannot_stop_is_not_deleted() {
    let (h, s, child, gate) = launched_and_held();
    child.lock().state = TurnState::Compacting;
    let refused = h.engine.delete(&s.id).expect_err("refused");
    assert_eq!(refused.class, Class::Conflict);
    assert!(refused.message.contains("compacting"), "{refused}");
    assert!(h.store.has(&s.id) && h.store.has(&child.id));
    child.lock().state = TurnState::Streaming;
    gate.release();
}

#[test]
fn the_reachable_handles_are_listed_in_order() {
    let h = Harness::new(&[]);
    let s = h.session();
    let mut ids = Vec::new();
    for _ in 0..8 {
        let (mut doc, _) = h.engine.create(&h.project).expect("a session");
        doc.id = store::new_id();
        doc.parent = s.id.clone();
        ids.push(h.engine.hold(Session::new(doc)).id.clone());
    }
    ids.sort();
    let c = call("c", "send_message", r#"{"to":"nobody","text":"hi"}"#);
    let error = h.engine.send_to_agent(&s, &c).expect_err("unreachable");
    assert!(error.ends_with(&ids.join(" or ")), "{error}");
}

/// A launcher whose subagent, launched in `mode`, is in its first request,
/// held until the gate opens. `replies` are the subagent's first answers.
fn child_working(
    mode: WorkMode,
    replies: &[&str],
) -> (Harness, Arc<Session>, Arc<Session>, super::replay::Gate) {
    let (h, _) = launcher();
    h.replay.for_model(ALPHA, &["stream_subagent.txt"]);
    h.replay.for_model(ALPHA, &[PLAIN; 8]);
    h.replay.for_model(BETA, replies);
    h.replay.for_model(BETA, &[PLAIN; 8]);
    let gate = h.replay.hold(BETA);
    let s = h.session();
    h.engine.set_mode(&s.id, mode).expect("a mode");
    h.send(&s, "delegate it");
    let child = child_of(&h, &s);
    wait_idle(&s);
    wait_state(&child, TurnState::Streaming);
    (h, s, child, gate)
}

fn child_done(mode: WorkMode) -> (Harness, Arc<Session>, Arc<Session>) {
    let (h, s, child, gate) = child_working(mode, &[]);
    gate.release();
    wait_idle(&child);
    h.settle();
    (h, s, child)
}

/// The launcher's message to its subagent, as a turn in `mode` sends it.
fn tell(h: &Harness, s: &Arc<Session>, child: &Session, mode: WorkMode, text: &str) {
    h.engine.set_mode(&s.id, mode).expect("a mode");
    let args = serde_json::json!({"to": child.id, "text": text}).to_string();
    let c = call("c", "send_message", &args);
    h.engine.send_to_agent(s, &c).expect("sent");
}

fn child_requests(h: &Harness) -> Vec<Value> {
    let mut all = h.replay.bodies();
    all.retain(|b| b["model"] == BETA);
    all
}

/// The mode a request's conversation was last told it is in.
fn told(body: &Value) -> &'static str {
    let mut mode = "execute";
    for m in messages(body).iter().filter(|m| m["role"] == "user") {
        if content(m).contains("This session is now in plan mode") {
            mode = "plan";
        } else if content(m).contains("This session is back in execute mode") {
            mode = "execute";
        }
    }
    mode
}

/// The mode each message in a conversation was sent in.
fn modes(s: &Session) -> Vec<String> {
    let sent = of_kind(s, "user");
    sent.iter()
        .map(|e| e.meta["mode"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// A later request repeats an earlier one's conversation unchanged.
fn assert_appended(before: &Value, after: &Value) {
    let (before, after) = (messages(before), messages(after));
    assert_eq!(before[1..], after[1..before.len()]);
}

/// Waits for the subagent to have made `n` requests and finished.
fn ran(h: &Harness, child: &Session, n: usize) -> Vec<Value> {
    until("the subagent's request", || child_requests(h).len() >= n);
    wait_idle(child);
    h.settle();
    let requests = child_requests(h);
    assert_eq!(requests.len(), n);
    requests
}

#[test]
fn a_plan_turns_message_runs_the_subagent_in_plan_mode() {
    let replies = [PLAIN, "stream_write_once.txt"];
    let (h, s, child, gate) = child_working(WorkMode::Execute, &replies);
    gate.release();
    wait_idle(&child);
    h.settle();
    tell(&h, &s, &child, WorkMode::Plan, "look again");
    until("the refusal", || !of_kind(&child, "tool").is_empty());
    let refused = of_kind(&child, "tool").remove(0);
    assert_eq!(refused.content, "write is not available in plan mode");
    let requests = ran(&h, &child, 3);
    assert!((told(&requests[0]), told(&requests[1])) == ("execute", "plan"));
    assert_appended(&requests[0], &requests[1]);
    assert_eq!(modes(&child), ["execute", "plan"]);
    // Its own mode is kept.
    assert_eq!(child.lock().doc.mode, WorkMode::Execute);
}

#[test]
fn an_execute_turns_message_restores_the_subagents_mode() {
    let (h, s, child) = child_done(WorkMode::Execute);
    tell(&h, &s, &child, WorkMode::Plan, "look again");
    ran(&h, &child, 2);
    tell(&h, &s, &child, WorkMode::Execute, "now do it");
    let requests = ran(&h, &child, 3);
    assert_eq!(told(&requests[2]), "execute");
    assert_appended(&requests[1], &requests[2]);
    assert_eq!(modes(&child), ["execute", "plan", "execute"]);
}

#[test]
fn the_users_message_restores_the_subagents_mode() {
    let (h, s, child) = child_done(WorkMode::Execute);
    tell(&h, &s, &child, WorkMode::Plan, "look again");
    ran(&h, &child, 2);
    h.send(&child, "now do it");
    let requests = ran(&h, &child, 3);
    assert_eq!(told(&requests[2]), "execute");
    assert_eq!(modes(&child), ["execute", "plan", "execute"]);
}

#[test]
fn a_subagent_launched_in_plan_mode_stays_in_it() {
    let (h, s, child) = child_done(WorkMode::Plan);
    tell(&h, &s, &child, WorkMode::Execute, "now do it");
    let requests = ran(&h, &child, 2);
    assert_eq!(told(&requests[1]), "plan");
    assert_eq!(modes(&child), ["plan", "plan"]);
}

#[test]
fn a_plan_turns_message_waits_out_an_execute_turn() {
    let (h, s, child, gate) = child_working(WorkMode::Execute, &[]);
    tell(&h, &s, &child, WorkMode::Plan, "look again");
    let steer = child.lock().steers[0].id.clone();
    let cut = h.engine.cut_for(&child.id, &steer).expect("held");
    assert!(!cut, "a held message cut the reply");
    gate.release();
    let requests = ran(&h, &child, 2);
    assert!((told(&requests[0]), told(&requests[1])) == ("execute", "plan"));
    assert_appended(&requests[0], &requests[1]);
    assert_eq!(modes(&child), ["execute", "plan"]);
    let sent = of_kind(&child, "user").pop().expect("the message");
    assert!(!sent.meta.contains_key("steer"), "it joined the turn");
}

#[test]
fn the_users_message_joins_the_turn_a_plan_message_waits_out() {
    let (h, s, child, gate) = child_working(WorkMode::Execute, &[]);
    tell(&h, &s, &child, WorkMode::Plan, "look again");
    h.send(&child, "and the tests");
    gate.release();
    let requests = ran(&h, &child, 3);
    assert!((told(&requests[1]), told(&requests[2])) == ("execute", "plan"));
    assert_eq!(modes(&child), ["execute", "execute", "plan"]);
}

#[test]
fn a_launchers_message_waiting_at_a_stop_starts_no_turn() {
    let (h, s, child, _gate) = child_working(WorkMode::Execute, &[]);
    tell(&h, &s, &child, WorkMode::Plan, "look again");
    h.stop(&child);
    wait_idle(&child);
    until("the message", || modes(&child).len() == 2);
    h.settle();
    // A turn started by it would be held at the gate.
    assert_eq!(
        child.state(),
        TurnState::Idle,
        "a turn started after the stop"
    );
    assert_eq!(last(&child).meta["mode"], "plan");
}
