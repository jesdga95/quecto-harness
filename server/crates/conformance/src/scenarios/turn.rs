use super::*;
use crate::reply::{Reply, call, calls, status, text, texts, think, tool};

const SLEEP_THEN_ECHO: [&str; 2] = [
    r#"{"command":"touch started; sleep 20"}"#,
    r#"{"command":"echo second"}"#,
];

fn stop_turn(r: &Run, n: usize) {
    r.call("POST", "/api/sessions/{s}/stop", "");
    r.ended(n);
    r.call("POST", "/api/sessions/{s}/stop", "");
    r.entries();
    r.fake.queue([text("Carried on.")]);
    r.say("continue");
}

/// Stops a turn held by a reply once an event has been seen.
fn stop_at(name: &str, reply: Reply, kind: &'static str, holding: &'static str) -> Scenario {
    Scenario::new(format!("stop_{name}"), move |r| {
        r.session();
        r.fake.queue([reply.clone()]);
        let n = r.ends();
        r.send("go");
        r.wait(kind, holding, 1);
        r.started(&reply);
        r.quiet(200);
        stop_turn(r, n);
    })
    .full()
}

fn tool_budget() -> Scenario {
    let echo = |n: u32| call("bash", format!(r#"{{"command":"echo {n}"}}"#));
    let replies = vec![
        Reply::default().and_calls(vec![echo(1)]),
        Reply::default().and_calls(vec![echo(2), echo(3)]),
        Reply::default().and_calls(vec![echo(4)]),
        text("Stopping there."),
    ];
    turn("tool_budget", "loop", replies)
        .full()
        .setup(set(json!({"max_tool_calls": 2})))
}

fn repeating(name: &str, reply: Reply) -> Scenario {
    let mut replies = repeated(reply, 9);
    replies.push(text("Done."));
    turn(name, "loop", replies).full()
}

pub fn scenarios() -> Vec<Scenario> {
    let long = "Some words to fill the window. ".repeat(200);
    let echo = |what: &str| tool("bash", format!(r#"{{"command":"echo {what}"}}"#));
    let mut todo_steps = vec![tool(
        "todo_write",
        r#"{"todos":[{"content":"one","status":"in_progress"},{"content":"two","status":"pending"}]}"#,
    )];
    todo_steps.extend(["a", "b", "c", "d", "e", "f"].map(echo));
    todo_steps.push(text("Done."));
    vec![
        stop_at(
            "before_first_token",
            Reply {
                silent: true,
                gate: "never".into(),
                ..Reply::default()
            },
            "status",
            "streaming",
        ),
        stop_at(
            "in_reasoning",
            think(&["half a thought", "rest"]).gate("never", 2),
            "reasoning",
            "half",
        ),
        stop_at(
            "in_text",
            texts(&["half a reply", "rest"]).gate("never", 2),
            "delta",
            "half",
        ),
        stop_at(
            "in_tool_arguments",
            Reply::default()
                .and_calls(vec![call("bash", r#"{"command":"echo never"}"#).split(2)])
                .gate("never", 2),
            "tool_call",
            "bash",
        ),
        stop_at(
            "in_command",
            tool(
                "bash",
                r#"{"command":"echo before; touch started; sleep 20; echo after"}"#,
            ),
            "tool_start",
            "bash",
        ),
        stop_at(
            "in_two_calls",
            calls("bash", &SLEEP_THEN_ECHO),
            "tool_start",
            "bash",
        ),
        Scenario::new("stop_at_permission", |r| {
            r.session();
            r.fake.queue([tool("bash", r#"{"command":"echo no"}"#)]);
            let n = r.ends();
            r.send("go");
            r.wait("permission", "", 1);
            stop_turn(r, n);
        }),
        Scenario::new("stop_during_retry", |r| {
            r.session();
            r.fake
                .queue([status(429, "{}").header("Retry-After", "30")]);
            let n = r.ends();
            r.send("go");
            r.wait("status_entry", "Trying again", 1);
            stop_turn(r, n);
        }),
        Scenario::new("stop_one_call", |r| {
            r.session();
            let first = calls("bash", &SLEEP_THEN_ECHO);
            r.fake.queue([first.clone(), text("Went on.")]);
            let n = r.ends();
            r.send("go");
            r.wait("tool_start", "bash", 1);
            r.started(&first);
            r.quiet(300);
            r.call("POST", "/api/sessions/{s}/calls/{call}/stop", "");
            r.ended(n);
            r.entries();
        })
        .full(),
        Scenario::new("stop_one_call_refused", |r| {
            r.session();
            let first = calls("bash", &SLEEP_THEN_ECHO);
            r.fake.queue([first.clone()]);
            let n = r.ends();
            r.send("go");
            r.wait("tool_start", "bash", 1);
            r.started(&first);
            r.quiet(300);
            // A call not yet begun, one that does not exist, and after the turn
            // one that has ended.
            r.call("POST", "/api/sessions/{s}/calls/call_02/stop", "");
            r.call("POST", "/api/sessions/{s}/calls/none/stop", "");
            r.call("POST", "/api/sessions/{s}/calls/none/background", "");
            stop_turn(r, n);
            r.call("POST", "/api/sessions/{s}/calls/call_01/stop", "");
        })
        .full(),
        Scenario::new("steer", |r| {
            r.session();
            r.fake.queue([
                texts(&["Working. ", "Still."])
                    .and_calls(vec![call("bash", r#"{"command":"echo step"}"#)])
                    .gate("g", 2),
                text("Took the steering."),
                text("And the next."),
            ]);
            let n = r.ends();
            r.send("start");
            r.wait("delta", "Working", 1);
            r.enqueue("also do this");
            r.call(
                "PUT",
                "/api/sessions/{s}/steers/{steer}",
                r#"{"text":"do this instead"}"#,
            );
            r.call("PUT", "/api/sessions/{s}/steers/{steer}", r#"{"text":" "}"#);
            r.call("PUT", "/api/sessions/{s}/steers/q99", r#"{"text":"x"}"#);
            r.enqueue("and this");
            r.entries();
            r.fake.release("g");
            r.ended(n);
            r.call("DELETE", "/api/sessions/{s}/steers/{steer}", "");
            r.entries();
        })
        .full(),
        Scenario::new("queue_delete_and_send_now", |r| {
            r.session();
            r.fake.queue([
                texts(&["Slow ", "reply."]).gate("g", 2),
                text("Now."),
                text("Later."),
            ]);
            r.send("start");
            r.wait("delta", "Slow", 1);
            r.enqueue("drop me");
            r.call("DELETE", "/api/sessions/{s}/steers/{steer}", "");
            r.wait("queued", r#""steers":[]"#, 1);
            r.enqueue("urgent");
            r.enqueue("after");
            let n = r.ends();
            r.call("POST", "/api/sessions/{s}/steers/{steer}/now", "");
            r.ended(n);
            r.fake.release("g");
            r.settle();
            r.entries();
        }),
        Scenario::new("queue_on_final_reply", |r| {
            r.session();
            r.fake.queue([
                texts(&["First ", "answer."]).gate("g", 2),
                text("Second answer."),
            ]);
            let n = r.ends();
            r.send("one");
            r.wait("delta", "First", 1);
            r.send("two");
            r.fake.release("g");
            r.ended(n);
            r.entries();
        }),
        Scenario::new("busy_refusals", |r| {
            r.session();
            r.fake.queue([texts(&["Busy ", "now."]).gate("g", 2)]);
            let n = r.ends();
            r.send("one");
            r.wait("delta", "Busy", 1);
            r.call("POST", "/api/sessions/{s}/compact", "");
            r.call(
                "POST",
                "/api/sessions/{s}/resend",
                r#"{"seq":1,"text":"other"}"#,
            );
            r.call("DELETE", "/api/sessions/{s}", "");
            r.fake.release("g");
            r.ended(n);
            r.entries();
        }),
        Scenario::new("resend_and_rewind", |r| {
            r.session();
            r.fake.queue([
                tool("write", r#"{"path":"w.txt","content":"1\n"}"#),
                text("Wrote."),
                text("Two."),
            ]);
            r.say("first");
            r.say("second");
            r.fake.queue([text("Rewritten.")]);
            let n = r.ends();
            let resend = "/api/sessions/{s}/resend";
            r.call("POST", resend, r#"{"seq":1,"text":"not the last"}"#);
            r.set("last", &r.last_user().to_string());
            r.call("POST", resend, r#"{"seq":{last},"text":"second, again"}"#);
            r.ended(n);
            r.entries();
            r.call("POST", resend, r#"{"seq":2,"text":"x"}"#);
            r.call("POST", resend, r#"{"seq":99,"text":"x"}"#);
            r.set("last", &r.last_user().to_string());
            r.call("POST", resend, r#"{"seq":{last},"text":""}"#);
            r.call(
                "POST",
                "/api/sessions/sess_zzzzzzzzzzzzzzzz/resend",
                r#"{"seq":1,"text":"x"}"#,
            );
        })
        .full(),
        Scenario::new("resend_after_failure", |r| {
            r.session();
            r.fake.queue([status(400, "{}"), text("Better.")]);
            r.say("first");
            let n = r.ends();
            r.call(
                "POST",
                "/api/sessions/{s}/resend",
                r#"{"seq":1,"text":"first"}"#,
            );
            r.ended(n);
            r.entries();
        }),
        {
            let long = long.clone();
            Scenario::new("compact_manual", move |r| {
                r.session();
                r.call("POST", "/api/sessions/{s}/compact", "");
                r.fake.queue([text(&long), text(&long)]);
                r.say("first");
                r.say(&format!("second {long}"));
                r.fake.queue([think(&["summing"])
                    .and_text(&["Request: <two things>."])
                    .usage(3000, 40, 0)]);
                r.call("POST", "/api/sessions/{s}/compact", "");
                r.wait("compacted", "", 1);
                r.idle();
                r.entries();
                r.fake.queue([text("Continued.")]);
                r.say("third");
                r.call("POST", "/api/sessions/{s}/compact", "");
            })
        },
        {
            let long = long.clone();
            Scenario::new("compact_auto", move |r| {
                r.session();
                r.fake.queue([
                    text(&long).usage(20000, 500, 0),
                    text("Summary."),
                    text("After."),
                ]);
                r.say("first");
                r.say("second");
                r.entries();
            })
            .setup(set(json!({"compact_at": 0.5})))
        },
        Scenario::new("compact_bad_summaries", move |r| {
            r.session();
            r.fake.queue([text(&long), text(&long)]);
            r.say("first");
            r.say(&format!("second {long}"));
            for bad in [
                text("cut").finish("length"),
                tool("bash", r#"{"command":"ls"}"#),
                Reply::default(),
                status(400, "{}"),
            ] {
                r.fake.queue([bad]);
                let n = r.ends();
                r.call("POST", "/api/sessions/{s}/compact", "");
                r.ended(n);
            }
            r.entries();
        }),
        tool_budget(),
        repeating("repeat_notes", tool("bash", r#"{"command":"echo same"}"#)),
        repeating("reread_notes", tool("read", r#"{"path":"a.txt"}"#))
            .setup(project_file("a.txt", "a\n")),
        turn("todo_step_note", "plan it", todo_steps).full(),
        Scenario::new("titles", |r| {
            let long = "very long title ".repeat(12);
            for title in ["  \"Quoted title.\"  \nsecond line", "", &long] {
                r.fake.state().title = title.into();
                r.session();
                r.fake.queue([text("ok")]);
                r.say("name   this\n\nconversation with a rather long first message that runs past sixty characters");
            }
            r.call("PUT", "/api/sessions/{s}", r#"{"title":"  My name  "}"#);
            r.call("PUT", "/api/sessions/{s}", r#"{"title":" "}"#);
            r.fake.queue([text("ok")]);
            r.say("again");
            r.call("GET", "/api/sessions?project={project}", "");
        }),
        turn("memory_and_rules", "hi", vec![text("ok")])
            .full()
            .setup(project_file(
                "AGENTS.md",
                "Use tabs. <Never> {{.Project}} spaces.\n",
            ))
            .setup(|r| r.file(r.home.join("memory.md"), "Note one\n\n  Note two \n")),
        turn("rules_claude_md", "hi", vec![text("ok")]).setup(project_file("CLAUDE.md", "  \n")),
        turn("no_web_search_offered", "hi", vec![text("ok")]),
        Scenario::new("toolsets", |r| {
            for set in ["minimal", "readonly", "custom", "full"] {
                let body = match set {
                    "custom" => {
                        r#"{"toolset":"custom","tools":["bash","write_plan","send_message"]}"#
                            .into()
                    }
                    _ => format!(r#"{{"toolset":"{set}"}}"#),
                };
                r.call("PUT", "/api/config", &body);
                r.session();
                r.fake
                    .queue([tool("write", r#"{"path":"x","content":"y"}"#), text("ok")]);
                let n = r.ends();
                r.send("go");
                r.until_or_end("a card or the end", n, || r.count("permission", "") > 0);
                if r.count("permission", "") > 0 {
                    r.call("POST", "/api/permissions/{perm}", r#"{"decision":"deny"}"#);
                }
                r.ended(n);
            }
            r.call("GET", "/api/tools", "");
        }),
        turn(
            "unknown_tool",
            "go",
            vec![
                tool("teleport", "{}"),
                Reply::default().and_calls(vec![
                    call("read", ""),
                    call("read", r#"{"path":"#),
                    call("read", r#"{"path":5}"#),
                    call("bash", "[]"),
                ]),
                text("ok"),
            ],
        )
        .full(),
    ]
}
