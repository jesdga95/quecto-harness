//! Plays the streams recorded from a real server.

use super::*;
use crate::mcp::ONE_PIXEL;
use crate::reply::{Reply, text, texts, tool};
use base64::{Engine, prelude::BASE64_STANDARD};

/// Is in every subagent request and no other.
const CHILD_MARK: &str = "launched you and reads only what you send";

fn setup(r: &mut Run, short: &str, sub: bool) {
    full(r);
    if sub {
        reviewer(r);
    } else {
        r.agent()["name"] = json!("Alpha");
    }
    r.file("file.txt", "one\ntwo\n");
    r.file("other.txt", "other\n");
    r.file(
        "shot.png",
        BASE64_STANDARD.decode(ONE_PIXEL).unwrap_or_default(),
    );
    if short == "background" {
        // The command must outlast the request that follows its start.
        r.shell("slow-shell", "#!/bin/sh\nsleep 1\nexec /bin/sh \"$@\"\n");
    }
}

/// Answers the questions of one call, which are put up one after another.
fn answer_questions(r: &Run, n: usize) {
    for i in 0.. {
        if !r.until_or_end("a question or the end", n, || {
            r.events("question").len() > i
        }) {
            break;
        }
        let ask = r.events("question")[i]["ask"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        r.set("q", &ask);
        let answer = match i {
            0 => r#"{"options":[0],"text":""}"#,
            _ => r#"{"options":[],"text":"neither"}"#,
        };
        r.call("POST", "/api/questions/{q}", answer);
    }
}

fn play(r: &mut Run, short: &str, sub: bool, body: &str) {
    r.session();
    if sub {
        // Children are held so that the parent's side does not depend on how
        // fast they run.
        for task in ["first", "second"] {
            r.fake.queue([text(&format!("Report of {task}."))
                .matching(format!("{CHILD_MARK}\0:\\n\\n{task}"))
                .gate(task, 2)]);
        }
        r.fake.queue(repeated(
            texts(&["Child ", "report."])
                .matching(CHILD_MARK)
                .gate("child", 2),
            2,
        ));
    }
    if short == "replace" || short.starts_with("write_") {
        r.fake.queue([tool("read", r#"{"path":"file.txt"}"#)]);
    }
    r.fake.queue([Reply::default().raw(body)]);
    if short == "background" {
        r.fake.queue([texts(&["Started ", "it."]).gate("exit", 2)]);
    }
    if short != "title" && short != "summary" {
        r.fake.queue(repeated(text("Done."), 6));
    }
    let n = r.ends();
    r.send("go");
    if sub {
        // The parent has to be at rest before the first report.
        r.quiet(3000);
        r.fake.release("first");
        r.quiet(2000);
        r.fake.release("second");
        r.fake.release("child");
    }
    if short.starts_with("ask") && short != "ask_bad" && short != "ask_toomany" {
        answer_questions(r, n);
    } else if short == "sleep" {
        r.wait("tool_start", "bash", 1);
        r.call("POST", "/api/sessions/{s}/stop", "");
    }
    if short == "background" {
        r.wait("proc_end", "", 1);
        r.quiet(600);
        r.fake.release("exit");
    }
    r.ended(n);
    if short.starts_with("background") || sub {
        r.quiet(2000);
    }
    if short == "background_long" {
        r.call("POST", "/api/sessions/{s}/processes/p-1/stop", "");
        r.quiet(3000);
    }
    r.entries();
}

pub fn scenarios() -> Vec<Scenario> {
    let mut names: Vec<String> = std::fs::read_dir(data().join("replies"))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("stream_"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let body = recorded(&name);
            let short = name
                .trim_start_matches("stream_")
                .trim_end_matches(".txt")
                .to_owned();
            let sub = short.starts_with("subagent") || short == "send_parent";
            let kind = short.clone();
            let mut sc = Scenario::new(format!("replay_{short}"), move |r| {
                play(r, &short, sub, &body)
            })
            .setup(move |r| setup(r, &kind, sub));
            sc.sort_posts = sub;
            sc.sort_events = matches!(
                sc.name.as_str(),
                "replay_subagent_two" | "replay_subagent_two_wait"
            );
            sc
        })
        .collect()
}
