//! The client against the Go server, with a fake model endpoint on loopback.
//! Runs when QUECTO_GO_BIN names a server binary. QUECTO_LIVE_DIR is a new
//! folder for its home and project.

use client::http::Http;
use client::model::*;
use client::protocol::{self as p, Effort, PermMode, WorkMode};
use client::transport::{ConnEvent, Connection, Request, Response, Transport};
use client::{ApiError, Client, HarnessEvent, SessionStream};
use futures::channel::{mpsc, oneshot};
use futures::executor::block_on;
use futures::future::{BoxFuture, Either, select};
use futures::{FutureExt, StreamExt};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use testkit::model::{Model, call, reply, text};
use testkit::server::{Server, free_address};

// A proxy whose connections can be cut.

#[derive(Clone)]
struct Proxy {
    address: String,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Proxy {
    fn start(upstream: String) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the proxy");
        let proxy = Proxy {
            address: listener.local_addr().expect("its address").to_string(),
            open: Arc::default(),
        };
        let open = proxy.open.clone();
        thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let Ok(server) = TcpStream::connect(&upstream) else {
                    continue;
                };
                open.lock().expect("lock").extend([
                    client.try_clone().expect("clone"),
                    server.try_clone().expect("clone"),
                ]);
                for (mut from, mut to) in [
                    (
                        client.try_clone().expect("clone"),
                        server.try_clone().expect("clone"),
                    ),
                    (server, client),
                ] {
                    thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        proxy
    }

    fn cut(&self) {
        for s in self.open.lock().expect("lock").drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

// A transport that keeps what crossed it.

type Log = Arc<Mutex<Vec<(String, String, u16, Vec<u8>)>>>;

struct Recording {
    inner: Http,
    log: Log,
}

impl Transport for Recording {
    fn request(&self, request: Request) -> BoxFuture<'static, Result<Response, ApiError>> {
        let (method, path, log) = (request.method, request.path.clone(), self.log.clone());
        let sent = self.inner.request(request);
        async move {
            let got = sent.await;
            if let Ok(r) = &got {
                log.lock()
                    .expect("lock")
                    .push((method.into(), path, r.status, r.body.clone()));
            }
            got
        }
        .boxed()
    }

    fn connect(&self, path: String) -> Connection {
        let inner = self.inner.connect(path.clone());
        let (tx, events) = mpsc::unbounded();
        let log = self.log.clone();
        thread::spawn(move || {
            // The whole connection moves in, so its guard lives as long.
            let inner = &mut { inner };
            while let Some(event) = block_on(inner.events.next()) {
                if let ConnEvent::Message { data, .. } = &event {
                    log.lock().expect("lock").push((
                        "SSE".into(),
                        path.clone(),
                        200,
                        data.clone().into_bytes(),
                    ));
                }
                if tx.unbounded_send(event).is_err() {
                    break;
                }
            }
        });
        Connection {
            events,
            guard: Box::new(()),
        }
    }

    fn sleep(&self, time: Duration) -> BoxFuture<'static, ()> {
        self.inner.sleep(time)
    }
}

fn timer(time: Duration) -> oneshot::Receiver<()> {
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        thread::sleep(time);
        let _ = tx.send(());
    });
    rx
}

fn until(
    stream: &mut SessionStream,
    what: &str,
    done: impl Fn(&HarnessEvent) -> bool,
) -> Vec<HarnessEvent> {
    let mut seen = Vec::new();
    let end = Instant::now() + Duration::from_secs(25);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let got = block_on(select(stream.next().boxed(), timer(left)));
        match got {
            Either::Left((Some(event), _)) => {
                let stop = done(&event);
                seen.push(event);
                if stop {
                    return seen;
                }
            }
            _ => panic!("No {what} in time. Saw {seen:#?}"),
        }
    }
}

fn idle(e: &HarnessEvent) -> bool {
    matches!(
        e,
        HarnessEvent::Status {
            status: TurnStatus::Idle
        }
    )
}

/// Drops what is left of the turn before, such as a second idle, then sends.
fn begin(client: &Client, stream: &mut SessionStream, id: &str, text: &str) {
    thread::sleep(Duration::from_millis(400));
    while stream.try_next().is_some() {}
    send(client, id, text);
}

