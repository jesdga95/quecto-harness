use super::*;
use crate::mcp::{ONE_PIXEL, js};
use crate::record::{hex_id, merge as merge_events};
use crate::reply::{status, text};
use crate::run::Sink;
use base64::{Engine, prelude::BASE64_STANDARD};

fn api(name: &str, specs: &'static [&'static str]) -> Scenario {
    Scenario::new(name, move |r| {
        r.calls(specs);
        r.settle();
    })
}

fn git_output(r: &Run, args: &[&str]) -> String {
    let out = r.command("git").args(args).current_dir(&r.project).output();
    match out {
        Ok(out) => {
            let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
            if !out.status.success() {
                r.fail(format!("git {args:?}: {}: {said}", out.status));
            }
            said
        }
        Err(e) => {
            r.fail(format!("git {args:?}: {e}"));
            String::new()
        }
    }
}

fn git(r: &Run, args: &[&str]) {
    git_output(r, args);
}

/// Records what git says.
fn git_log(r: &Run, args: &[&str]) {
    let out = git_output(r, args);
    r.record(format!("> git {}\n{out}", args.join(" ")));
}

fn auth(r: &mut Run) {
    let good = r.token.clone();
    r.token = "wrong".into();
    r.calls(&["GET /api/state", "GET /api/events/sessions"]);
    r.call("GET", &format!("/api/state?token={good}"), "");
    let state = |header, value: &str| {
        r.call_with("GET", "/api/state", "", &[(header, value)]);
    };
    state("Cookie", &format!("qh={good}"));
    state("Cookie", "qh=wrong");
    r.token = good.clone();
    let state = |header, value: &str| {
        r.call_with("GET", "/api/state", "", &[(header, value)]);
    };
    state("Host", "evil.example");
    state("Host", "localhost:1");
    state("Origin", "http://evil.example");
    state("Origin", "{server}");
    state("Sec-Fetch-Site", "cross-site");
    r.call("OPTIONS", "/api/state", "");
    r.call("GET", "/", "");
    r.call("GET", &format!("/?token={good}"), "");
    r.call("GET", "/?token=wrong", "");
    r.calls(&[
        "GET /api/nothing",
        "DELETE /api/state",
        "POST /api/sessions {",
        "POST /api/sessions []",
        "POST /api/sessions",
    ]);
}

const UNKNOWN_IDS: &[&str] = &[
    "GET /api/sessions/sess_aaaaaaaaaaaaaaaa",
    "GET /api/sessions/..%2f..%2ftoken",
    "PUT /api/sessions/sess_aaaaaaaaaaaaaaaa {\"title\":\"x\"}",
    "DELETE /api/sessions/sess_aaaaaaaaaaaaaaaa",
    "POST /api/sessions/sess_aaaaaaaaaaaaaaaa/message {\"text\":\"x\"}",
    "POST /api/sessions/sess_aaaaaaaaaaaaaaaa/stop",
    "POST /api/sessions/sess_aaaaaaaaaaaaaaaa/compact",
    "GET /api/sessions/sess_aaaaaaaaaaaaaaaa/processes",
    "GET /api/files/file_aaaaaaaaaaaaaaaa",
    "GET /api/files/nope",
    "POST /api/permissions/nope {\"decision\":\"once\"}",
    "POST /api/questions/nope {}",
    "PUT /api/agents/nope {}",
    "DELETE /api/agents/nope",
    "POST /api/agents/nope/select",
    "PUT /api/routines/nope {}",
    "DELETE /api/routines/nope",
    "POST /api/routines/nope/run",
    "POST /api/sessions {\"project\":\"/not/added\"}",
    "GET /api/events?session=sess_aaaaaaaaaaaaaaaa&from=x",
];

fn project_tree(r: &mut Run) {
    r.file("src/main.go", "package main\n");
    r.file("src/util.go", "x");
    r.file("README.md", "x");
    r.file(".gitignore", "ignored/\n*.log\n");
    r.file("ignored/a", "x");
    r.file("b.log", "x");
    r.file(r.root.join("other/f"), "x");
}

