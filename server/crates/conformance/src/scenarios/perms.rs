use super::*;
use crate::reply::{Reply, call, text, tool};

fn ask_answers(r: &mut Run) {
    r.file("a.txt", "a\n");
    r.session();
    r.fake.queue([
        tool("bash", r#"{"command":"echo once"}"#),
        tool("bash", r#"{"command":"echo denied"}"#),
        tool("write", r#"{"path":"new.txt","content":"x\n"}"#),
        tool("bash", r#"{"command":"echo always one"}"#),
        tool("read", r#"{"path":"a.txt"}"#),
        text("Done."),
    ]);
    let n = r.ends();
    r.send("go");
    r.wait("permission", r#""type":"permission""#, 1);
    r.entries();
    let answer = "/api/permissions/{perm}";
    r.call("POST", answer, r#"{"decision":"maybe"}"#);
    r.call("POST", answer, r#"{"decision":"once"}"#);
    r.call("POST", answer, r#"{"decision":"once"}"#);
    decide(
        r,
        2,
        r#"{"decision":"deny","reason":"not <that> & not now"}"#,
    );
    decide(r, 3, r#"{"decision":"deny"}"#);
    decide(r, 4, r#"{"decision":"always","prefix":"echo always"}"#);
    r.ended(n);
    r.call("GET", "/api/allowlist?project={project}", "");
    r.entries();
}

fn allowlist(r: &mut Run) {
    r.file(r.home.join("allowlist.json"), "{}");
    r.session();
    r.fake.queue([
        tool("bash", r#"{"command":"git status"}"#),
        tool("write", r#"{"path":"ok.txt","content":"x"}"#),
        tool("write", r#"{"path":".git/hooks/pre-commit","content":"x"}"#),
        tool("bash", r#"{"command":"git status"}"#),
        tool("bash", r#"{"command":"git status; echo x"}"#),
        tool("bash", r#"{"command":"git statusx"}"#),
        text("Done."),
    ]);
    let n = r.ends();
    r.send("go");
    decide(r, 1, r#"{"decision":"always","prefix":"git status"}"#);
    decide(r, 2, r#"{"decision":"once"}"#);
    decide(r, 3, r#"{"decision":"deny"}"#);
    decide(r, 4, r#"{"decision":"always","prefix":"echo"}"#);
    r.call("POST", "/api/permissions/{perm}", r#"{"decision":"deny"}"#);
    r.ended(n);
    r.call(
        "DELETE",
        "/api/allowlist",
        r#"{"project":"{project}","prefix":"git status"}"#,
    );
    r.call(
        "DELETE",
        "/api/allowlist",
        r#"{"project":"{project}","prefix":"nothing"}"#,
    );
    r.call("GET", "/api/allowlist?project={project}", "");
}

fn outside_project(r: &mut Run) {
    r.file(r.root.join("outside.txt"), "secret\n");
    r.session();
    r.fake.queue([
        tool("read", r#"{"path":"../outside.txt"}"#),
        tool("grep", r.expand(r#"{"text":"secret","path":"{root}"}"#)),
        tool("write", r#"{"path":"../made.txt","content":"x"}"#),
        text("Done."),
    ]);
    let n = r.ends();
    r.send("go");
    decide(r, 1, r#"{"decision":"once"}"#);
    r.quiet(200);
    decide(r, 2, r#"{"decision":"deny"}"#);
    decide(r, 3, r#"{"decision":"once"}"#);
    r.ended(n);
}

fn removed_rule(r: &mut Run) {
    r.session();
    r.call(
        "PUT",
        "/api/sessions/{s}/permissions",
        r#"{"permissions":"full"}"#,
    );
    r.call(
        "PUT",
        "/api/sessions/{s}/permissions",
        r#"{"permissions":"sometimes"}"#,
    );
    r.fake
        .queue([tool("bash", r#"{"command":"echo free"}"#), text("Done.")]);
    let n = r.ends();
    r.send("go");
    if r.until_or_end("a permission or the end", n, || {
        r.count("permission", "") > 0
    }) {
        r.call("POST", "/api/permissions/{perm}", r#"{"decision":"once"}"#);
    }
    r.ended(n);
    r.call(
        "POST",
        "/api/permissions/perm_aaaaaaaaaaaa",
        r#"{"decision":"once"}"#,
    );
}

fn question_checks(r: &mut Run) {
    r.session();
    r.fake.queue([
        tool("ask_user_question", r#"{"questions":[{"question":"Which <one>?","header":"H","multi_select":false,"options":[{"label":"A","description":"first & best"},{"label":"B"}]}]}"#),
        text("Done."),
    ]);
    let n = r.ends();
    r.send("ask me");
    r.wait("question", "", 1);
    r.entries();
    let answer = "/api/questions/{q}";
    r.call("POST", answer, r#"{"options":[0,1],"text":""}"#);
    r.call("POST", answer, r#"{"options":[5],"text":""}"#);
    r.call("POST", answer, r#"{"options":[],"text":""}"#);
    r.call(
        "POST",
        "/api/questions/ask_aaaaaaaaaaaa",
        r#"{"options":[0]}"#,
    );
    r.send("a message while asked");
    r.settle();
    r.call("POST", answer, r#"{"options":[1],"text":"with <a> note"}"#);
    r.ended(n);
    r.settle();
    r.entries();
}

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario::new("perm_ask_answers", ask_answers),
        Scenario::new("perm_allowlist", allowlist).setup(set(json!({"permissions": "allowlist"}))),
        Scenario::new("perm_outside_project", outside_project),
        Scenario::new("perm_web_search", |r| {
            r.session();
            r.fake
                .queue([tool("web_search", r#"{"query":"q <1>"}"#), text("Done.")]);
            let n = r.ends();
            r.send("go");
            decide(r, 1, r#"{"decision":"once"}"#);
            r.ended(n);
        })
        .setup(search_on),
        // Only one of the two reads asks: two cards from calls running at once
        // come in either order.
        Scenario::new("perm_parallel_reads_outside", |r| {
            r.file("in.txt", "1\n");
            r.file(r.root.join("o2"), "2\n");
            r.session();
            let read = |path: &str| call("read", format!(r#"{{"path":"{path}"}}"#));
            r.fake.queue([
                Reply::default().and_calls(vec![read("in.txt"), read("../o2")]),
                text("Done."),
            ]);
            let n = r.ends();
            r.send("go");
            decide(r, 1, r#"{"decision":"deny"}"#);
            r.ended(n);
        }),
        Scenario::new("perm_project_removed_rule", removed_rule),
        Scenario::new("question_checks", question_checks),
    ]
}