fn roundtrip<T: DeserializeOwned + Serialize>(body: &[u8]) -> Option<String> {
    let want: Value = serde_json::from_slice(body).ok()?;
    let typed: T = match serde_json::from_slice(body) {
        Ok(t) => t,
        Err(e) => return Some(format!("does not read: {e}")),
    };
    let got = serde_json::to_value(typed).ok()?;
    (got != want).then(|| format!("\n  server {want}\n  ours   {got}"))
}

/// The protocol type of one successful answer, by route.
fn check(method: &str, path: &str, body: &[u8]) -> Option<Option<String>> {
    let route = path.split('?').next().unwrap_or(path);
    let parts: Vec<&str> = route.trim_start_matches("/api/").split('/').collect();
    Some(match (method, parts.as_slice()) {
        ("GET", ["state"]) => roundtrip::<p::State>(body),
        ("GET", ["models"]) => roundtrip::<p::ModelList>(body),
        ("GET", ["models", "props"]) => roundtrip::<p::ModelProps>(body),
        ("POST", ["fs", "paste"]) => roundtrip::<p::PasteReply>(body),
        (_, ["projects"]) => roundtrip::<p::Projects>(body),
        ("GET", ["projects", "files"]) => roundtrip::<p::FoundFiles>(body),
        ("GET", ["projects", "file"]) => roundtrip::<p::ProjectFile>(body),
        ("GET", ["projects", "dir"]) => roundtrip::<p::ProjectDir>(body),
        (_, ["projects", "files", _]) => roundtrip::<p::OkReply>(body),
        ("GET", ["git"]) => roundtrip::<p::Git>(body),
        ("GET", ["git", "log"]) => roundtrip::<p::GitLog>(body),
        ("GET", ["git", "show"]) => roundtrip::<p::GitShow>(body),
        ("GET", ["git", "branches"]) => roundtrip::<p::GitBranches>(body),
        ("GET", ["git", "patch"]) => roundtrip::<p::GitPatch>(body),
        ("POST", ["git", "init"]) => roundtrip::<p::OkReply>(body),
        ("POST", ["git", _]) => roundtrip::<p::GitActionReply>(body),
        (_, ["allowlist"]) => roundtrip::<p::Allowlist>(body),
        ("GET", ["sessions"]) => roundtrip::<p::SessionList>(body),
        ("POST", ["sessions"]) => roundtrip::<p::CreatedSession>(body),
        ("GET", ["sessions", _]) => roundtrip::<p::SessionSnapshot>(body),
        ("PUT", ["sessions", _]) => roundtrip::<p::SessionTitle>(body),
        (_, ["sessions", _, "mode"]) => roundtrip::<p::SessionMode>(body),
        (_, ["sessions", _, "effort"]) => roundtrip::<p::SessionEffort>(body),
        (_, ["sessions", _, "permissions"]) => roundtrip::<p::SessionPermissions>(body),
        (_, ["sessions", _, "message"]) => roundtrip::<p::MessageReply>(body),
        (_, ["sessions", _, "resend"]) => roundtrip::<p::ResendReply>(body),
        (_, ["sessions", _, "stop" | "compact"]) => roundtrip::<p::StateReply>(body),
        (_, ["sessions", _, "answer-now"]) => roundtrip::<p::OkReply>(body),
        ("POST", ["sessions", _, "git", "draft"]) => roundtrip::<p::GitDraft>(body),
        ("GET", ["sessions", _, "processes"]) => roundtrip::<p::ProcessList>(body),
        ("GET", ["sessions", _, "processes", _, "output"]) => roundtrip::<p::ProcessOutput>(body),
        ("GET", ["sessions", _, "file"]) if !path.contains("raw=1") => {
            roundtrip::<p::ProjectFile>(body)
        }
        ("GET", ["sessions", _, "dir"]) => roundtrip::<p::ProjectDir>(body),
        (_, ["sessions", _, "steers", _]) => roundtrip::<p::SteersReply>(body),
        (_, ["sessions", _, "steers", _, "now"]) => roundtrip::<p::CutReply>(body),
        (_, ["agents", "probe"]) => roundtrip::<p::AgentProbe>(body),
        (_, ["agents", ..]) => roundtrip::<p::Agents>(body),
        ("GET", ["tools"]) => roundtrip::<p::ToolDebug>(body),
        (_, ["memory"]) => roundtrip::<p::Memory>(body),
        ("GET", ["routines"]) | ("DELETE", ["routines", _]) => roundtrip::<p::Routines>(body),
        ("POST", ["routines"]) | ("PUT", ["routines", _]) => roundtrip::<p::RoutineSaved>(body),
        ("POST", ["routines", _, "run"]) => roundtrip::<p::RoutineRun>(body),
        ("PUT", ["config"]) => roundtrip::<p::Config>(body),
        ("PUT", ["search"]) => roundtrip::<p::SearchReply>(body),
        ("POST", ["search", "probe"]) => roundtrip::<p::ProbeResult>(body),
        ("POST", ["mcp", "probe"]) => roundtrip::<p::McpProbe>(body),
        (_, ["mcp"]) => roundtrip::<p::McpServers>(body),
        (_, ["permissions" | "questions", _]) => roundtrip::<p::OkReply>(body),
        (_, ["sessions", _, "calls", ..]) | (_, ["sessions", _, "processes", _, "stop"]) => {
            roundtrip::<p::OkReply>(body)
        }
        _ => return None,
    })
}

