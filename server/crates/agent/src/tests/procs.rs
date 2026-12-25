//! Commands a session runs in the background, and the ones it waits on.

use super::agent::{call, tool_entries};
use super::delegate::wait_from;
use super::*;
use crate::procs::{exit_notice, last_lines, proc_meta, screen_line};
use crate::session::{Meta, Sender, Steer, join_steers};
use crate::{Error, Process};
use serde_json::json;

const PLAIN: &str = "stream_plain.txt";
const NOTICE: &str = "Background process";

fn running(h: &Harness, fixture: &str, prefix: &str, text: &str) -> Arc<Session> {
    h.replay.push_front(PLAIN);
    h.replay.push_front(fixture);
    h.allow(prefix);
    let s = h.session();
    h.turn(&s, text);
    s
}

fn wait_ended(h: &Harness, session: &str) -> Vec<Process> {
    until("a process to end", || {
        let all = h.engine.processes(session);
        !all.is_empty() && all.iter().all(|p| p.status != "running")
    });
    h.engine.processes(session)
}

fn output_of(s: &Session, tool: &str) -> String {
    let mut all = tool_entries(s).into_iter();
    all.rfind(|e| e.tool_name == tool)
        .expect("a result")
        .content
}

fn record_of(e: &Entry) -> Value {
    let records = e.meta["procs"].as_array().cloned().unwrap_or_default();
    assert_eq!(records.len(), 1, "{:?}", e.meta);
    records[0].clone()
}

#[test]
fn a_background_command_reports_back() {
    let h = Harness::new(&[]);
    let s = running(
        &h,
        "stream_background.txt",
        "seq",
        "run that in the background",
    );
    assert!(output_of(&s, "bash").contains("Running in the background"));
    let starts = h.rec.of_type("proc_start");
    assert_eq!(starts.len(), 1);
    assert!(field(&starts[0], "pid").as_i64().is_some_and(|p| p > 0));

    let procs = wait_ended(&h, &s.id);
    assert_eq!(procs[0].status, "done");
    assert_eq!(procs[0].exit_code, Some(0));
    assert_eq!(procs[0].tail.as_ref().map(Vec::len), Some(3));
    assert!(!procs[0].spill.is_empty());

    let notice = wait_from(&s, NOTICE, 1).remove(0);
    wait_idle(&s);
    h.settle();
    assert!(
        notice.content.contains("exited with code 0"),
        "{}",
        notice.content
    );
    assert!(notice.content.contains('1'));
    let rec = record_of(&notice);
    assert_eq!(rec["id"], json!(procs[0].id));
    assert_eq!(rec["status"], json!("done"));
    assert_eq!(rec["exit_code"], json!(0));
    assert_eq!(rec["tail"].as_array().map(Vec::len), Some(3));
    let messages = h.rec.of_type("message").into_iter();
    let mine: Vec<Event> = messages.filter(|e| text(e, "from") == NOTICE).collect();
    assert!(!mine.is_empty());
    assert!(
        mine.iter()
            .all(|e| field(e, "procs").as_array().map(Vec::len) == Some(1))
    );
    assert!(!h.rec.of_type("proc_output").is_empty());
    let counts = h.rec.of_type("procs");
    assert_eq!(counts.len(), 2);
    assert_eq!(field(&counts[0], "running"), json!(1));
    assert_eq!(field(&counts[1], "running"), json!(0));
}

#[test]
fn a_background_command_is_stopped() {
    let h = Harness::new(&[]);
    let s = running(
        &h,
        "stream_background_long.txt",
        "sleep",
        "start it and leave it running",
    );
    let procs = h.engine.processes(&s.id);
    assert_eq!(procs.len(), 1);
    assert_eq!(procs[0].status, "running");
    h.engine.stop_process(&s.id, &procs[0].id).expect("stopped");
    assert_eq!(wait_ended(&h, &s.id)[0].status, "stopped");
    let notice = wait_from(&s, NOTICE, 1).remove(0);
    assert!(notice.content.contains("was stopped"), "{}", notice.content);
    assert_eq!(record_of(&notice)["status"], json!("stopped"));
    wait_idle(&s);
}

