use super::*;
use crate::reply::{Reply, call, text, tool};

const PLAN: &str = r#"{"title":"Cache <it>","goal":"Serve from memory","code":["a.go: cache"],"tests":["a_test.go"],"validation":["go test"],"migration":"None needed","risks":["stale"],"steps":["Add the cache","Test it"],"execution":[{"agent":0,"label":"Main","goal":"all of it"}],"open":[],"preview":"<!doctype html><p>x & y</p>"}"#;

const DONE: &str = r#"{"todos":[{"content":"Add the cache","status":"completed"},{"content":"Test it","status":"completed"}]}"#;

/// Starts a turn that writes a plan and asks to leave plan mode, and waits for
/// the question. Returns the turns finished before it.
fn planned(r: &mut Run, then: Vec<Reply>) -> usize {
    r.session();
    r.call("PUT", "/api/sessions/{s}/mode", r#"{"mode":"plan"}"#);
    r.fake.queue([
        tool("write", r#"{"path":"x","content":"y"}"#),
        tool("write_plan", PLAN),
        tool("exit_plan_mode", "{}"),
    ]);
    r.fake.queue(then);
    let n = r.ends();
    r.send("plan it");
    r.wait("question", "", 1);
    n
}

fn answer(r: &Run, n: usize, answer: &str) {
    r.call("POST", "/api/questions/{q}", answer);
    r.ended(n);
}

fn refusals(r: &mut Run) {
    r.session();
    let mode = "/api/sessions/{s}/mode";
    r.call("PUT", mode, r#"{"mode":"dream"}"#);
    r.fake.queue([
        tool("write_plan", PLAN),
        tool("exit_plan_mode", "{}"),
        text("ok"),
    ]);
    r.say("in execute mode");
    r.call("PUT", mode, r#"{"mode":"plan"}"#);
    r.fake.queue([
        Reply::default().and_calls(vec![
            call("exit_plan_mode", "{}"),
            call("edit", r#"{"path":"x","old_string":"a","new_string":"b"}"#),
            call("todo_write", r#"{"todos":[]}"#),
            call("write_plan", r#"{"title":""}"#),
            call(
                "write_plan",
                r#"{"title":"t","goal":"g","steps":[],"nope":1}"#,
            ),
            call("bash", r#"{"command":"ls"}"#),
        ]),
        text("ok"),
    ]);
    r.say("in plan mode");
    r.call("PUT", mode, r#"{"mode":"execute"}"#);
    r.wait("mode", r#""mode":"execute""#, 1);
    r.entries();
}

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario::new("plan_approve", |r| {
            let n = planned(r, vec![tool("todo_write", DONE), text("Built.")]);
            r.entries();
            answer(r, n, r#"{"options":[0],"text":""}"#);
            r.entries();
            r.fake.queue([text("Still knows the plan.")]);
            r.say("what next");
        })
        .full(),
        Scenario::new("plan_reject_with_notes", |r| {
            let n = planned(r, vec![text("I will revise.")]);
            answer(r, n, r#"{"options":[1],"text":"use <less> memory"}"#);
            r.entries();
        })
        .full(),
        Scenario::new("plan_reject_typed", |r| {
            let n = planned(r, vec![text("Understood.")]);
            answer(r, n, r#"{"options":[],"text":"not like that"}"#);
            r.entries();
        })
        .full(),
        Scenario::new("plan_carry_on_and_stall", |r| {
            let more = ["I think that is it.", "Really.", "Honest.", "Stop asking."].map(text);
            let n = planned(r, more.to_vec());
            answer(r, n, r#"{"options":[0],"text":""}"#);
            r.quiet(300);
            r.entries();
        })
        .full(),
        Scenario::new("plan_mode_refusals", refusals).full(),
        Scenario::new("plan_stop_at_approval", |r| {
            let n = planned(r, Vec::new());
            r.call("POST", "/api/sessions/{s}/stop", "");
            r.ended(n);
            r.entries();
        })
        .full(),
    ]
}