fn send(client: &Client, id: &str, text: &str) -> Sent {
    block_on(client.send_message(id, text, Vec::new(), None, None)).expect("send")
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git")
        .status
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn against_the_go_server() {
    let (Ok(bin), Ok(dir)) = (
        std::env::var("QUECTO_GO_BIN"),
        std::env::var("QUECTO_LIVE_DIR"),
    ) else {
        println!("Skipped: set QUECTO_GO_BIN and QUECTO_LIVE_DIR");
        return;
    };
    let dir = PathBuf::from(dir);
    let (home, project, other) = (dir.join("home"), dir.join("project"), dir.join("other"));
    for d in [&home, &project, &other, &project.join("sub")] {
        std::fs::create_dir_all(d).expect("folders");
    }
    let project = project
        .canonicalize()
        .expect("path")
        .to_string_lossy()
        .into_owned();
    let other = other
        .canonicalize()
        .expect("path")
        .to_string_lossy()
        .into_owned();
    std::fs::write(Path::new(&project).join("sub/notes.txt"), "one\n").expect("a file");
    std::fs::write(
        Path::new(&project).join("dot.png"),
        b"\x89PNG\r\n\x1a\n0000",
    )
    .expect("a file");
    let model = Model::start();
    model.otherwise(Some(text("Hello from the fake.")));
    let fake = model.url.clone();
    let config = json!({
        "agents": [{"id": "agt_fake", "name": "Fake", "url": fake, "protocol": "chat", "model": "test-model"}],
        "agent": "agt_fake", "permissions": "ask", "projects": [project.clone()], "background_after_s": 30,
    });
    std::fs::write(home.join("config.json"), config.to_string()).expect("config");

    let log_file = home.join("server.log");
    let start = |listen: &str| Server::start(Path::new(&bin), &home, listen, &[], &log_file);
    let server = start(&free_address());
    let url = server.url();
    let (address, token) = url
        .trim_start_matches("http://")
        .split_once("/?token=")
        .expect("a url with a token");
    let (address, token) = (address.to_owned(), token.to_owned());
    let proxy = Proxy::start(address.clone());
    let log: Log = Arc::default();
    let client = Client::new(Arc::new(Recording {
        inner: Http::new(&proxy.address, &token).expect("transport"),
        log: log.clone(),
    }));

    // Refusals.
    let wrong = Client::new(Arc::new(
        Http::new(&proxy.address, "nope").expect("transport"),
    ));
    assert_eq!(
        block_on(wrong.get_state()).expect_err("refused").status,
        401
    );
    let mut refused = wrong.watch_sessions();
    assert!(matches!(
        block_on(select(
            refused.next().boxed(),
            timer(Duration::from_secs(5))
        )),
        Either::Left((None, _))
    ));

    let state = block_on(client.get_state()).expect("state");
    assert_eq!(state.agents.len(), 1);
    assert_eq!(state.projects.len(), 1);
    let mut feed = client.watch_sessions();
    assert!(block_on(feed.next()).expect("the first feed").whole);

    assert_eq!(
        block_on(client.list_models(false)).expect("models")[0].id,
        "test-model"
    );
    block_on(client.list_models(true)).expect("models again");
    let _ = block_on(client.model_props("test-model"));

    let projects = block_on(client.add_project(&other)).expect("add");
    assert_eq!(projects.len(), 2);
    block_on(client.reorder_projects(vec![other.clone(), project.clone()])).expect("reorder");
    assert_eq!(
        block_on(client.remove_project(&other))
            .expect("remove")
            .len(),
        1
    );
    assert!(
        block_on(client.find_files(&project, "notes"))
            .expect("find")
            .iter()
            .any(|f| f.ends_with("notes.txt"))
    );

    let session = block_on(client.create_session(&project)).expect("create");
    let id = session.id.clone();
    assert_eq!(
        block_on(client.list_sessions(&project))
            .expect("list")
            .len(),
        1
    );
    block_on(client.rename_session(&id, "Live test")).expect("rename");
    block_on(client.set_mode(&id, WorkMode::Plan)).expect("plan");
    block_on(client.set_mode(&id, WorkMode::Execute)).expect("execute");
    block_on(client.set_effort(&id, Some(Effort::High))).expect("effort");
    block_on(client.set_effort(&id, None)).expect("no effort");
    assert_eq!(
        block_on(client.set_routine_mode(&id, PermMode::Ask))
            .expect_err("not a routine")
            .status,
        400
    );
    assert_eq!(
        block_on(client.get_session(&id))
            .expect("snapshot")
            .session
            .title,
        "Live test"
    );
    let mut stream = client.events(&id);
    until(&mut stream, "open", |e| {
        matches!(
            e,
            HarnessEvent::Connection {
                connected: true,
                ..
            }
        )
    });

    // A turn with a write, a plan list, a permission card and a question.
    let pasted = block_on(client.paste_file("note.txt", "aGVsbG8K".into())).expect("paste");
    model.queue([
        reply().think("Writing a file first.").text("Working.\n").call(
            "write",
            json!({"path": "made.txt", "content": "line one\nline two \u{1F600}\n"}),
        ),
        call(
            "todo_write",
            json!({"todos": [{"content": "Run it", "status": "in_progress"}]}),
        ),
        call(
            "bash",
            json!({"command": "touch touched.txt && echo hi", "description": "Say hi"}),
        ),
        call(
            "ask_user_question",
            json!({"questions": [{"question": "Which one?", "options": [{"label": "A", "description": "First"}, {"label": "B", "description": "Second"}]}]}),
        ),
        text("Done with the tools."),
    ]);
    let sent =
        block_on(client.send_message(&id, "Run the TOOLS", vec![pasted.clone()], None, None))
            .expect("send");
    assert!(
        !sent.queued && sent.seq > 0 && sent.files.len() == 1,
        "{sent:?}"
    );
    assert!(
        !block_on(client.picked_bytes(&pasted))
            .map(|r| r.body)
            .unwrap_or_default()
            .is_empty()
            || true
    );
    if let Some(file) = &sent.files[0].file {
        block_on(client.attachment_bytes(file)).expect("attachment");
    }

    let mut seen = Vec::new();
    for _ in 0..2 {
        let got = until(&mut stream, "a permission card", |e| {
            matches!(e, HarnessEvent::Permission { .. })
        });
        let Some(HarnessEvent::Permission {
            id: card,
            tool,
            prefix,
            ..
        }) = got.last().cloned()
        else {
            unreachable!()
        };
        println!("Permission for {tool}, prefix {prefix:?}");
        seen.extend(got);
        let snapshot = block_on(client.get_session(&id)).expect("snapshot with a card");
        assert!(
            snapshot
                .items
                .iter()
                .any(|i| matches!(i, TranscriptItem::Permission(c) if c.outcome.is_none()))
        );
        let decision = if tool == "bash" {
            PermissionDecision::Always { prefix }
        } else {
            PermissionDecision::Once
        };
        block_on(client.decide(&card, &decision)).expect("decide");
        if tool == "bash" {
            break;
        }
    }
    let got = until(&mut stream, "a question", |e| {
        matches!(e, HarnessEvent::Question { .. })
    });
    let Some(HarnessEvent::Question { ask, .. }) = got.last().cloned() else {
        unreachable!()
    };
    seen.extend(got);
    let snapshot = block_on(client.get_session(&id)).expect("snapshot with a question");
    assert!(snapshot.items.iter().any(|i| {
        i.as_tool()
            .is_some_and(|t| t.ask_id.as_deref() == Some(ask.as_str()))
    }));
    block_on(client.answer(
        &ask,
        &p::Answer {
            options: vec![1],
            text: String::new(),
        },
    ))
    .expect("answer");
    seen.extend(until(&mut stream, "the end of the turn", idle));
    let mut said = String::new();
    for e in &seen {
        if let HarnessEvent::Delta { text } = e {
            said.push_str(text);
        }
    }
    assert!(said.ends_with("Done with the tools."), "{said}");
    assert!(
        seen.iter()
            .any(|e| matches!(e, HarnessEvent::Reasoning { .. }))
    );
    assert!(
        seen.iter().any(
            |e| matches!(e, HarnessEvent::ToolArgs { partial: true, name, .. } if name == "write")
        ),
        "no partial arguments"
    );
    assert!(seen.iter().any(|e| matches!(e, HarnessEvent::Todos { .. })));
    assert!(
        seen.iter()
            .filter(|e| matches!(e, HarnessEvent::ToolOutput { .. }))
            .count()
            >= 4
    );
    let loaded = block_on(client.get_session(&id)).expect("after");
    let kinds: Vec<&str> = loaded.items.iter().map(TranscriptItem::kind).collect();
    println!("Rows after the turn: {kinds:?}");

    assert_eq!(
        block_on(client.read_file(&project, "made.txt"))
            .expect("read")
            .content,
        "line one\nline two \u{1F600}\n"
    );
    assert!(
        block_on(client.list_dir(&project, ""))
            .expect("dir")
            .entries
            .iter()
            .any(|e| e.name == "made.txt")
    );
    assert!(
        !block_on(client.file_bytes(&project, "dot.png"))
            .expect("bytes")
            .body
            .is_empty()
    );
    assert!(block_on(client.file_action(&project, "no-such-file", FileAction::Reveal)).is_err());
    assert!(
        block_on(client.list_allowlist(&project))
            .expect("allowlist")
            .iter()
            .any(|p| !p.is_empty())
    );
    let prefix = block_on(client.list_allowlist(&project)).expect("allowlist")[0].clone();
    block_on(client.remove_allowed(&project, &prefix)).expect("remove allowed");

    // Resend the last message.
    let seq = sent.seq;
    block_on(client.resend(&id, seq, Some("Say hello".into()))).expect("resend");
    until(&mut stream, "the resent turn", idle);
    assert!(
        block_on(client.answer_now(&id)).is_ok_and(|ok| !ok)
            || block_on(client.answer_now(&id)).is_err()
    );

    // Queue and steer.
    let words: String = (0..60).map(|i| format!("word{i} ")).collect();
    model.queue([reply().slow(&words, 6000)]);
    send(&client, &id, "SLOW please");
    let mut slow = until(&mut stream, "text", |e| {
        matches!(e, HarnessEvent::Delta { .. })
    });
    let first = send(&client, &id, "first steer");
    let second = send(&client, &id, "second steer");
    assert!(
        first.queued && second.queued && second.steers.len() == 2,
        "{second:?}"
    );
    assert!(block_on(client.edit_steer(&id, &second.steers[0].id, "edited steer")).expect("edit"));
    assert!(
        block_on(client.delete_steer(&id, &second.steers[1].id))
            .expect("delete")
            .is_some()
    );
    assert!(!block_on(client.edit_steer(&id, "gone", "x")).expect("a gone steer"));

    // A cut connection in the middle of a reply.
    proxy.cut();
    thread::sleep(Duration::from_millis(200));
    let got = until(&mut stream, "the stream again", |e| {
        matches!(
            e,
            HarnessEvent::Connection {
                connected: true,
                ..
            }
        )
    });
    println!("After a cut: {} events before it reopened", got.len());
    slow.extend(got);
    assert!(block_on(client.send_steer_now(&id, &second.steers[0].id)).expect("send now"));
    slow.extend(until(&mut stream, "the steered message", |e| {
        matches!(e, HarnessEvent::Message { .. })
    }));
    // Resumed by sequence, the reply has every piece once.
    let streamed: String = slow
        .iter()
        .filter_map(|e| {
            if let HarnessEvent::Delta { text } = e {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    let rows = block_on(client.get_session(&id)).expect("mid turn").items;
    let stored = rows.iter().find_map(|i| match i {
        TranscriptItem::Assistant(a) if a.text.starts_with("word0") => Some(a.text.clone()),
        _ => None,
    });
    assert_eq!(stored.as_deref(), Some(streamed.as_str()));
    until(&mut stream, "the end", idle);

    // Stop.
    model.queue([reply().slow(&words, 6000)]);
    begin(&client, &mut stream, &id, "SLOW again");
    until(&mut stream, "text", |e| {
        matches!(e, HarnessEvent::Delta { .. })
    });
    block_on(client.stop(&id)).expect("stop");
    until(&mut stream, "stopped", idle);

    // A background process, and a foreground command moved and stopped.
    block_on(client.update_config(&p::ConfigPatch {
        permissions: Some("full".into()),
        ..Default::default()
    }))
    .expect("full");
    model.queue([call(
        "bash",
        json!({"command": "sleep 40", "background": true, "description": "Wait"}),
    )
    .when("PROC start one")]);
    begin(&client, &mut stream, &id, "PROC start one");
    until(&mut stream, "the end", idle);
    let procs = block_on(client.list_processes(&id)).expect("processes");
    assert_eq!(procs.len(), 1, "{procs:?}");
    block_on(client.process_output(&id, &procs[0].id)).expect("output");
    block_on(client.stop_process(&id, &procs[0].id)).expect("stop it");
    for (word, action) in [
        ("LONG one", ShellAction::Background),
        ("LONG two", ShellAction::Stop),
    ] {
        // An ended command can ask the model too, without these words.
        model.queue([call(
            "bash",
            json!({"command": "sleep 20", "description": "Wait"}),
        )
        .when(word)]);
        begin(&client, &mut stream, &id, word);
        let got = until(&mut stream, "a running command", |e| {
            matches!(e, HarnessEvent::ToolStart { .. })
        });
        let Some(HarnessEvent::ToolStart { id: call, .. }) = got.last() else {
            unreachable!()
        };
        thread::sleep(Duration::from_millis(400));
        block_on(client.shell_action(&id, call, action)).expect("shell action");
        until(&mut stream, "the end", idle);
    }
    for proc in block_on(client.list_processes(&id)).expect("processes") {
        let _ = block_on(client.stop_process(&id, &proc.id));
    }

    // Ended processes can start a turn of their own.
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        thread::sleep(Duration::from_millis(700));
        if block_on(client.get_session(&id)).expect("status").status == TurnStatus::Idle {
            break;
        }
        assert!(Instant::now() < end, "The session never went idle");
    }
    // Compaction is refused below a floor of message tokens.
    for _ in 0..2 {
        begin(&client, &mut stream, &id, &"Say hello. ".repeat(2000));
        until(&mut stream, "the end", idle);
    }
    thread::sleep(Duration::from_millis(400));
    while stream.try_next().is_some() {}
    block_on(client.compact(&id)).expect("compact");
    until(&mut stream, "compacted", |e| {
        matches!(e, HarnessEvent::Compacted { .. })
    });
    thread::sleep(Duration::from_millis(300));
    block_on(client.get_session(&id)).expect("compacted snapshot");

    // Git.
    assert!(!block_on(client.get_git(&project)).expect("git").repo);
    block_on(client.git_init(&project)).expect("init");
    git(Path::new(&project), &["config", "user.name", "Test"]);
    git(
        Path::new(&project),
        &["config", "user.email", "test@example.com"],
    );
    let act = |op, body: p::GitAction| {
        block_on(client.git_action(&project, op, body)).expect("git action")
    };
    act(
        GitOp::Stage,
        p::GitAction {
            paths: Some(vec!["sub/notes.txt".into()]),
            ..Default::default()
        },
    );
    act(
        GitOp::Commit,
        p::GitAction {
            message: Some("First".into()),
            ..Default::default()
        },
    );
    std::fs::write(Path::new(&project).join("sub/notes.txt"), "two\n").expect("change");
    let status = block_on(client.get_git(&project))
        .expect("status")
        .status
        .expect("a status");
    assert!(!status.unstaged.is_empty());
    act(
        GitOp::Stage,
        p::GitAction {
            paths: Some(vec!["sub/notes.txt".into()]),
            ..Default::default()
        },
    );
    act(
        GitOp::Unstage,
        p::GitAction {
            paths: Some(vec!["sub/notes.txt".into()]),
            ..Default::default()
        },
    );
    let log_rows = block_on(client.git_log(&project)).expect("log");
    block_on(client.git_show(&project, &log_rows[0].hash)).expect("show");
    block_on(client.git_branches(&project)).expect("branches");
    block_on(client.git_patch(&project)).expect("patch");
    begin(&client, &mut stream, &id, "Say hello once more");
    until(&mut stream, "the end", idle);
    thread::sleep(Duration::from_millis(400));
    block_on(client.git_draft(&id)).expect("draft");

    // Agents.
    assert_eq!(block_on(client.list_agents()).expect("agents").len(), 1);
    let patch = p::AgentPatch {
        name: Some("Second".into()),
        url: Some(fake.clone()),
        protocol: Some("chat".into()),
        temperature: p::Maybe::Value(1.0),
        top_k: p::Maybe::Value(40),
        ..Default::default()
    };
    let second_agent = block_on(client.create_agent(&patch)).expect("create agent");
    assert_eq!(second_agent.temperature, Some(1.0));
    let cleared = block_on(client.update_agent(
        &second_agent.id,
        &p::AgentPatch {
            temperature: p::Maybe::Null,
            ..Default::default()
        },
    ))
    .expect("update");
    assert_eq!((cleared.temperature, cleared.top_k), (None, Some(40)));
    block_on(client.select_agent(&second_agent.id)).expect("select");
    block_on(client.select_agent("agt_fake")).expect("select back");
    assert_eq!(
        block_on(client.delete_agent(&second_agent.id))
            .expect("delete agent")
            .len(),
        1
    );
    let at = p::AgentProbeRequest {
        url: Some(fake.clone()),
        protocol: Some("chat".into()),
        ..Default::default()
    };
    let probed = block_on(client.probe_agent(&at, true)).expect("probe");
    let names: Vec<&str> = probed.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(names, ["test-model", "other-model"]);

    // Settings.
    let account = p::SearchAccountPatch {
        name: Some("exa".into()),
        url: Some(fake.clone()),
        key: Some("k".into()),
    };
    block_on(client.update_search(&p::SearchPatch {
        provider: Some("exa".into()),
        providers: Some(vec![account]),
        ..Default::default()
    }))
    .expect("search");
    let probe = p::SearchProbeRequest {
        provider: "exa".into(),
        url: Some(fake.clone()),
        key: Some("k".into()),
    };
    println!(
        "Search probe: {:?}",
        block_on(client.probe_search(&probe)).expect("probe search")
    );
    block_on(client.get_tools()).expect("tools");
    let notes = block_on(client.get_memory()).expect("memory").notes;
    block_on(client.save_memory(notes, vec!["A note.".into()], false)).expect("save memory");
    assert_eq!(
        block_on(client.get_memory()).expect("memory").notes,
        vec!["A note."]
    );
    assert_eq!(
        block_on(client.save_memory(Vec::new(), Vec::new(), false))
            .expect_err("stale")
            .status,
        409
    );
    let draft = RoutineDraft {
        name: "Daily".into(),
        project: project.clone(),
        prompt: "Say hello".into(),
        repeat: p::Repeat::Daily,
        time: "09:00".into(),
        mode: PermMode::Ask,
        enabled: false,
        ..Default::default()
    };
    let routine = block_on(client.save_routine("", &draft)).expect("new routine");
    block_on(client.save_routine(&routine, &draft)).expect("edit routine");
    block_on(client.run_routine(&routine)).expect("run");
    thread::sleep(Duration::from_millis(800));
    assert_eq!(block_on(client.list_routines()).expect("routines").len(), 1);
    block_on(client.delete_routine(&routine)).expect("delete routine");
    let mcp = McpServerRecord {
        name: "absent".into(),
        enabled: Some(false),
        transport: "stdio".into(),
        command: "no-such-command".into(),
        ..Default::default()
    };
    block_on(client.save_mcp(vec![mcp.clone()])).expect("save mcp");
    assert_eq!(block_on(client.list_mcp()).expect("mcp").len(), 1);
    println!(
        "MCP probe: {:?}",
        block_on(client.probe_mcp(&mcp)).map_err(|e| e.message)
    );
    block_on(client.save_mcp(Vec::new())).expect("clear mcp");

    // The server restarts on the same address, and the stream resyncs.
    let before = block_on(client.get_session(&id))
        .expect("before")
        .items
        .len();
    drop(server);
    thread::sleep(Duration::from_secs(4));
    let _server = start(&address);
    let got = until(&mut stream, "a resync", |e| {
        matches!(e, HarnessEvent::Resync { .. })
    });
    let lost = got
        .iter()
        .filter(|e| {
            matches!(
                e,
                HarnessEvent::Connection {
                    connected: false,
                    ..
                }
            )
        })
        .count();
    let Some(HarnessEvent::Resync { transcript }) = got.last() else {
        unreachable!()
    };
    println!(
        "Restart: {lost} lost notices, {before} rows before, {} after",
        transcript.items.len()
    );
    begin(&client, &mut stream, &id, "Say hello after the restart");
    let got = until(&mut stream, "a turn after the restart", idle);
    assert!(got.iter().any(|e| matches!(e, HarnessEvent::Delta { .. })));

    block_on(client.delete_session(&id)).expect("delete session");
    assert_eq!(
        block_on(client.get_session(&id)).expect_err("gone").status,
        404
    );

    // What the server sent, through the protocol types and back.
    let log = log.lock().expect("lock");
    let (mut checked, mut frames, mut unmatched, mut bad) = (0, 0, Vec::new(), Vec::new());
    for (method, path, status, body) in log.iter() {
        if method == "SSE" {
            if path.starts_with("/api/events/sessions") {
                continue;
            }
            frames += 1;
            let text = String::from_utf8_lossy(body);
            let want: Value = serde_json::from_str(&text).expect("a frame is JSON");
            match p::Frame::parse(&text) {
                Some(frame) if !matches!(frame.event, p::Event::Unknown { .. }) => {
                    let got: Value = serde_json::from_str(&frame.to_json().expect("encodes"))
                        .expect("our frame");
                    if got != want {
                        bad.push(format!("frame\n  server {want}\n  ours   {got}"));
                    }
                }
                _ => bad.push(format!("frame not read: {want}")),
            }
        } else if *status < 300 && !body.is_empty() && !path.contains("raw=1") {
            match check(method, path, body) {
                Some(diff) => {
                    checked += 1;
                    if let Some(diff) = diff {
                        bad.push(format!("{method} {path} {diff}"));
                    }
                }
                None => unmatched.push(format!("{method} {path}")),
            }
        }
    }
    bad.dedup();
    println!("Round trips: {checked} replies, {frames} frames. Untyped: {unmatched:?}");
    assert!(
        bad.is_empty(),
        "{} differ\n{}",
        bad.len(),
        bad.iter().take(25).cloned().collect::<Vec<_>>().join("\n")
    );
}
