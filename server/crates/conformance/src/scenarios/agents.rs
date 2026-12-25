use super::*;
use crate::reply::{Reply, call, status, text, texts, tool};

/// Parent and child requests are told apart by the child's task text. A child's
/// request opens with its task under the sender's line, which the parent's
/// history never does.
fn task(task: &str, reply: Reply) -> Reply {
    reply.matching(format!(r":\n\n{task}"))
}

fn subagent(title: &str, task: &str, wait: bool) -> Reply {
    tool(
        "subagent",
        format!(r#"{{"agent":"Reviewer","title":"{title}","task":"{task}","wait":{wait}}}"#),
    )
}

fn delegating(name: &str, play: impl Fn(&mut Run) + Send + Sync + 'static) -> Scenario {
    Scenario::new(name, play)
        .full()
        .setup(reviewer)
        .sort_posts()
}

/// Records the parent's session and then the child's.
fn children(r: &mut Run) {
    r.quiet(800);
    let child = r.var("child");
    let parent = r.session.clone();
    r.entries();
    if !child.is_empty() {
        r.follow(&child);
        r.quiet(300);
        r.entries();
        r.session = parent.clone();
        r.set("s", &parent);
    }
}

fn stop_parent(r: &mut Run) {
    r.session();
    r.fake.queue([
        subagent("Hold", "TASK-HOLD", true),
        task("TASK-HOLD", texts(&["Child ", "report."]).gate("never", 2)),
    ]);
    let n = r.ends();
    r.send("delegate");
    r.requests(3);
    // The stop has to find the title set and the child's text taken in.
    r.wait("title", "", 1);
    r.wait("child", "", 1);
    r.child_holds(r#""Child "#);
    r.settle();
    r.call("POST", "/api/sessions/{s}/stop", "");
    r.ended(n);
    r.child_holds(r#""state":"idle""#);
    children(r);
}

pub fn scenarios() -> Vec<Scenario> {
    let mut stop = delegating("subagent_stop_parent", stop_parent);
    stop.unplaced = vec!["changed"];
    vec![
        delegating("subagent_wait", |r| {
            r.session();
            r.fake.queue([
                subagent("Look", "TASK-ONE", true),
                task("TASK-ONE", tool("bash", r#"{"command":"echo child"}"#)),
                task("TASK-ONE", text("Report <one> & done.")),
                text("Got it."),
            ]);
            r.say("delegate");
            children(r);
            r.call("GET", "/api/sessions?project={project}", "");
            r.call("DELETE", "/api/sessions/{s}", "");
        }),
        delegating("subagent_background", |r| {
            r.session();
            r.fake.queue([
                subagent("Look", "TASK-BG", false),
                task("TASK-BG", texts(&["Child ", "report."]).gate("g", 2)),
                text("Started it."),
                text("Read the report."),
            ]);
            r.send("delegate");
            r.wait("status", "idle", 1);
            r.fake.release("g");
            // The report starts a second turn.
            r.wait("status", r#""state":"idle""#, 2);
            children(r);
        }),
        delegating("subagent_send_message", |r| {
            r.session();
            r.fake.queue([
                subagent("Ask", "TASK-MSG", true),
                task(
                    "TASK-MSG",
                    tool("send_message", r#"{"to":"parent","text":"which <one>?"}"#),
                ),
                task("TASK-MSG", text("Finished.")),
                text("Got it."),
                text("Answered."),
                text("Answered."),
            ]);
            r.say("delegate");
            children(r);
        }),
        delegating("subagent_refusals", |r| {
            r.session();
            let long = format!(
                r#"{{"agent":"Reviewer","title":"{}","task":""}}"#,
                "t".repeat(80)
            );
            r.fake.queue([
                Reply::default().and_calls(vec![
                    call("subagent", r#"{"agent":"Nobody","title":"t","task":"x"}"#),
                    call("subagent", long),
                    call("subagent", r#"{"agent":"Reviewer","task":"x","title":""}"#),
                    call("send_message", r#"{"to":"parent","text":"x"}"#),
                    call("send_message", r#"{"to":"nobody","text":"x"}"#),
                    call("send_message", r#"{"to":"","text":""}"#),
                ]),
                text("ok"),
            ]);
            r.say("delegate");
        }),
        delegating("subagent_failure", |r| {
            r.session();
            r.fake.queue([
                subagent("Fail", "TASK-FAIL", true),
                task(
                    "TASK-FAIL",
                    status(400, r#"{"error":{"message":"child refused"}}"#),
                ),
                text("It failed."),
            ]);
            r.say("delegate");
            children(r);
        }),
        stop,
        delegating("subagent_child_permission", |r| {
            r.call("PUT", "/api/config", r#"{"permissions":"ask"}"#);
            r.session();
            r.fake.queue([
                subagent("Perm", "TASK-PERM", true),
                task(
                    "TASK-PERM",
                    tool("bash", r#"{"command":"echo needs asking"}"#),
                ),
                task("TASK-PERM", text("Ran it.")),
                text("ok"),
            ]);
            let n = r.ends();
            r.send("delegate");
            decide(r, 1, r#"{"decision":"once"}"#);
            r.ended(n);
            children(r);
        }),
        delegating("subagent_over_concurrency", |r| {
            r.session();
            let tasks = ["A", "B", "C"];
            let run = |t| {
                call(
                    "subagent",
                    format!(
                        r#"{{"agent":"Reviewer","title":"Run {t}","task":"TASK-{t}","wait":true}}"#
                    ),
                )
            };
            r.fake
                .queue([Reply::default().and_calls(tasks.map(run).to_vec())]);
            for t in tasks {
                let reply = texts(&[&format!("{t} "), "done."]).gate(t, 2);
                r.fake.queue([task(&format!("TASK-{t}"), reply)]);
            }
            r.fake.queue([text("All.")]);
            let n = r.ends();
            r.send("delegate three");
            // The third call has to be refused while the first two still run.
            r.quiet(3000);
            for t in tasks {
                r.quiet(600);
                r.fake.release(t);
            }
            r.ended(n);
        }),
        Scenario::new("subagents_off_without_calls", |r| {
            r.session();
            r.fake.queue([
                tool("subagent", r#"{"agent":"Main","title":"t","task":"x"}"#),
                text("ok"),
            ]);
            r.say("delegate");
        })
        .full(),
    ]
}
