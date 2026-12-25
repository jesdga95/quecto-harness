//! What goes wrong when a turn is cut short, crowded or killed.

use super::agent::{deny, once, one_pixel_png};
use super::*;
use crate::Backends;
use std::collections::HashSet;
use std::process::{Command, Stdio};

const PLAIN: &str = "stream_plain.txt";

fn stored(h: &Harness, id: &str) -> store::Session {
    h.store.load(id).expect("the file opens")
}

fn stopped_marks(doc: &store::Session) -> usize {
    doc.entries
        .iter()
        .filter(|e| e.content == "Stopped")
        .count()
}

/// Every call a request shows the model has its result in the same request.
fn assert_answered(body: &Value) {
    let all = messages(body);
    let answered: HashSet<&str> = all
        .iter()
        .filter_map(|m| m["tool_call_id"].as_str())
        .collect();
    for m in &all {
        for call in m["tool_calls"].as_array().into_iter().flatten() {
            let id = call["id"].as_str().unwrap_or_default();
            assert!(answered.contains(id), "call {id} has no result");
        }
    }
}

/// Stops a turn that has reached some stage and checks what it left.
fn stop_and_check(h: &Harness, s: &Session, stage: &str) {
    h.stop(s);
    wait_idle(s);
    h.settle();
    assert!(
        h.broker.pending(&s.id).is_empty(),
        "{stage}: a card was left"
    );
    assert!(
        h.engine.pending_question(&s.id).is_none(),
        "{stage}: a question was left"
    );
    let doc = stored(h, &s.id);
    assert_eq!(stopped_marks(&doc), 1, "{stage}: {:?}", doc.entries);
    h.replay.push_front(PLAIN);
    h.turn(s, "again");
    assert_answered(&h.replay.last_body());
    assert_eq!(
        entries(s).pop().expect("an entry").kind,
        "assistant",
        "{stage}"
    );
}

#[test]
fn a_partial_reply_is_kept_on_an_error() {
    for silent in [false, true] {
        let pool = Arc::new(Silence(Duration::from_millis(300)));
        let h = Harness::build(TempDir::new(), &[PLAIN], pool);
        h.replay.break_off(1, silent);
        // No retry follows, so what streamed is what the failure leaves.
        h.engine.set_retry(Vec::new());
        let s = h.session();
        h.turn(&s, "go");
        h.settle();
        let doc = stored(&h, &s.id);
        let kept = doc.entries.iter().find(|e| e.kind == "assistant");
        let kept = kept.unwrap_or_else(|| panic!("silent {silent}: {:?}", doc.entries));
        assert_eq!(kept.content, "The repository ");
        assert_eq!(kept.meta.get("interrupted"), Some(&Value::Bool(true)));
        assert_eq!(h.rec.of_type("error").len(), 1, "silent {silent}");
    }
}

/// Clients that give up on a silent reply sooner than the server does.
struct Silence(Duration);

impl Backends for Silence {
    fn for_agent(&self, a: &Agent) -> Arc<dyn llm::Backend> {
        let client = llm::Client::new(&a.url, &a.key, &a.protocol);
        Arc::new(client.with_silence(self.0, self.0))
    }
}

#[test]
fn a_reply_that_never_starts_ends_the_turn() {
    let pool = Arc::new(Silence(Duration::from_millis(100)));
    let h = Harness::build(TempDir::new(), &[PLAIN; 3], pool);
    for _ in 0..3 {
        h.replay.break_off(0, true);
    }
    let s = h.session();
    h.turn(&s, "go");
    h.settle();
    assert_eq!(h.rec.of_type("error").len(), 1, "{:?}", h.rec.states());
    assert!(!entries(&s).iter().any(|e| e.kind == "assistant"));
}

#[test]
fn a_stop_in_preflight() {
    let h = Harness::new(&[]);
    h.replay.set(|r| r.props_delay = Duration::from_secs(2));
    let s = h.session();
    h.send(&s, "go");
    std::thread::sleep(Duration::from_millis(100));
    stop_and_check(&h, &s, "preflight");
}

#[test]
fn a_stop_while_streaming() {
    let h = Harness::new(&[PLAIN]);
    h.replay.break_off(1, true);
    let s = h.session();
    h.send(&s, "go");
    until("some of the reply", || !h.rec.of_type("delta").is_empty());
    stop_and_check(&h, &s, "streaming");
}

#[test]
fn a_stop_at_a_permission_card() {
    let h = Harness::new(&["stream_sleep.txt"]);
    let s = h.session();
    h.send(&s, "go");
    h.wait_card(&s);
    stop_and_check(&h, &s, "permission");
}

#[test]
fn a_stop_at_a_question() {
    let h = Harness::new(&["stream_ask.txt"]);
    let s = h.session();
    h.send(&s, "go");
    h.wait_question(&s);
    stop_and_check(&h, &s, "question");
}

