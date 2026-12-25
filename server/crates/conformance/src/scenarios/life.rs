//! Stops, restarts and starts that are refused.

use super::*;
use crate::record::replace;
use crate::reply::{Reply, call, text, texts, tool};
use crate::run::exit_text;
use gostd::Time;
use std::io::Read;
use std::process::{Command, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};

/// Runs a command with its output in one stream. None when it had to be killed.
fn bounded(mut cmd: Command, limit: Duration) -> std::io::Result<Option<(Vec<u8>, ExitStatus)>> {
    let (mut reader, writer) = std::io::pipe()?;
    cmd.stdout(writer.try_clone()?).stderr(writer);
    let mut child = cmd.spawn()?;
    // The command holds the writing end of the pipe until it is dropped.
    drop(cmd);
    let output = thread::spawn(move || {
        let mut out = Vec::new();
        let _ = reader.read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some((output.join().unwrap_or_default(), status)));
        }
        if Instant::now() > deadline {
            child.kill()?;
            child.wait()?;
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Stops the server partway through a turn and reads what the next one makes of
/// the files left behind.
fn cut(
    name: String,
    signal: i32,
    reply: Reply,
    kind: &'static str,
    holding: &'static str,
) -> Scenario {
    Scenario::new(name, move |r| {
        r.session();
        r.fake.queue([reply.clone()]);
        r.send("go");
        r.wait(kind, holding, 1);
        r.started(&reply);
        r.quiet(300);
        r.restart(signal);
        r.entries();
        r.follow(&r.session.clone());
        r.fake.queue([text("Back.")]);
        r.say("are you back");
        r.entries();
    })
}

fn cuts(how: &str, signal: i32) -> [Scenario; 4] {
    let command = Reply::default().and_calls(vec![
        call("bash", r#"{"command":"touch started; sleep 7"}"#),
        call("write", r#"{"path":"x","content":"y"}"#),
    ]);
    [
        cut(
            format!("{how}_at_permission"),
            signal,
            tool("bash", r#"{"command":"echo never"}"#),
            "permission",
            "",
        ),
        cut(
            format!("{how}_mid_reply"),
            signal,
            texts(&["half ", "rest"]).gate("never", 2),
            "delta",
            "half",
        ),
        cut(
            format!("{how}_in_command"),
            signal,
            command,
            "tool_start",
            "bash",
        )
        .full(),
        cut(
            format!("{how}_at_question"),
            signal,
            tool(
                "ask_user_question",
                r#"{"questions":[{"question":"q?","options":[{"label":"a"},{"label":"b"}]}]}"#,
            ),
            "question",
            "",
        ),
    ]
}

fn keeps_sessions(r: &mut Run) {
    r.session();
    r.fake.queue([
        Reply::default().think(&["t"]).and_calls(vec![call(
            "todo_write",
            r#"{"todos":[{"content":"a","status":"pending"}]}"#,
        )]),
        text("Done."),
    ]);
    r.say("go");
    r.restart(libc::SIGINT);
    r.entries();
    r.calls(&["GET /api/sessions", "GET /api/state"]);
    r.follow(&r.session.clone());
    r.fake.queue([text("Still here.")]);
    r.say("again");
}

fn background_process(r: &mut Run) {
    r.session();
    r.fake.queue([
        tool(
            "bash",
            r#"{"command":"sleep 15; touch survived","background":true}"#,
        ),
        text("Started."),
    ]);
    r.say("go");
    r.restart(libc::SIGINT);
    // Whether the exit notice is saved before the server ends depends on timing,
    // so neither the sessions nor the files are recorded.
    thread::sleep(Duration::from_secs(16));
    r.calls(&["GET /api/sessions/{s}/processes"]);
    let survived = r.project.join("survived").exists();
    r.record(format!(
        "> command still running after shutdown\n< {survived}"
    ));
    r.no_state = true;
}

const OLD: &str = "sess_lkfhm4b2mrwfqz6d";

fn old_session(r: &mut Run) {
    let project = format!(r#""project": "{}""#, r.project.display());
    let old = recorded("session_old_format.json").replacen(r#""project": """#, &project, 1);
    r.file(r.home.join("sessions").join(format!("{OLD}.json")), old);
    r.file(
        r.home.join("sessions/sess_bbbbbbbbbbbbbbbb.json"),
        "{ this is not json",
    );
    r.file(r.home.join("sessions/notes.json"), "{}");
    r.file(r.home.join("files/file_aaaaaaaaaaaaaaaa.removing"), "x");
}

fn clamped_config(r: &mut Run) {
    let config = r#"{"listen":"x","agents":[{"id":"agt_aaaaaaaaaaaaaaaa","name":"  A  ","url":"{model}","protocol":"smoke","effort":"max","temperature":-1,"top_p":2,"top_k":-1,"max_tokens":-5,"concurrency":0,"calls":["agt_zzz"]},{"id":"agt_aaaaaaaaaaaaaaaa","name":"Twin"},{"name":"No id","enabled":false}],"agent":"gone","permissions":"x","toolset":"custom","compact_at":5,"shell":"bash","command_timeout_s":0,"background_after_s":9999,"output_limit_bytes":1,"max_tool_calls":-1,"search":{"provider":"bing","max_hits":99,"max_chars":1,"timeout_s":0},"projects":["rel","{project}","{project}/"],"unknown":true}"#;
    r.file(r.home.join("config.json"), r.expand(config));
    r.file(r.home.join("token"), format!("{}\n", r.token));
}

/// Two routines that were due an hour ago, one of which catches up.
fn missed_routines(r: &mut Run) {
    let due = Time::from_unix(Time::now_utc().unix() - 3600, 0, 0);
    let (y, m, d, h, min, s) = due.civil();
    let project = r.project.display().to_string();
    let past = |id: &str, catch_up: bool| {
        let short = &id[..2];
        format!(
            r#"{{"id":"{id}","name":"{short}","project":"{project}","prompt":"PROMPT-{short}","repeat":"once","time":"00:00","date":"2020-01-01","day":0,"mode":"ask","enabled":true,"catch_up":{catch_up},"next":"{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z"}}"#
        )
    };
    let routines = format!(
        "[{},{}]",
        past("aaaaaaaaaaaaaaaa", false),
        past("cccccccccccccccc", true)
    );
    r.file(r.home.join("routines.json"), routines);
    r.fake.queue([text("Caught up.")]);
}

fn after_missed_run(r: &mut Run) {
    r.requests(1);
    r.until("the missed run to end", || {
        let log = r.log();
        log.global
            .iter()
            .any(|g| g.starts_with("state ") && g.contains(r#""state":"idle""#))
    });
    r.settle();
    r.calls(&["GET /api/routines", "GET /api/sessions"]);
}

fn serve_on(r: &Run, home: &std::path::Path) -> Command {
    let mut cmd = r.server_command();
    cmd.args(["--listen", "127.0.0.1:0", "--no-open", "--home"])
        .arg(home);
    cmd
}

fn second_server(r: &mut Run) {
    match bounded(serve_on(r, &r.home), Duration::from_secs(5)) {
        Ok(Some((out, status))) => {
            r.record([b"> second server\n", &out[..], exit_text(status).as_bytes()].concat());
        }
        Ok(None) => r.fail("a second server ran on the same state"),
        Err(e) => r.fail(format!("second server: {e}")),
    }
}

fn startup_refusals(r: &mut Run) {
    let stamp = crate::record::pattern(r"\d{4}/\d\d/\d\d \d\d:\d\d:\d\d ");
    let token = crate::record::pattern("token=[A-Za-z0-9_-]+");
    for file in ["config.json", "allowlist.json", "mcp.json", "routines.json"] {
        let home = r
            .root
            .join(format!("bad-{}", file.trim_end_matches(".json")));
        r.file(home.join(file), "not json\n");
        let out = match bounded(serve_on(r, &home), Duration::from_secs(20)) {
            Ok(Some((out, status))) => [out, exit_text(status).into_bytes()].concat(),
            Ok(None) => b"(started)".to_vec(),
            Err(e) => return r.fail(format!("bad {file}: {e}")),
        };
        let out = token.replace_all(&out, &b"token=<token>"[..]);
        let out = stamp.replace_all(&out, &b""[..]);
        let out = replace(&out, b"127.0.0.1:0", b"<listen>");
        r.record([format!("> start with a bad {file}\n").into_bytes(), out].concat());
    }
}

fn command_line(r: &mut Run) {
    let wrong: [&[&str]; 4] = [
        &["nope"],
        &["service"],
        &["service", "explode"],
        &["--nope"],
    ];
    for args in wrong {
        let mut cmd = r.server_command();
        cmd.args(args);
        match bounded(cmd, Duration::from_secs(20)) {
            Ok(Some((out, status))) => {
                let first = out.split(|b| *b == b'\n').next().unwrap_or_default();
                let line = [
                    format!("> {}\n", args.join(" ")).as_bytes(),
                    first,
                    b" ",
                    exit_text(status).as_bytes(),
                ]
                .concat();
                r.record(line);
            }
            Ok(None) => r.fail(format!("{args:?} did not end")),
            Err(e) => r.fail(format!("{args:?}: {e}")),
        }
    }
}

pub fn scenarios() -> Vec<Scenario> {
    let signals = [
        ("crash", libc::SIGKILL),
        ("shutdown", libc::SIGINT),
        ("terminate", libc::SIGTERM),
    ];
    let mut all: Vec<Scenario> = signals
        .into_iter()
        .flat_map(|(how, signal)| cuts(how, signal))
        .collect();
    all.extend([
        Scenario::new("restart_keeps_sessions", keeps_sessions).full(),
        Scenario::new("restart_with_background_process", background_process).full(),
        Scenario::new("old_session_format", |r| {
            r.calls(&[
                "GET /api/sessions",
                &format!("GET /api/sessions/{OLD}"),
                "GET /api/sessions/sess_bbbbbbbbbbbbbbbb",
            ]);
            r.follow(OLD);
            r.fake.queue([text("Continued.")]);
            r.say("and now?");
            r.entries();
        })
        .setup(old_session),
        Scenario::new("config_clamped_at_start", |r| {
            r.calls(&["GET /api/state", "GET /api/agents"])
        })
        .setup(clamped_config),
        Scenario::new("missed_routines", after_missed_run).setup(missed_routines),
        Scenario::new("second_server_refused", second_server),
        Scenario::new("startup_refusals", startup_refusals),
        Scenario::new("command_line", command_line),
    ]);
    all
}
