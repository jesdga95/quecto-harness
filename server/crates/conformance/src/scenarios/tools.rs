use super::*;
use crate::mcp::ONE_PIXEL;
use crate::reply::{Reply, call, calls, status, text};
use base64::{Engine, prelude::BASE64_STANDARD};
use std::os::unix::fs::symlink;

/// Plays one reply of calls after another and then a final word.
fn tool_run(name: &str, replies: Vec<Reply>) -> Scenario {
    Scenario::new(name, move |r| {
        r.session();
        for mut reply in replies.clone() {
            for c in &mut reply.calls {
                c.args = r.expand(&c.args);
            }
            r.fake.queue([reply]);
        }
        r.fake.queue(repeated(text("Done."), 6));
        r.say("go");
        r.quiet(500);
        r.entries();
    })
    .full()
}

fn fixtures(r: &mut Run) {
    r.file("a.txt", "one\ntwo\nthree\n");
    r.file("long.txt", lines(900, |i| format!("line {i}")));
    r.file("wide.txt", "é".repeat(1500) + "\nshort\n");
    r.file(
        "big.txt",
        lines(3000, |i| format!("row {i} {}", "x".repeat(60))),
    );
    r.file("empty.txt", "");
    r.file("bin.dat", "a\0b");
    let latin: &[u8] = b"caf\xe9 caf\xe9 and more plain text to get past the sniff threshold so that it reads as text ";
    r.file(
        "latin.txt",
        [latin, "a".repeat(300).as_bytes(), b"\n"].concat(),
    );
    r.file("crlf.txt", "a\r\nb\r\nc\r\n");
    r.file("noeol.txt", "tail");
    r.file("sub/deep/code.go", "package deep\n\n// Widget does <things> & more.\ntype Widget struct{}\n\nfunc NewWidget() *Widget { return nil }\n");
    r.file(
        "sub/deep/code_test.go",
        "package deep\n\nfunc TestWidget() { NewWidget() }\n",
    );
    r.file("node_modules/x/index.js", "Widget\n");
    r.file(
        "many.txt",
        format!("needle {}\n", "y".repeat(300)).repeat(80),
    );
    r.file(
        "shot.png",
        BASE64_STANDARD.decode(ONE_PIXEL).unwrap_or_default(),
    );
    r.file("fake.png", "not an image");
    r.file("dir/.keep", "");
}

/// Keeps the state folder inside the project.
fn state_in_project(r: &mut Run) {
    r.home = r.project.join(".quecto-harness");
    let _ = std::fs::create_dir_all(&r.home);
}