#[test]
fn a_stop_at_a_plan_card() {
    let h = Harness::new(&["stream_write_plan.txt", "stream_exit_plan_mode.txt"]);
    let s = h.session();
    h.engine
        .set_mode(&s.id, config::WorkMode::Plan)
        .expect("plan mode");
    h.send(&s, "plan it");
    h.wait_question(&s);
    stop_and_check(&h, &s, "plan");
}

#[test]
fn a_stop_at_any_moment_leaves_one_mark() {
    for i in 0..40u64 {
        let h = Harness::new(&["stream_two_tools.txt", PLAIN]);
        h.configure(|c| c.mode = config::Mode::Full);
        let s = h.session();
        h.send(&s, "go");
        std::thread::sleep(Duration::from_micros(i * i * 40));
        let was = h.stop(&s);
        wait_idle(&s);
        h.settle();
        let doc = stored(&h, &s.id);
        let marks = stopped_marks(&doc);
        let finished = doc
            .entries
            .iter()
            .any(|e| e.content.starts_with("The repository"));
        // A turn that beat the stop to its end has nothing to mark.
        assert!(
            marks == 1 || (marks == 0 && finished),
            "run {i}, {was:?}: {:?}",
            doc.entries
        );
        h.replay.push_front(PLAIN);
        h.turn(&s, "again");
        assert_answered(&h.replay.last_body());
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Runs a command with a child of its own and returns that child's process id.
fn family(h: &Harness, s: &Session) -> i32 {
    h.configure(|c| c.mode = config::Mode::Full);
    h.send(s, "go");
    let path = format!("{}/kid", h.project);
    let read = || {
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| t.trim().parse().ok())
    };
    until("the grandchild", || read().is_some());
    read().expect("a process id")
}

const FAMILY: &str = "sleep 30 & echo $! > kid; wait";

#[test]
fn a_stop_leaves_no_process() {
    let h = Harness::new(&["stream_sleep.txt"]);
    h.replay.rewrite("sleep 30", FAMILY);
    let s = h.session();
    let kid = family(&h, &s);
    assert!(alive(kid));
    h.stop(&s);
    wait_idle(&s);
    until("the grandchild to end", || !alive(kid));
}

#[test]
fn a_shutdown_leaves_no_process_and_saves_the_exit() {
    for background in [false, true] {
        let h = Harness::new(&["stream_sleep.txt", PLAIN]);
        let command = if background {
            format!(r#"{FAMILY}\",\"background\":true,\"x\":\""#)
        } else {
            FAMILY.to_owned()
        };
        h.replay.rewrite("sleep 30", &command);
        let s = h.session();
        let kid = family(&h, &s);
        if background {
            wait_idle(&s);
        }
        h.shutdown.cancel();
        h.broker.cancel_all();
        h.engine.wait(Duration::from_secs(20));
        until("the grandchild to end", || !alive(kid));
        let doc = stored(&h, &s.id);
        if background {
            let told = doc.entries.iter().any(|e| e.from == "Background process");
            assert!(told, "the exit was not saved: {:?}", doc.entries);
        } else {
            assert_eq!(stopped_marks(&doc), 1, "{:?}", doc.entries);
        }
        let left: Vec<_> = std::fs::read_dir(&h.paths.sessions)
            .expect("the folder")
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().contains("tmp"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

#[test]
fn two_permission_cards_at_once() {
    let h = Harness::new(&["stream_sleep.txt", "stream_sleep.txt", PLAIN, PLAIN]);
    h.replay.rewrite("sleep 30", "echo first");
    let a = h.session();
    h.send(&a, "go");
    let first = h.wait_card(&a);
    h.replay.rewrite("sleep 30", "echo second");
    let b = h.session();
    h.send(&b, "go");
    let second = h.wait_card(&b);
    assert_ne!(first, second);
    h.decide(&second, once());
    wait_idle(&b);
    assert_eq!(a.state(), TurnState::Deciding);
    assert_eq!(h.broker.pending(&a.id).len(), 1);
    h.decide(&first, once());
    wait_idle(&a);
    for (s, said) in [(&a, "first"), (&b, "second")] {
        let result = of_kind(s, "tool").pop().expect("a result");
        assert!(result.content.starts_with(said), "{}", result.content);
    }
}

#[test]
fn many_sessions_wait_without_holding_the_runtime() {
    const MANY: usize = 24;
    let mut fixtures = vec!["stream_sleep.txt"; MANY];
    fixtures.extend(vec![PLAIN; MANY]);
    let h = Harness::new(&fixtures);
    let sessions: Vec<Arc<Session>> = (0..MANY).map(|_| h.session()).collect();
    for s in &sessions {
        h.send(s, "go");
    }
    // Every turn blocks at a card, on far more turns than the runtime has
    // threads, and the runtime still runs its own tasks on time.
    let cards: Vec<String> = sessions.iter().map(|s| h.wait_card(s)).collect();
    let began = Instant::now();
    let task =
        h.rt.spawn(async { tokio::time::sleep(Duration::from_millis(10)).await });
    h.rt.block_on(task).expect("ran");
    assert!(
        began.elapsed() < Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    for card in &cards {
        h.decide(card, deny("no"));
    }
    for s in &sessions {
        wait_idle(s);
    }
    h.settle();
    for s in &sessions {
        let doc = stored(&h, &s.id);
        assert_eq!(doc.entries.iter().filter(|e| e.kind == "tool").count(), 1);
        assert_eq!(doc.entries.last().expect("an entry").kind, "assistant");
    }
}

#[test]
fn a_session_without_entries_lists_none() {
    let h = Harness::new(&[]);
    let s = h.session();
    let path = format!("{}/{}.json", h.paths.sessions, s.id);
    let written = std::fs::read_to_string(path).expect("saved");
    assert!(written.contains(r#""entries":[]"#), "{written}");
}

const KILL_HOME: &str = "QH_TEST_KILL_HOME";

/// The process the test below kills: turns with tool calls, one after another.
#[test]
#[ignore = "run by a_killed_server_leaves_sessions_that_open"]
fn killed_child() {
    let Ok(home) = std::env::var(KILL_HOME) else {
        return;
    };
    let pool = Arc::new(Clients(Arc::new(llm::Pool::new())));
    let h = Harness::build(TempDir(home.into()), &[], pool);
    h.configure(|c| c.mode = config::Mode::Full);
    let s = h.session();
    let image = h.files.put_bytes(&one_pixel_png()).expect("stored");
    assert!(!image.0.is_empty());
    loop {
        h.replay.push_front(PLAIN);
        h.replay.push_front("stream_two_tools.txt");
        h.turn(&s, "go");
    }
}

#[test]
fn a_killed_server_leaves_sessions_that_open() {
    for i in 0..30u64 {
        let home = TempDir::new();
        let sessions = home.0.join("state/sessions");
        let mut child = Command::new(std::env::current_exe().expect("this test"))
            .args(["tests::risks::killed_child", "--exact", "--ignored"])
            .env(KILL_HOME, &home.0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("a child");
        let written = || {
            let files = std::fs::read_dir(&sessions).into_iter().flatten().flatten();
            let mut names = files.map(|f| f.file_name().to_string_lossy().into_owned());
            names.find_map(|n| n.strip_suffix(".json").map(str::to_owned))
        };
        until("a session file", || written().is_some());
        std::thread::sleep(Duration::from_millis(i * 7));
        child.kill().expect("killed");
        child.wait().expect("reaped");
        let id = written().expect("a session");

        let dir = TempDir(home.0.clone());
        let pool = Arc::new(Clients(Arc::new(llm::Pool::new())));
        let h = Harness::build(dir, &[PLAIN, PLAIN], pool);
        let s = h
            .engine
            .session(&id)
            .unwrap_or_else(|e| panic!("run {i}: {e}"));
        h.turn(&s, "and now");
        assert_answered(&h.replay.last_body());
        let doc = stored(&h, &id);
        assert_eq!(
            doc.entries.last().expect("an entry").kind,
            "assistant",
            "run {i}"
        );
    }
}

/// An MCP server whose tool fails inside the harness.
struct Broken {
    cfg: Arc<config::Store>,
}

impl tools::McpCaller for Broken {
    fn call<'a>(
        &'a self,
        _: &'a CancellationToken,
        _: &'a str,
        _: &'a str,
        _: &'a str,
        _: &'a str,
        _: Duration,
    ) -> tools::McpCalling<'a> {
        Box::pin(async { panic!("the tool broke") })
    }
}

impl crate::McpServers for Broken {
    fn enabled(&self) -> bool {
        true
    }

    fn server(&self, name: &str) -> Option<mcp_types::Server> {
        self.cfg.mcp_server(name)
    }

    fn tools<'a>(
        &'a self,
        _: &'a CancellationToken,
        _: &'a str,
    ) -> crate::Boxed<'a, (Vec<mcp_types::Offered>, Vec<String>)> {
        let schema = r#"{"type":"object","properties":{"text":{"type":"string"}}}"#;
        let offered = mcp_types::Offered {
            wire: "mcp__fake__echo".into(),
            server: "fake".into(),
            tool: "echo".into(),
            description: "Echoes its arguments.".into(),
            schema: serde_json::value::RawValue::from_string(schema.into())
                .expect("a schema")
                .into(),
            read_only: false,
        };
        Box::pin(async move { (vec![offered], Vec::new()) })
    }
}

fn with_broken(h: &Harness) {
    h.configure(|c| c.mode = config::Mode::Full);
    h.engine.set_mcp(Arc::new(Broken { cfg: h.cfg.clone() }));
}

#[test]
fn a_panicking_tool_leaves_its_call_answered() {
    let h = Harness::new(&["stream_mcp.txt", PLAIN]);
    with_broken(&h);
    let s = h.session();
    h.turn(&s, "go");
    h.settle();
    let doc = stored(&h, &s.id);
    let result = doc.entries.iter().find(|e| e.kind == "tool");
    let result = result.unwrap_or_else(|| panic!("no result: {:?}", doc.entries));
    assert_eq!(result.content, prompts::outcome_unknown());
    assert_eq!(h.rec.of_type("done").len(), 1, "{:?}", h.rec.states());
    h.turn(&s, "again");
    assert_answered(&h.replay.last_body());
}

#[test]
fn a_subagent_that_panics_does_not_hold_its_launcher() {
    let h = Harness::new(&[]);
    let beta = h.add_agent("Reviewer", &h.url, "Beta-30B");
    h.set_agent(|a| a.calls = vec![beta.id.clone()]);
    with_broken(&h);
    h.configure(|c| c.subagent_wait = true);
    h.replay
        .for_model("Alpha-12B", &["stream_subagent_wait.txt", PLAIN]);
    h.replay.for_model("Beta-30B", &["stream_mcp.txt"]);
    let s = h.session();
    h.turn(&s, "delegate it");
    let result = of_kind(&s, "tool").pop().expect("a result");
    assert!(result.content.contains("failed"), "{}", result.content);
}

#[test]
fn a_subagent_launched_as_its_launcher_stops_does_not_run_on() {
    let h = Harness::new(&[]);
    let beta = h.add_agent("Reviewer", &h.url, "Beta-30B");
    h.set_agent(|a| a.calls = vec![beta.id.clone()]);
    h.replay.for_model("Beta-30B", &[PLAIN]);
    h.replay.set(|r| r.props_delay = Duration::from_millis(500));
    let s = h.session();
    // The stop has already passed over the launcher's children.
    let stopped = CancellationToken::new();
    stopped.cancel();
    s.lock().cancel = Some(stopped);
    let call = llm::ToolCall {
        id: "call_1".into(),
        kind: "function".into(),
        function: llm::FunctionCall {
            name: "subagent".into(),
            arguments: r#"{"agent":"Reviewer","title":"Look","task":"look"}"#.into(),
        },
    };
    let started = h.engine.start_agent(&s, &call, None).expect("started");
    let child = h.engine.session(&started.child).expect("held");
    wait_idle(&child);
    assert_eq!(stopped_marks(&stored(&h, &child.id)), 1);
}

/// The files of a harness killed while a reply streamed, opened by another.
fn killed_and_opened(replies: &[&str], after: usize) -> Vec<Entry> {
    let h = Harness::new(replies);
    h.replay.break_off(after, true);
    let s = h.session();
    h.send(&s, "go");
    if after > 0 {
        let saved = || {
            h.store
                .partial(&s.id)
                .is_some_and(|p| !p.content.is_empty())
        };
        until("some of the reply on disk", saved);
    } else {
        h.wait_requests(1);
    }
    let folder = TempDir::new();
    let copied = Command::new("cp")
        .args(["-R", &h.home.path("state"), &folder.path("state")])
        .status();
    assert!(copied.expect("cp runs").success());
    let pool = Arc::new(crate::Clients(Arc::new(llm::Pool::new())));
    let next = Harness::build(folder, &[], pool);
    let opened = next.engine.session(&s.id).expect("it opens");
    next.settle();
    let shown = entries(&opened);
    assert_eq!(stored(&next, &s.id).entries.len(), shown.len());
    assert!(next.store.partial(&s.id).is_none());
    h.stop(&s);
    wait_idle(&s);
    assert!(
        h.store.partial(&s.id).is_none(),
        "a turn that ended left it"
    );
    shown
}

#[test]
fn a_reply_cut_by_a_kill_is_kept() {
    let shown = killed_and_opened(&[PLAIN], 1);
    let [.., reply, note] = &shown[..] else {
        panic!("{shown:?}");
    };
    assert_eq!(reply.content, "The repository ");
    assert_eq!(reply.meta.get("interrupted"), Some(&Value::Bool(true)));
    assert!(note.content.starts_with("Interrupted"), "{shown:?}");
}

#[test]
fn a_kill_before_the_reply_is_told() {
    let shown = killed_and_opened(&[PLAIN], 0);
    let last = shown.last().expect("entries");
    assert!(last.content.starts_with("Interrupted"), "{shown:?}");
    assert!(!shown.iter().any(|e| e.kind == "assistant"));
}