#[test]
fn a_stopped_session_hears_nothing_of_its_commands() {
    let h = Harness::new(&[]);
    let s = running(&h, "stream_background_long.txt", "sleep", "start it");
    assert_eq!(h.engine.processes(&s.id).len(), 1);
    h.stop(&s);
    assert_eq!(wait_ended(&h, &s.id)[0].status, "stopped");
    h.settle();
    assert!(!entries(&s).iter().any(|e| e.from == NOTICE));
}

#[test]
fn a_stop_reaches_an_idle_subagent() {
    let h = Harness::new(&["stream_background_long.txt", PLAIN]);
    h.allow("sleep");
    let parent = h.session();
    let (mut doc, _) = h.engine.create(&h.project).expect("a session");
    doc.id = store::new_id();
    doc.parent = parent.id.clone();
    let child = h.engine.hold(Session::new(doc));
    h.turn(&child, "start it");
    h.settle();
    assert_eq!(h.engine.processes(&child.id)[0].status, "running");
    h.stop(&parent);
    assert_eq!(wait_ended(&h, &child.id)[0].status, "stopped");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(child.state(), TurnState::Idle);
    assert!(!entries(&child).iter().any(|e| e.from == NOTICE));
}

#[test]
fn a_background_flag_that_is_not_a_boolean_runs_nothing() {
    let h = Harness::new(&[PLAIN]);
    let s = h.session();
    let runner = tools::Runner::new(&h.project, &h.cfg.config()).expect("a runner");
    let c = call(
        "call_b",
        "bash",
        r#"{"command":"touch ran","background":"True"}"#,
    );
    let cancel = CancellationToken::new();
    let error = h
        .engine
        .run_bash(&cancel, &s, &runner, &c)
        .expect_err("refused");
    let want = r#"bash: background got string "True", expected JSON boolean true or false"#;
    assert!(error.contains(want), "{error}");
    assert!(h.engine.processes(&s.id).is_empty());
    assert!(!std::path::Path::new(&format!("{}/ran", h.project)).exists());
}

#[test]
fn a_slow_command_moves_to_the_background() {
    let h = Harness::new(&[]);
    h.configure(|c| c.background_after = Duration::from_secs(1));
    let s = running(&h, "stream_sleep.txt", "sleep", "wait a while");
    let out = output_of(&s, "bash");
    let want = "Still running after 1s, so it was moved to the background as p-1";
    assert!(out.contains(want), "{out}");
    let procs = h.engine.processes(&s.id);
    assert_eq!(procs.len(), 1);
    assert_eq!(
        (procs[0].status.as_str(), procs[0].command.as_str()),
        ("running", "sleep 30")
    );
    assert_eq!(h.rec.of_type("proc_start").len(), 1);
    h.engine.stop_processes(&s.id, true);
    wait_ended(&h, &s.id);
}

#[test]
fn a_foreground_command_can_be_stopped_or_moved() {
    for action in ["stop", "background"] {
        let h = Harness::new(&["stream_sleep.txt", PLAIN]);
        h.configure(|c| c.background_after = Duration::ZERO);
        h.allow("sleep");
        let s = h.session();
        h.send(&s, "wait a while");
        let no_shell: Result<(), Error> = Err(crate::error::no_shell());
        until("the command", || {
            let got = h.engine.shell_action(&s.id, "call_s", action);
            assert!(got.is_ok() || got == no_shell, "{got:?}");
            got.is_ok()
        });
        wait_idle(&s);
        let out = output_of(&s, "bash");
        let want = match action {
            "stop" => "stopped by the user",
            _ => "The user moved it to the background after 0s",
        };
        assert!(out.contains(want), "{out}");
        assert_eq!(h.engine.shell_action(&s.id, "call_s", action), no_shell);
        h.engine.stop_processes(&s.id, true);
        if action == "background" {
            wait_ended(&h, &s.id);
        }
    }
}

#[test]
fn a_tail_keeps_what_a_terminal_shows() {
    let mut line: String = (0..=5000).map(|i| format!("{}% done\r", i / 50)).collect();
    line.push_str("100% done");
    assert_eq!(screen_line(&line), "100% done");
    assert_eq!(screen_line("progress\r"), "progress");
    let long = "é".repeat(4000);
    let got = screen_line(&long);
    assert!(
        got.len() < long.len() && got.starts_with('…'),
        "{}",
        got.len()
    );
}