fn files() -> Vec<Scenario> {
    vec![
        tool_run("tool_read", vec![
            calls("read", &[
                r#"{"path":"a.txt"}"#, r#"{"path":"a.txt","offset":2,"limit":1}"#, r#"{"path":"a.txt","offset":9}"#,
                r#"{"path":"a.txt","offset":0,"limit":-1}"#, r#"{"path":"long.txt"}"#, r#"{"path":"long.txt","offset":890,"limit":50}"#,
                r#"{"path":"wide.txt"}"#, r#"{"path":"big.txt","limit":5000}"#, r#"{"path":"empty.txt"}"#, r#"{"path":"bin.dat"}"#,
                r#"{"path":"latin.txt"}"#, r#"{"path":"crlf.txt"}"#, r#"{"path":"noeol.txt"}"#, r#"{"path":"dir"}"#, r#"{"path":"nope"}"#,
                r#"{"path":""}"#, r#"{"path":"a\u0000b"}"#, r#"{"path":"{project}/a.txt"}"#, r#"{"path":"a.txt","offset":"2"}"#,
                r#"{"path":"a.txt","extra":1}"#, "{}", r#"{"path":"a.txt/b"}"#,
            ]),
            calls("read", &[r#"{"path":"a.txt"}"#]),
        ]).setup(fixtures),
        tool_run("tool_grep", vec![calls("grep", &[
            r#"{"name":"code*"}"#, r#"{"name":"*.go"}"#, r#"{"text":"Widget"}"#, r#"{"text":"func New\\w+\\("}"#,
            r#"{"text":"a{","name":"*.txt"}"#, r#"{"text":"needle"}"#, r#"{"text":"Widget","path":"sub"}"#, r#"{"name":"*.zzz"}"#,
            r#"{"text":"zzz_nothing"}"#, "{}", r#"{"name":"sub/**/code.go"}"#, r#"{"text":"widget"}"#,
            r#"{"text":"Widget","path":"nope"}"#, r#"{"name":"[","text":""}"#, r#"{"text":"("}"#,
        ])]).setup(fixtures),
        tool_run("tool_read_image", vec![
            calls("read_image", &[r#"{"path":"shot.png"}"#]),
            calls("read_image", &[r#"{"path":"fake.png"}"#, r#"{"path":"nope.png"}"#, r#"{"path":"dir"}"#, r#"{"path":""}"#]),
        ]).setup(fixtures),
        Scenario::new("tool_read_image_refused", |r| {
            r.session();
            r.fake.queue([
                calls("read_image", &[r#"{"path":"shot.png"}"#]),
                status(400, r#"{"error":{"message":"image input is not supported"}}"#),
                text("Without it."),
            ]);
            r.say("look");
            r.entries();
        }).full().setup(fixtures),
        tool_run("tool_write", vec![
            calls("write", &[
                "{\"path\":\"new/deep/file.txt\",\"content\":\"<a> & é\\n\"}", r#"{"path":"a.txt","content":"no"}"#,
                r#"{"path":"dir","content":"x"}"#, r#"{"path":"e.txt","content":""}"#, r#"{"path":"","content":"x"}"#,
                r#"{"path":"a.txt/x","content":"x"}"#,
            ]),
            calls("read", &[r#"{"path":"a.txt"}"#]),
            calls("write", &[r#"{"path":"a.txt","content":"replaced\nsecond"}"#]),
            calls("bash", &[r#"{"command":"printf changed >> a.txt"}"#]),
            calls("write", &[r#"{"path":"a.txt","content":"again"}"#]),
        ]).setup(fixtures),
        tool_run("tool_edit", vec![
            calls("edit", &[r#"{"path":"a.txt","old_string":"two","new_string":"2"}"#]),
            calls("read", &[r#"{"path":"a.txt"}"#, r#"{"path":"crlf.txt"}"#, r#"{"path":"many.txt","limit":1}"#]),
            calls("edit", &[
                r#"{"path":"a.txt","old_string":"two","new_string":"TWO <&>"}"#, r#"{"path":"a.txt","old_string":"absent","new_string":"x"}"#,
                r#"{"path":"a.txt","old_string":"TWO","new_string":"TWO"}"#, r#"{"path":"a.txt","old_string":"","new_string":"x"}"#,
                r#"{"path":"a.txt"}"#, r#"{"path":"many.txt","old_string":"needle","new_string":"pin"}"#,
                r#"{"path":"many.txt","old_string":"needle","new_string":"pin","replace_all":true}"#,
                r#"{"path":"crlf.txt","old_string":"a\nb","new_string":"A\nB"}"#,
                r#"{"path":"a.txt","edits":[{"old_string":"one","new_string":"1"},{"old_string":"nope","new_string":"x"},{"old_string":"three","new_string":"3"}]}"#,
                r#"{"path":"a.txt","edits":[]}"#, r#"{"path":"nope","old_string":"a","new_string":"b"}"#,
                r#"{"path":"a.txt","edits":[{"old_string":"1","new_string":"one"}],"old_string":"3","new_string":"x"}"#,
            ]),
        ]).setup(fixtures),
    ]
}

fn commands() -> Vec<Scenario> {
    vec![
        tool_run("tool_bash", vec![calls("bash", &[
            r#"{"command":"echo out; echo err >&2; exit 3"}"#, r#"{"command":"printf ''"}"#, r#"{"command":"pwd; echo $0"}"#,
            r#"{"command":"kill -TERM $$"}"#, r#"{"command":"kill -KILL $$"}"#, r#"{"command":""}"#, r#"{"command":"   "}"#, "{}",
            r#"{"command":"printf 'a\\377b'"}"#, r#"{"command":"cd sub && ls"}"#, r#"{"command":"nope_not_a_command"}"#,
            r#"{"command":"sleep 5","timeout_s":1}"#, r#"{"command":"echo quick","timeout_s":99999}"#,
            r#"{"command":"echo quick","timeout_s":-1}"#,
        ])]).setup(fixtures),
        tool_run("tool_bash_truncation", vec![
            calls("bash", &[r#"{"command":"i=1; while [ $i -le 200 ]; do echo \"line $i\"; i=$((i+1)); done"}"#]),
            calls("bash", &[r#"{"command":"i=1; while [ $i -le 3000 ]; do printf 'é%d ' $i; i=$((i+1)); done"}"#]),
        ]).setup(set(json!({"output_limit_bytes": 1024}))),
        // Each command ends at a moment the turn is known to be at rest or held,
        // so its report arrives at the same place every run.
        Scenario::new("tool_bash_background", |r| {
            r.session();
            r.fake.queue([
                calls("bash", &[r#"{"command":"sleep 1; echo bg-done","background":true}"#]),
                calls("processes", &["{}"]).gate("quick", 0),
                calls("bash", &[r#"{"command":"echo slow; sleep 6; echo end"}"#]),
                calls("bash", &[r#"{"command":"sleep 11"}"#]),
            ]);
            r.fake.queue(repeated(text("Done."), 6));
            r.send("go");
            r.wait("proc_end", r#""id":"p-1""#, 1);
            r.quiet(300);
            r.fake.release("quick");
            for id in ["p-2", "p-3"] {
                r.wait("message", &format!(r#""id":"{id}""#), 1);
                r.quiet(600);
            }
            r.idle();
            r.entries();
        }).full().setup(set(json!({"background_after_s": 1}))),
        Scenario::new("tool_processes_api", processes).full(),
    ]
}

fn processes(r: &mut Run) {
    r.session();
    let list = "/api/sessions/{s}/processes";
    r.call("GET", list, "");
    let up = call(
        "bash",
        r#"{"command":"echo up; sleep 60","background":true}"#,
    );
    r.fake
        .queue([Reply::default().and_calls(vec![up; 9]), text("Started.")]);
    r.fake.queue(repeated(text("Noted."), 20));
    r.say("go");
    r.quiet(500);
    r.call("GET", list, "");
    r.call("GET", "/api/sessions/{s}/processes/p-1/output", "");
    r.call("GET", "/api/sessions/{s}/processes/p-99/output", "");
    r.call("POST", "/api/sessions/{s}/processes/p-99/stop", "");
    // Each stop is let finish its own turn before the next, so that no report
    // lands inside another's.
    for i in 1..=8 {
        let n = r.ends();
        r.call(
            "POST",
            &format!("/api/sessions/{{s}}/processes/p-{i}/stop"),
            "",
        );
        r.wait("message", &format!(r#""id":"p-{i}""#), 1);
        r.ended(n);
    }
    r.quiet(3000);
    r.call("GET", list, "");
    r.entries();
}

const SEARCH_ERRORS: [&str; 6] = [
    r#"401 {"error":"Invalid API key","tag":"INVALID_API_KEY"}"#,
    r#"402 {"x402Version":2}"#,
    "500 <html>broken</html>",
    "200 not json",
    r#"200 {"results":[]}"#,
    "503 ",
];

fn search_errors(r: &mut Run) {
    r.session();
    for i in 0..7 {
        r.fake
            .queue([calls("web_search", &[&format!(r#"{{"query":"q{i}"}}"#)])]);
    }
    r.fake.queue([text("Done.")]);
    r.say("search");
    r.entries();
}

fn remember(r: &mut Run) {
    r.session();
    let long = format!(r#"{{"note":"{}"}}"#, "n".repeat(4100));
    r.fake.queue([
        calls(
            "remember",
            &[
                r#"{"note":"Answer in <Spanish>"}"#,
                r#"{"note":"Answer in <Spanish>"}"#,
                r#"{"note":"two\nlines"}"#,
                r#"{"note":""}"#,
                "{}",
                &long,
                r#"{"forget":"not saved"}"#,
                r#"{"note":"second"}"#,
                r#"{"forget":"second"}"#,
                r#"{"note":"a","forget":"b"}"#,
            ],
        ),
        text("Done."),
    ]);
    r.say("remember");
    r.call("GET", "/api/memory", "");
    r.session();
    r.fake.queue([text("I know.")]);
    r.say("what do you know");
}

fn settings() -> Vec<Scenario> {
    let too_many = format!(
        r#"{{"todos":[{}]}}"#,
        [r#"{"content":"c","status":"pending"}"#; 21].join(",")
    );
    let search = vec![calls(
        "web_search",
        &[
            r#"{"query":"a <b> & c"}"#,
            r#"{"query":"full","full":true,"since":"2025-01-01"}"#,
            r#"{"query":""}"#,
            r#"{"query":"x","since":"yesterday"}"#,
            "{}",
        ],
    )];
    vec![
        tool_run("tool_search", search)
            .setup(search_on)
            .sort_posts(),
        Scenario::new("tool_search_errors", search_errors)
            .full()
            .setup(search_on)
            .setup(|r| {
                let mut answers: Vec<String> = SEARCH_ERRORS.map(String::from).to_vec();
                answers.insert(
                    5,
                    format!(
                        r#"200 {{"results":[{{"url":"u","text":"{}"}}]}}"#,
                        "long ".repeat(3000)
                    ),
                );
                r.fake.state().search = answers;
            }),
        Scenario::new("tool_remember", remember).full(),
        tool_run(
            "tool_schedule",
            vec![calls(
                "schedule",
                &[
                    r#"{"name":"N <1>","prompt":"p","repeat":"daily","time":"23:59"}"#,
                    r#"{"name":"w","prompt":"p","repeat":"weekly","time":"09:00","day":"friday"}"#,
                    r#"{"name":"o","prompt":"p","repeat":"once","time":"09:00","date":"2001-01-01"}"#,
                    r#"{"name":"o","prompt":"p","repeat":"once","time":"09:00","date":"2099-01-01"}"#,
                    r#"{"name":"","prompt":"p","repeat":"daily","time":"09:00"}"#,
                    r#"{"name":"x","prompt":"p","repeat":"hourly","time":"09:00"}"#,
                    r#"{"name":"x","prompt":"p","repeat":"daily","time":"9am"}"#,
                    "{}",
                    r#"{"name":"z","prompt":"p","repeat":"daily","time":"09:00","zone":"Mars/Base"}"#,
                ],
            )],
        ),
        tool_run(
            "tool_todo",
            vec![calls(
                "todo_write",
                &[
                    r#"{"todos":[{"content":"a","status":"in_progress"}]}"#,
                    r#"{"todos":[{"content":"a","status":"done"}]}"#,
                    r#"{"todos":[{"content":"","status":"pending"}]}"#,
                    r#"{"todos":[{"content":"a","status":"pending","x":1}]}"#,
                    r#"{"todos":[{"content":"a","status":"in_progress"},{"content":"b","status":"in_progress"}]}"#,
                    r#"{"todos":[{"content":"a","status":"pending"},{"content":"b","status":"completed"}]}"#,
                    r#"{"todos":"all"}"#,
                    r#"{"todos":[]}"#,
                    "{}",
                    &too_many,
                ],
            )],
        ),
        tool_run(
            "tool_ask_errors",
            vec![calls(
                "ask_user_question",
                &[
                    r#"{"questions":[]}"#,
                    r#"{"questions":[{"question":"","options":[{"label":"a"},{"label":"b"}]}]}"#,
                    r#"{"questions":[{"question":"q","options":[{"label":""},{"label":"b"}]}]}"#,
                    r#"{"questions":[{"question":"q","options":[{"label":"a"},{"label":"b"},{"label":"c"},{"label":"d"},{"label":"e"}]}]}"#,
                    "{}",
                ],
            )],
        ),
    ]
}

fn state_folder() -> Vec<Scenario> {
    let mut other_case = Scenario::new("tool_state_folder_other_case", |r| {
        r.session();
        r.fake.queue([
            calls("read", &[r#"{"path":".QUECTO-HARNESS/token"}"#]),
            text("Done."),
        ]);
        r.say("read it");
        if r.count("tool_output", "conformance-token") > 0 {
            r.fail("read returned the session token");
        }
        if cfg!(target_os = "macos")
            && r.count("tool_output", "path is in the harness state folder") == 0
        {
            r.fail("read did not refuse with the state folder message");
        }
        r.no_state = true;
    })
    .full()
    .setup(state_in_project);
    other_case.unrecorded = true;
    vec![
        tool_run(
            "tool_state_folder_hidden",
            vec![
                calls(
                    "read",
                    &[
                        r#"{"path":".quecto-harness/token"}"#,
                        r#"{"path":".quecto-harness/config.json"}"#,
                        r#"{"path":".quecto-harness/../.quecto-harness/token"}"#,
                    ],
                ),
                calls(
                    "write",
                    &[r#"{"path":".quecto-harness/new","content":"x"}"#],
                ),
                calls(
                    "grep",
                    &[r#"{"text":"conformance-token"}"#, r#"{"name":"token"}"#],
                ),
            ],
        )
        .setup(state_in_project),
        other_case,
        tool_run(
            "tool_symlinks",
            vec![
                calls(
                    "read",
                    &[
                        r#"{"path":"link/s.txt"}"#,
                        r#"{"path":"state/token"}"#,
                        r#"{"path":"loop"}"#,
                    ],
                ),
                calls("write", &[r#"{"path":"link/new.txt","content":"x"}"#]),
            ],
        )
        .setup(|r| {
            r.file(r.root.join("elsewhere/s.txt"), "s\n");
            let _ = symlink(r.root.join("elsewhere"), r.project.join("link"));
            let _ = symlink("loop", r.project.join("loop"));
            let _ = symlink(&r.home, r.project.join("state"));
        }),
    ]
}

pub fn scenarios() -> Vec<Scenario> {
    [files(), commands(), settings(), state_folder()]
        .into_iter()
        .flatten()
        .collect()
}