fn projects(r: &mut Run) {
    r.calls(&[
        r#"POST /api/projects {"path":"{root}/other"}"#,
        r#"POST /api/projects {"path":"{root}/other/"}"#,
        r#"POST /api/projects {"path":"{root}/nope"}"#,
        r#"POST /api/projects {"path":"relative"}"#,
        r#"POST /api/projects {"path":"{root}/other/f"}"#,
        r#"POST /api/projects {"path":""}"#,
        r#"PUT /api/projects {"paths":["{root}/other","{project}"]}"#,
        r#"PUT /api/projects {"paths":["{root}/other"]}"#,
        "GET /api/state",
        "GET /api/projects/files?project={project}&q=",
        "GET /api/projects/files?project={project}&q=main",
        "GET /api/projects/files?project={project}&q=SRC/",
        "GET /api/projects/files?project={project}&q=zzz",
        "GET /api/projects/files?project=/nope&q=x",
    ]);
    r.session();
    r.calls(&[
        "GET /api/sessions",
        "GET /api/sessions?project={root}/other",
        r#"DELETE /api/projects {"path":"{project}"}"#,
        "GET /api/sessions",
        r#"DELETE /api/projects {"path":"{project}"}"#,
    ]);
}

fn agents(r: &mut Run) {
    r.calls(&[
        "GET /api/agents",
        r#"POST /api/agents {"name":"Second","url":"{model}","protocol":"chat","key":"k","model":"test-model"}"#,
        r#"POST /api/agents {"name":"","url":"{model}"}"#, r#"POST /api/agents {"name":"x","url":"ftp://x"}"#,
        r#"POST /api/agents {"name":"x","url":"{model}","protocol":"smoke"}"#,
        r#"POST /api/agents {"name":"x","url":"{model}","temperature":9}"#, r#"POST /api/agents {"name":"Second","url":"{model}"}"#,
        r#"POST /api/agents/probe {"url":"{model}","protocol":"llamacpp","key":"k"}"#,
        r#"POST /api/agents/probe {"url":"http://127.0.0.1:1","protocol":"chat"}"#,
        r#"POST /api/agents/probe {"url":"nope","protocol":"chat"}"#, r#"POST /api/agents/probe {"agent":"agt_aaaaaaaaaaaaaaaa"}"#,
    ]);
    let agents = r.call_json("GET", "/api/agents", "");
    if let Some(id) = agents["agents"][1]["id"].as_str() {
        r.set("second", id);
    }
    r.calls(&[
        r#"PUT /api/agents/{second} {"name":"Renamed","effort":"high","max_tokens":100,"top_k":5,"max_context":1000,"concurrency":4}"#,
        r#"PUT /api/agents/{second} {"temperature":0.5}"#, r#"PUT /api/agents/{second} {"temperature":null,"max_tokens":null}"#,
        r#"PUT /api/agents/{second} {"effort":"max"}"#, r#"PUT /api/agents/{second} {"concurrency":99}"#,
        r#"PUT /api/agents/{second} {"calls":["agt_aaaaaaaaaaaaaaaa","nope"]}"#, "POST /api/agents/{second}/select",
        "GET /api/state", r#"PUT /api/agents/{second} {"enabled":false}"#, "POST /api/agents/{second}/select",
        "DELETE /api/agents/{second}", "DELETE /api/agents/agt_aaaaaaaaaaaaaaaa", "GET /api/agents", "GET /api/models",
    ]);
    r.calls(&[r#"POST /api/sessions {"project":"{project}"}"#]);
}

fn config(r: &mut Run) {
    r.calls(&[
        "GET /api/state",
        r#"PUT /api/config {"permissions":"full","toolset":"minimal","compact_at":0.5,"shell":"/bin/sh","command_timeout_s":60,"background_after_s":0,"output_limit_bytes":2048,"max_tool_calls":0,"subagent_wait":true,"listen":"127.0.0.1:9000"}"#,
        r#"PUT /api/config {"permissions":"some"}"#, r#"PUT /api/config {"toolset":"huge"}"#,
        r#"PUT /api/config {"toolset":"custom","tools":[]}"#, r#"PUT /api/config {"toolset":"custom","tools":["nope"]}"#,
        r#"PUT /api/config {"compact_at":0.01}"#, r#"PUT /api/config {"compact_at":1}"#, r#"PUT /api/config {"shell":"sh"}"#,
        r#"PUT /api/config {"shell":"/no/such"}"#, r#"PUT /api/config {"command_timeout_s":0}"#,
        r#"PUT /api/config {"command_timeout_s":3601}"#, r#"PUT /api/config {"background_after_s":-1}"#,
        r#"PUT /api/config {"output_limit_bytes":1}"#, r#"PUT /api/config {"max_tool_calls":1001}"#,
        r#"PUT /api/config {"listen":"nope"}"#, r#"PUT /api/config {"unknown":1}"#, "PUT /api/config {}", "GET /api/state",
        "GET /api/tools", "GET /api/fs/picked",
    ]);
}

const SEARCH_SETTINGS: &[&str] = &[
    r#"PUT /api/search {"provider":"exa","providers":[{"name":"exa","url":"{model}","key":"k"}],"max_hits":3,"max_chars":1000,"timeout_s":5}"#,
    r#"POST /api/search/probe {"provider":"exa","url":"{model}","key":"k"}"#,
    r#"POST /api/search/probe {"provider":"exa","url":"{model}","key":""}"#,
    r#"POST /api/search/probe {"provider":"bing"}"#,
    r#"PUT /api/search {"max_hits":0}"#,
    r#"PUT /api/search {"max_hits":26}"#,
    r#"PUT /api/search {"max_chars":1}"#,
    r#"PUT /api/search {"timeout_s":121}"#,
    r#"PUT /api/search {"provider":"bing"}"#,
    r#"PUT /api/search {"paused":true}"#,
    r#"PUT /api/search {"provider":""}"#,
    "GET /api/state",
];

fn memory(r: &mut Run) {
    let long = format!(
        r#"PUT /api/memory {{"base":["one <a>","two"],"notes":["{}"]}}"#,
        "m".repeat(5000)
    );
    r.calls(&[
        "GET /api/memory",
        r#"PUT /api/memory {"base":[],"notes":["one <a>"," two ",""]}"#,
        r#"PUT /api/memory {"base":[],"notes":["x"]}"#,
        &long,
        "GET /api/memory",
        r#"PUT /api/memory {"notes":["y"],"replace":true}"#,
    ]);
    r.settle();
}

fn served_files(r: &mut Run) {
    r.file("a.txt", "alpha <&>\n");
    r.file("d/b.md", "# b");
    r.file("page.html", "<p>x</p>");
    r.file("pic.svg", "<svg xmlns='http://www.w3.org/2000/svg'/>");
    r.file(
        "shot.png",
        BASE64_STANDARD.decode(ONE_PIXEL).unwrap_or_default(),
    );
    r.file("bin", "\x00\x01");
    r.file("large.txt", "x".repeat(3 << 20));
    r.file(r.root.join("out.txt"), "o");
}

fn paste_and_files(r: &mut Run) {
    r.calls(&[
        r#"POST /api/fs/paste {"name":"../../evil","data":"aGk="}"#,
        r#"POST /api/fs/paste {"name":"","data":"aGk="}"#,
        r#"POST /api/fs/paste {"name":"a","data":"!!"}"#,
        r#"POST /api/fs/paste {"name":"a","data":""}"#,
    ]);
    r.session();
    let get = |query: &str| {
        r.call("GET", &format!("/api/sessions/{{s}}/{query}"), "");
    };
    for p in [
        "a.txt",
        "d/b.md",
        "page.html",
        "pic.svg",
        "shot.png",
        "bin",
        "large.txt",
        "nope",
        "d",
        "../out.txt",
        "",
        "/etc/hosts",
    ] {
        get(&format!("file?path={p}"));
    }
    for p in ["a.txt", "page.html", "pic.svg", "shot.png", "../out.txt"] {
        get(&format!("file?raw=1&path={p}"));
    }
    for p in ["", "d", "a.txt", "nope", ".."] {
        get(&format!("dir?path={p}"));
    }
    r.calls(&[
        r#"POST /api/sessions/{s}/files/explode {"path":"a.txt"}"#,
        r#"POST /api/sessions/{s}/files/open {"path":"nope"}"#,
        r#"POST /api/sessions/{s}/files/open {"path":"../out.txt"}"#,
        r#"POST /api/sessions/{s}/files/reveal {"path":""}"#,
    ]);
    let image = r.paste(
        "p.png",
        &BASE64_STANDARD.decode(ONE_PIXEL).unwrap_or_default(),
    );
    r.fake.queue([text("ok")]);
    let n = r.ends();
    r.call(
        "POST",
        "/api/sessions/{s}/message",
        &js(&json!({"text": "see", "attachments": [image]})),
    );
    r.ended(n);
    let saved = r.call("GET", "/api/sessions/{s}", "");
    let file = crate::record::pattern("file_[a-z2-7]{16}");
    if let Some(found) = file.find(&saved) {
        r.set("file", &String::from_utf8_lossy(found.as_bytes()));
        r.call("GET", "/api/files/{file}", "");
    }
    r.call("DELETE", "/api/sessions/{s}", "");
    r.calls(&["GET /api/files/{file}", "GET /api/sessions"]);
}

fn events_replay(r: &mut Run) {
    r.session();
    r.fake.queue([text("one two three")]);
    r.say("hi");
    let id = r.session.clone();
    for query in ["from=3", "from=100000"] {
        let saved = r.log().events.insert(id.clone(), Vec::new());
        r.stream(
            &format!("/api/events?session={id}&{query}"),
            Sink::Again(id.clone()),
        );
        r.quiet(300);
        let got = {
            let mut log = r.log();
            let got = log.events.insert(id.clone(), saved.unwrap_or_default());
            merge_events(&got.unwrap_or_default(), &[])
        };
        r.record([format!("> events {query}\n").into_bytes(), got.join(&b'\n')].concat());
    }
}

fn routines(r: &mut Run) {
    let post = |fields: &str| format!("POST /api/routines {{{fields}}}");
    let daily = r#""project":"{project}","prompt":"x","repeat":"daily","time":"09:00""#;
    let posts = [
        r#""name":"N <1>","project":"{project}","prompt":"do it","repeat":"daily","time":"09:00","mode":"full","enabled":false"#.into(),
        format!(r#""name":"",{daily}"#),
        r#""name":"a","project":"/nope","prompt":"x","repeat":"daily","time":"09:00""#.into(),
        r#""name":"a","project":"{project}","prompt":"x","repeat":"sometimes","time":"09:00""#.into(),
        r#""name":"a","project":"{project}","prompt":"x","repeat":"daily","time":"25:00""#.into(),
        r#""name":"a","project":"{project}","prompt":"x","repeat":"weekly","time":"09:00","day":9"#.into(),
        r#""name":"a","project":"{project}","prompt":"x","repeat":"once","time":"09:00","date":"1999-01-01","enabled":true"#.into(),
        format!(r#""name":"a",{daily},"mode":"wild""#),
        format!(r#""name":"a",{daily},"zone":"Nowhere/X","enabled":true"#),
    ];
    r.calls(&["GET /api/routines"]);
    for fields in posts {
        r.calls(&[&post(&fields)]);
    }
    let list = r.call("GET", "/api/routines", "");
    let Some(id) = hex_id(&list) else {
        return r.fail(format!("no routine id: {}", String::from_utf8_lossy(&list)));
    };
    r.set("rt", &id);
    r.fake.queue([text("Ran.")]);
    r.calls(&[
        r#"PUT /api/routines/{rt} {"name":"Renamed","project":"{project}","prompt":"do it","repeat":"once","time":"09:00","date":"2099-01-01","mode":"ask","enabled":true}"#,
        "POST /api/routines/{rt}/run",
    ]);
    r.quiet(500);
    r.calls(&[
        "GET /api/routines",
        "GET /api/sessions",
        "DELETE /api/routines/{rt}",
        "GET /api/routines",
    ]);
}

fn repository(r: &mut Run) {
    r.calls(&[
        "GET /api/git?project={project}",
        "GET /api/git/log?project={project}",
        r#"POST /api/git/commit {"project":"{project}","message":"m"}"#,
        r#"POST /api/git/init {"project":"/nope"}"#,
        r#"POST /api/git/init {"project":"{project}"}"#,
        "GET /api/git?project={project}",
    ]);
    git(r, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    let thirty = lines(30, |i| format!("line {i}"));
    r.file("a.txt", &thirty);
    r.file("é \"q\".txt", "x\n");
    r.calls(&[
        "GET /api/git?project={project}",
        r#"POST /api/git/stage {"project":"{project}","paths":["a.txt"]}"#,
        r#"POST /api/git/commit {"project":"{project}","message":""}"#,
        r#"POST /api/git/commit {"project":"{project}","message":"First <commit>"}"#,
    ]);
    let changed = thirty.replacen("line 2\n", "line two\n", 1).replacen(
        "line 28\n",
        "line twenty-eight\n",
        1,
    );
    r.file("a.txt", changed);
    let log = r.call("GET", "/api/git/log?project={project}", "");
    if let Some(hash) = crate::record::pattern(r#""hash":"([0-9a-f]{40})""#).captures(&log) {
        r.set("hash", &String::from_utf8_lossy(&hash[1]));
    }
    r.call("GET", "/api/git/patch?project={project}&path=a.txt", "");
    r.calls(&[
        "GET /api/git/show?project={project}&hash={hash}",
        "GET /api/git/show?project={project}&hash=zzz",
        "GET /api/git/show?project={project}&hash=--all",
        "GET /api/git/patch?project={project}&path=../x",
        "GET /api/git?project={project}",
        "GET /api/git/branches?project={project}",
    ]);
    r.calls(&[
        r#"POST /api/git/hunk {"project":"{project}","action":"stage","hunk":{"path":"a.txt","index":0,"header":"@@ -1,5 +1,5 @@"}}"#,
        r#"POST /api/git/hunk {"project":"{project}","action":"stage","hunk":{"path":"a.txt","index":9,"header":"x"}}"#,
        r#"POST /api/git/hunk {"project":"{project}","action":"burn"}"#, "GET /api/git?project={project}",
        r#"POST /api/git/unstage {"project":"{project}","paths":["a.txt"]}"#,
        r#"POST /api/git/discard {"project":"{project}","paths":["a.txt"]}"#,
        r#"POST /api/git/stage {"project":"{project}","paths":[]}"#, r#"POST /api/git/stage {"project":"{project}","all":true}"#,
        r#"POST /api/git/stage {"project":"{project}","paths":["é \"q\".txt"]}"#,
        r#"POST /api/git/commit {"project":"{project}","message":"Add the quoted file"}"#,
    ]);
    // Only a tracked change is stashed here.
    r.file("a.txt", "stashed\n");
    r.calls(&[
        r#"POST /api/git/stash {"project":"{project}","message":"wip"}"#,
        "GET /api/git?project={project}",
    ]);
    r.file("a.txt", "second\n");
    r.calls(&[
        r#"POST /api/git/commit {"project":"{project}","message":"Second","all":true,"push":true}"#,
        r#"POST /api/git/checkout {"project":"{project}","branch":"feature","create":true}"#,
        r#"POST /api/git/checkout {"project":"{project}","branch":"main"}"#,
        r#"POST /api/git/checkout {"project":"{project}","branch":"-x"}"#,
        r#"POST /api/git/undo {"project":"{project}"}"#,
        r#"POST /api/git/fetch {"project":"{project}"}"#,
        r#"POST /api/git/pull {"project":"{project}"}"#,
        r#"POST /api/git/push {"project":"{project}"}"#,
        r#"POST /api/git/explode {"project":"{project}"}"#,
        "GET /api/git?project={project}",
    ]);
}

fn stash_untracked(r: &mut Run) {
    git(r, &["init", "-q", "-b", "main"]);
    r.file("a.txt", "a\n");
    git(r, &["add", "a.txt"]);
    git(r, &["commit", "-qm", "First"]);
    r.file("u.txt", "untracked\n");
    r.calls(&[
        r#"POST /api/git/stash {"project":"{project}"}"#,
        "GET /api/git?project={project}",
    ]);
    git_log(
        r,
        &[
            "stash",
            "show",
            "--include-untracked",
            "--name-only",
            "stash@{0}",
        ],
    );
}

fn commit_draft(r: &mut Run) {
    git(r, &["init", "-q", "-b", "main"]);
    r.file("a.txt", "a\n");
    git(r, &["add", "a.txt"]);
    r.session();
    let draft = "/api/sessions/{s}/git/draft";
    r.fake
        .queue([text("```\nAdd a file\n\nIt holds <a>.\n```")]);
    r.call("POST", draft, "");
    r.fake.queue([status(400, "{}")]);
    r.call("POST", draft, "");
    git(r, &["commit", "-qm", "x"]);
    r.call("POST", draft, "");
}

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario::new("api_auth", auth),
        api("api_unknown_ids", UNKNOWN_IDS),
        Scenario::new("api_projects", projects).setup(project_tree),
        Scenario::new("api_agents", agents),
        Scenario::new("api_config", config),
        api("api_search_settings", SEARCH_SETTINGS),
        Scenario::new("api_memory", memory),
        api(
            "api_memory_unreadable",
            &[
                "GET /api/memory",
                r#"PUT /api/memory {"notes":["fixed"],"replace":true}"#,
                "GET /api/memory",
            ],
        )
        .setup(|r| r.file(r.home.join("memory.md"), "z".repeat(5000))),
        Scenario::new("api_paste_and_files", paste_and_files).setup(served_files),
        Scenario::new("api_events_replay", events_replay),
        Scenario::new("api_routines", routines).full(),
        Scenario::new("api_git", repository).needs_git(),
        Scenario::new("api_git_stash_untracked", stash_untracked).needs_git(),
        Scenario::new("api_commit_draft", commit_draft).needs_git(),
    ]
}