fn ended(id: &str, command: &str, tail: Vec<String>) -> Process {
    let h = Process {
        id: id.into(),
        session: String::new(),
        call: String::new(),
        command: command.into(),
        pid: 0,
        bytes: 0,
        status: "done".into(),
        started_at: 0,
        ended_at: 0,
        exit_code: Some(0),
        tail: None,
        truncated: false,
        spill: String::new(),
    };
    Process {
        tail: Some(tail),
        ..h
    }
}

#[test]
fn an_exit_notice_stays_small() {
    let mut tail = vec![screen_line(&"x".repeat(64 << 10)); 20];
    tail.push("saved big".into());
    let notice = exit_notice(&ended("p1", "curl -O big", tail));
    assert!(notice.len() <= 4096 + 500, "{}", notice.len());
    assert!(
        notice.ends_with("\n  saved big") && notice.contains("left out to fit"),
        "{notice}"
    );
    let short = exit_notice(&ended("p2", "ls", vec!["a".into(), "b".into()]));
    assert!(
        short.ends_with("Last lines of its output:\n  a\n  b"),
        "{short}"
    );
}

#[test]
fn the_tail_budget_counts_the_indent() {
    let tail = vec!["x".repeat(200); 20];
    let (lines, cut) = last_lines(&tail);
    assert!(cut);
    assert_eq!(lines.len(), 19);
}

#[test]
fn a_shortened_tail_keeps_the_whole_log() {
    let h = Harness::new(&[]);
    let mut runner = tools::Runner::new(&h.project, &h.cfg.config()).expect("a runner");
    runner.spill_to(&h.home.path("spill"));
    let raw = format!("loading\r{}\n", "é".repeat(2000));
    std::fs::write(format!("{}/progress", h.project), &raw).expect("a file");
    let args = tools::RunShellArgs {
        command: "cat progress".into(),
        ..Default::default()
    };
    let cancel = CancellationToken::new();
    let pr = h
        .engine
        .procs
        .start(&cancel, &runner, "s1", "c1", &args)
        .expect("started");
    wait_ended(&h, "s1");
    until("the output event", || {
        !h.rec.of_type("proc_output").is_empty()
    });
    let found = h.engine.process_output("s1", &pr.id, raw.len() + 1);
    let (view, whole, cut) = found.expect("the command");
    assert!(view.truncated && !cut);
    assert_eq!(whole, raw);
    let starts = h.rec.of_type("proc_start");
    assert_eq!(starts.len(), 1);
    assert!(!view.spill.is_empty());
    assert_eq!(text(&starts[0], "spill"), view.spill);
    assert_eq!(
        field(&h.rec.of_type("proc_output")[0], "truncated"),
        json!(true)
    );
}

#[test]
fn joined_notices_keep_a_record_each() {
    let steer = |text: &str, from: &str, meta: Meta| Steer {
        text: text.into(),
        from: Sender {
            name: from.into(),
            session: String::new(),
        },
        meta,
        ..Steer::default()
    };
    let notice = |id: &str| steer(id, NOTICE, proc_meta(&ended(id, "ls", Vec::new())));
    let count = |s: &Steer, key: &str| s.meta.get(key).and_then(Value::as_array).map(Vec::len);
    let both = join_steers(vec![notice("p-1"), notice("p-2")]);
    assert_eq!(count(&both, "procs"), Some(2));
    let typed = steer("And this", "", Meta::new());
    assert!(join_steers(vec![notice("p-1"), typed]).meta.is_empty());
    let record = crate::session::meta([("reports", json!([{"session": "s2"}]))]);
    let report = steer("Done", "Reviewer", record);
    let kinds = join_steers(vec![notice("p-1"), report]);
    assert_eq!(count(&kinds, "procs"), Some(1));
    assert_eq!(count(&kinds, "reports"), Some(1));
}

#[test]
fn rereading_a_file_is_noted() {
    let read = |offset: usize| {
        let args = format!(r#"{{"path":"src/main.js","offset":{offset},"limit":6}}"#);
        call("c", "read", &args)
    };
    let mut repeats = crate::repeat::Repeats::default();
    for i in 1..=3 {
        assert_eq!(repeats.see(&read(i * 6)), "", "read {i}");
    }
    let note = repeats.see(&read(24));
    assert!(note.contains("4 reads of src/main.js"), "{note}");
    repeats.see(&call("c", "bash", r#"{"command":"ls"}"#));
    assert_eq!(repeats.see(&read(30)), "");
}
