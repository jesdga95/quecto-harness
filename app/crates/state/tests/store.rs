//! The entities and actions against the mock harness.

use client::mock::{Mock, Route, Seed};
use client::transport::{Connection, Request, Response, Transport};
use client::{ApiError, Client, PermissionDecision, TranscriptItem, TurnStatus};
use futures::FutureExt;
use futures::future::BoxFuture;
use gpui::TestAppContext;
use serde_json::{Value, json};
use state::notices::{Answered, ToastKind};
use state::prefs::ThemePref;
use state::session::{Effect, Rows, SessionData};
use state::{SessionChanged, Store};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn seed() -> Seed {
    serde_json::from_value(json!({"routes": {
        "GET /api/state": {"body": {"mode": "router", "agents": [{"id": "g", "name": "G", "effort": "medium"}], "agent": "g",
            "config": {"agent": "g", "permissions": "ask"}, "projects": ["/p"], "models": [{"id": "m"}]}},
        "GET /api/sessions": {"body": {"sessions": [{"id": "s1", "project": "/p", "title": "One"}]}},
        "GET /api/sessions/s1": {"body": {"id": "s1", "project": "/p", "state": "idle", "mode": "execute", "toolset": "full", "last_seq": 2,
            "entries": [{"seq": 1, "kind": "user", "content": "hi"}, {"seq": 2, "kind": "assistant", "content": "hello"}]}},
        "GET /api/sessions/s1/processes": {"body": {"processes": []}},
        "GET /api/git": {"body": {"repo": false}},
        "GET /api/models": {"body": {"models": [{"id": "m"}]}},
        "GET /api/allowlist": {"body": {"prefixes": []}},
        "GET /api/routines": {"body": {"routines": []}},
        "POST /api/sessions/s1/message": {"status": 202, "body": {"seq": 3, "attachments": []}}
    }}))
    .expect("a seed")
}

/// Runs everything due, on both clocks.
fn settle(mock: &Mock, cx: &mut TestAppContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        mock.advance(1);
        cx.executor().advance_clock(Duration::from_millis(20));
    }
    cx.run_until_parked();
}

fn start(cx: &mut TestAppContext) -> (Mock, Store) {
    let mock = Mock::new(seed(), ".".into());
    let client = mock.client();
    let store = cx.update(|cx| {
        let store = Store::new(client, None, cx);
        store.init(cx);
        store
    });
    settle(&mock, cx);
    (mock, store)
}

fn emit(mock: &Mock, frames: &[Value], cx: &mut TestAppContext) {
    for f in frames {
        mock.emit("s1", f.clone());
    }
    settle(mock, cx);
}

fn kinds(store: &Store, cx: &mut TestAppContext) -> Vec<&'static str> {
    store.session.read_with(cx, |s, _| {
        s.items.iter().map(TranscriptItem::kind).collect()
    })
}

#[gpui::test]
fn opens_the_first_session_and_follows_it(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    assert!(
        store
            .app
            .read_with(cx, |a, _| a.ready && a.project_path == "/p")
    );
    assert_eq!(kinds(&store, cx), ["user", "assistant"]);
    emit(
        &mock,
        &[
            json!({"type": "status", "state": "streaming"}),
            json!({"type": "delta", "text": "a"}),
            json!({"type": "delta", "text": "b"}),
        ],
        cx,
    );
    assert_eq!(kinds(&store, cx), ["user", "assistant", "assistant"]);
    store.session.read_with(cx, |s, _| {
        assert_eq!(s.status, TurnStatus::Streaming);
        assert!(matches!(s.items.last(), Some(TranscriptItem::Assistant(a)) if a.text == "ab"));
    });
}

#[gpui::test]
fn a_bubble_is_drawn_at_once_and_taken_back(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    drop(cx.update(|cx| store.send("more".into(), Vec::new(), cx)));
    settle(&mock, cx);
    store.session.read_with(cx, |s, _| {
        assert!(matches!(s.items.last(), Some(TranscriptItem::User(u)) if u.seq == 3))
    });

    mock.set_route(
        "POST /api/sessions/s1/message",
        Route {
            status: Some(400),
            body: Some(json!({"error": "No"})),
            ..Default::default()
        },
    );
    drop(cx.update(|cx| store.send("refused".into(), Vec::new(), cx)));
    settle(&mock, cx);
    assert_eq!(kinds(&store, cx), ["user", "assistant", "user"]);
    assert_eq!(store.toasts.read_with(cx, |t, _| t.items.len()), 1);
}

#[gpui::test]
fn a_message_during_a_turn_is_queued(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    emit(
        &mock,
        &[json!({"type": "status", "state": "streaming"})],
        cx,
    );
    mock.set_route(
        "POST /api/sessions/s1/message",
        Route {
            status: Some(202),
            body: Some(json!({"queued": true, "steers": [{"id": "q1", "text": "later"}]})),
            ..Default::default()
        },
    );
    drop(cx.update(|cx| store.send("later".into(), Vec::new(), cx)));
    settle(&mock, cx);
    assert_eq!(kinds(&store, cx), ["user", "assistant"]);
    assert_eq!(store.session.read_with(cx, |s, _| s.steers.len()), 1);
    emit(&mock, &[json!({"type": "queued", "steers": []})], cx);
    assert_eq!(store.session.read_with(cx, |s, _| s.steers.len()), 0);
}

#[gpui::test]
fn a_card_is_answered_once_and_reopens_when_refused(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    emit(
        &mock,
        &[
            json!({"type": "permission", "id": "p1", "tool": "bash", "command": "ls", "prefix": "ls"}),
        ],
        cx,
    );
    let outcome = |store: &Store, cx: &mut TestAppContext| {
        store
            .session
            .read_with(cx, |s, _| s.blocking_permission().is_none())
    };
    assert!(!outcome(&store, cx));
    mock.set_route(
        "POST /api/permissions/p1",
        Route {
            status: Some(409),
            body: Some(json!({"error": "Gone"})),
            ..Default::default()
        },
    );
    cx.update(|cx| store.decide("p1".into(), PermissionDecision::Once, cx));
    assert!(outcome(&store, cx), "the card closes on the click");
    settle(&mock, cx);
    assert!(!outcome(&store, cx), "a refusal reopens it");

    mock.set_route(
        "POST /api/permissions/p1",
        Route {
            body: Some(json!({"ok": true})),
            ..Default::default()
        },
    );
    cx.update(|cx| {
        store.decide("p1".into(), PermissionDecision::Once, cx);
        store.decide("p1".into(), PermissionDecision::Once, cx);
    });
    settle(&mock, cx);
    let sent = mock
        .requests()
        .iter()
        .filter(|r| r.1 == "/api/permissions/p1")
        .count();
    assert_eq!(sent, 2, "the refused one and one more");
}

#[gpui::test]
fn full_auto_is_asked_about(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    cx.update(|cx| store.set_perm_mode(client::protocol::PermMode::Full, cx));
    settle(&mock, cx);
    assert!(store.confirm.read_with(cx, |c, _| c.current.is_some()));
    cx.update(|cx| store.answer_confirm(Answered::Cancel, cx));
    settle(&mock, cx);
    assert!(!mock.requests().iter().any(|r| r.1 == "/api/config"));
}

#[gpui::test]
fn a_lost_connection_stays_until_it_is_back(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_down(true);
    settle(&mock, cx);
    for _ in 0..3 {
        mock.advance(3100);
        settle(&mock, cx);
    }
    assert!(!store.app.read_with(cx, |a, _| a.connected));
    assert!(store.toasts.read_with(cx, |t, _| {
        t.items.iter().any(|t| t.kind == ToastKind::Connection)
    }));
    mock.set_down(false);
    mock.advance(3100);
    settle(&mock, cx);
    assert!(store.app.read_with(cx, |a, _| a.connected));
}

#[gpui::test]
fn preferences_are_kept_in_their_file(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!("quecto-prefs-{}.json", std::process::id()));
    let client = Mock::new(seed(), ".".into()).client();
    cx.update(|cx| {
        let store = Store::new(client.clone(), Some(path.clone()), cx);
        store.set_theme(ThemePref::Dark, cx);
        store.toggle_folded("/p", cx);
        let again = Store::new(client, Some(path.clone()), cx);
        let prefs = again.prefs.read(cx);
        assert_eq!(prefs.theme, ThemePref::Dark);
        assert!(prefs.folded_projects.contains("/p"));
    });
    let _ = std::fs::remove_file(path);
}

/// Records whether each answer was read on the main thread.
struct Watched {
    inner: Mock,
    executor: gpui::BackgroundExecutor,
    read_on_main: Arc<Mutex<Vec<(String, bool)>>>,
}

impl Transport for Watched {
    fn request(&self, request: Request) -> BoxFuture<'static, Result<Response, ApiError>> {
        let (executor, log) = (self.executor.clone(), self.read_on_main.clone());
        let path = request.path.clone();
        let answer = self.inner.request(request);
        async move {
            let got = answer.await;
            log.lock()
                .expect("the log")
                .push((path, executor.is_main_thread()));
            got
        }
        .boxed()
    }
    fn connect(&self, path: String) -> Connection {
        self.inner.connect(path)
    }
    fn sleep(&self, time: Duration) -> BoxFuture<'static, ()> {
        self.inner.sleep(time)
    }
}

#[gpui::test]
fn a_session_is_parsed_off_the_main_thread(cx: &mut TestAppContext) {
    let mock = Mock::new(seed(), ".".into());
    let read_on_main = Arc::new(Mutex::new(Vec::new()));
    let client = Client::new(Arc::new(Watched {
        inner: mock.clone(),
        executor: cx.executor(),
        read_on_main: read_on_main.clone(),
    }));
    let store = cx.update(|cx| {
        let store = Store::new(client, None, cx);
        store.init(cx);
        store
    });
    settle(&mock, cx);
    // A resync reads the session again, from inside the stream.
    emit(&mock, &[json!({"type": "resync"})], cx);
    cx.update(|cx| store.open_run("s1".into(), cx));
    settle(&mock, cx);
    let reads: Vec<bool> = read_on_main
        .lock()
        .expect("the log")
        .iter()
        .filter(|r| r.0 == "/api/sessions/s1")
        .map(|r| r.1)
        .collect();
    assert_eq!(reads, [false, false, false]);
}

#[test]
fn streamed_text_does_not_rescan_for_written_files() {
    let mut session = SessionData::default();
    let effects = session.apply(client::HarnessEvent::Delta { text: "a".into() }, 0);
    assert!(!effects.contains(&Effect::Announce));
}

#[gpui::test]
fn an_accepted_card_clears_the_error_bar(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    emit(
        &mock,
        &[json!({"type": "permission", "id": "p1", "tool": "bash", "command": "ls"})],
        cx,
    );
    cx.update(|cx| store.app.update(cx, |a, _| a.error = "Earlier".into()));
    cx.update(|cx| store.decide("p1".into(), PermissionDecision::Once, cx));
    settle(&mock, cx);
    assert_eq!(store.app.read_with(cx, |a, _| a.error.clone()), "");
}

#[test]
fn an_edited_routine_keeps_its_time_zone() {
    let routine = client::Routine {
        zone: "Europe/Madrid".into(),
        ..Default::default()
    };
    let draft = state::drafts::routine_draft(Some(&routine), "/p");
    assert_eq!(draft.zone.as_deref(), Some("Europe/Madrid"));
}

fn route(status: u16, delay_ms: u64, body: Value) -> Route {
    Route {
        status: Some(status),
        delay_ms,
        body: Some(body),
        ..Default::default()
    }
}

fn posted(mock: &Mock, path: &str) -> Vec<Value> {
    let requests = mock.requests().into_iter();
    requests
        .filter(|r| r.0 == "POST" && r.1 == path)
        .map(|r| r.2)
        .collect()
}

#[gpui::test]
fn two_quick_sends_on_the_empty_screen_make_one_session(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_route(
        "POST /api/sessions",
        route(201, 30, json!({"id": "n1", "project": "/p"})),
    );
    mock.set_route(
        "POST /api/sessions/n1/message",
        route(202, 10, json!({"seq": 1, "attachments": []})),
    );
    cx.update(|cx| {
        store.new_session(cx);
        drop(store.send("first".into(), Vec::new(), cx));
        drop(store.send("second".into(), Vec::new(), cx));
    });
    for _ in 0..30 {
        settle(&mock, cx);
    }
    assert_eq!(posted(&mock, "/api/sessions").len(), 1);
    let sent: Vec<Value> = posted(&mock, "/api/sessions/n1/message")
        .iter()
        .map(|b| b["text"].clone())
        .collect();
    assert_eq!(sent, [json!("first"), json!("second")]);
    assert_eq!(store.session.read_with(cx, |s, _| s.id.clone()), "n1");
}

#[gpui::test]
fn a_half_written_edit_outlasts_opening_a_session(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    emit(
        &mock,
        &[json!({"type": "queued", "steers": [{"id": "q1", "text": "later"}]})],
        cx,
    );
    cx.update(|cx| {
        store.edit_steer("q1", cx);
        store.set_edit_text("later, but".into(), cx);
        store.select_session("s1", cx);
    });
    settle(&mock, cx);
    store.session.read_with(cx, |s, _| {
        assert_eq!(
            (s.editing.as_str(), s.edit_text.as_str()),
            ("q1", "later, but")
        );
    });
}

fn watch(store: &Store, cx: &mut TestAppContext) -> Arc<Mutex<Vec<SessionChanged>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    cx.update(|cx| {
        cx.subscribe(&store.session, move |_, event: &SessionChanged, _| {
            into.lock().expect("the list").push(event.clone());
        })
        .detach();
    });
    seen
}

#[gpui::test]
fn an_update_names_the_rows_it_touched(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    let seen = watch(&store, cx);
    let last = |cx: &mut TestAppContext| {
        let id = store.session.read_with(cx, |s, _| {
            s.items
                .last()
                .map(|i| i.id().to_owned())
                .unwrap_or_default()
        });
        let mut list = seen.lock().expect("the list");
        let got = list.pop().expect("an event");
        list.clear();
        (got, id)
    };
    emit(&mock, &[json!({"type": "delta", "text": "a"})], cx);
    let (got, id) = last(cx);
    let rows = |added: &[&String], changed: &[&String]| {
        SessionChanged::Updated(Rows {
            added: added.iter().map(|s| (*s).clone()).collect(),
            changed: changed.iter().map(|s| (*s).clone()).collect(),
            removed: Vec::new(),
        })
    };
    assert_eq!(got, rows(&[&id], &[]));
    emit(&mock, &[json!({"type": "delta", "text": "b"})], cx);
    assert_eq!(last(cx).0, rows(&[], &[&id]));

    // A refused message takes its bubble back and says so.
    mock.set_route(
        "POST /api/sessions/s1/message",
        route(400, 10, json!({"error": "No"})),
    );
    drop(cx.update(|cx| store.send("x".into(), Vec::new(), cx)));
    cx.run_until_parked();
    let bubble = last(cx).1;
    settle(&mock, cx);
    for _ in 0..3 {
        settle(&mock, cx);
    }
    let removed = seen.lock().expect("the list").iter().any(
        |e| matches!(e, SessionChanged::Updated(r) if r.removed == std::slice::from_ref(&bubble)),
    );
    assert!(removed);
}

#[gpui::test]
fn a_large_write_arrives_in_pieces(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    let content = "let x = 1; // line\n".repeat(55_000);
    let raw = json!({"path": "big.rs", "content": content}).to_string();
    assert!(raw.len() > 1_000_000);
    let started = std::time::Instant::now();
    for piece in raw.as_bytes().chunks(64) {
        let piece = std::str::from_utf8(piece).expect("ASCII");
        mock.emit(
            "s1",
            json!({"type": "tool_call", "index": 0, "id": "c1", "name": "write", "arguments": piece}),
        );
    }
    settle(&mock, cx);
    println!(
        "{} fragments, {} bytes: {:?}",
        raw.len().div_ceil(64),
        raw.len(),
        started.elapsed()
    );
    store.session.read_with(cx, |s, _| {
        let tool = s.items.last().and_then(TranscriptItem::as_tool);
        let got = tool.and_then(|t| t.args["content"].as_str());
        assert_eq!(got, Some(content.as_str()));
    });
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn only_a_new_file_is_announced_while_it_is_written() {
    let mut session = SessionData::default();
    let call = |args: Value| client::HarnessEvent::ToolArgs {
        id: "c".into(),
        name: "write".into(),
        args: args.as_object().cloned().unwrap_or_default(),
        partial: true,
    };
    session.apply(
        client::HarnessEvent::ToolCall {
            id: "c".into(),
            name: "write".into(),
            args: Default::default(),
        },
        0,
    );
    let first = session.apply(call(json!({"path": "a.svg", "content": "<s"})), 0);
    assert_eq!(first, [Effect::Announce]);
    let next = session.apply(call(json!({"path": "a.svg", "content": "<svg"})), 0);
    assert!(next.is_empty());
}

#[gpui::test]
fn a_save_answers_with_the_error_text(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_route(
        "PUT /api/config",
        route(400, 0, json!({"error": "Bad shell"})),
    );
    let mut saved = cx.update(|cx| store.save_config(Default::default(), cx));
    settle(&mock, cx);
    assert_eq!(saved.try_recv(), Ok(Some(Err("Bad shell".to_owned()))));

    mock.set_route(
        "POST /api/fs/paste",
        route(200, 0, json!({"path": "/t/a.png"})),
    );
    let mut pasted = cx.update(|cx| store.paste_file("a.png".into(), b"foob".to_vec(), cx));
    for _ in 0..3 {
        settle(&mock, cx);
    }
    assert_eq!(pasted.try_recv(), Ok(Some(Ok("/t/a.png".to_owned()))));
    assert_eq!(posted(&mock, "/api/fs/paste")[0]["data"], "Zm9vYg==");
}

#[test]
fn an_edited_listen_address_is_patched() {
    let was = client::Config {
        listen: ":8099".into(),
        agent: "g".into(),
        permissions: Default::default(),
        toolset: client::protocol::Toolset::Full,
        tools: Vec::new(),
        compact_at: 0.8,
        max_tool_calls: 50,
        subagent_wait: false,
        shell: String::new(),
        command_timeout_s: 120,
        background_after_s: 30,
        output_limit_bytes: 16384,
        projects: Vec::new(),
    };
    let now = client::Config {
        listen: ":9000".into(),
        ..was.clone()
    };
    let patch = state::drafts::config_patch(&now, &was);
    assert_eq!(patch.listen.as_deref(), Some(":9000"));
    assert_eq!(state::drafts::config_patch(&was, &was).listen, None);
}

/// Starts with the allowlist held back, so the start session is still to open.
fn start_slowly(cx: &mut TestAppContext) -> (Mock, Store) {
    let mock = Mock::new(seed(), ".".into());
    mock.set_route(
        "GET /api/allowlist",
        route(200, 500, json!({"prefixes": []})),
    );
    mock.set_route(
        "GET /api/sessions/s2",
        route(
            200,
            0,
            json!({"id": "s2", "project": "/p", "state": "idle", "entries": []}),
        ),
    );
    mock.set_route(
        "GET /api/sessions/s2/processes",
        route(200, 0, json!({"processes": []})),
    );
    let client = mock.client();
    let store = cx.update(|cx| {
        let store = Store::new(client, None, cx);
        store.init(cx);
        store
    });
    settle(&mock, cx);
    assert!(store.app.read_with(cx, |a, _| a.ready));
    (mock, store)
}

/// The session on screen once the allowlist has arrived.
fn shown_later(mock: &Mock, store: &Store, cx: &mut TestAppContext) -> String {
    mock.advance(1000);
    for _ in 0..5 {
        settle(mock, cx);
    }
    store.session.read_with(cx, |s, _| s.id.clone())
}

#[gpui::test]
fn the_start_session_opens_when_nothing_else_is_chosen(cx: &mut TestAppContext) {
    let (mock, store) = start_slowly(cx);
    assert_eq!(shown_later(&mock, &store, cx), "s1");
}

#[gpui::test]
fn a_session_picked_right_after_start_stays_picked(cx: &mut TestAppContext) {
    let (mock, store) = start_slowly(cx);
    cx.update(|cx| store.select_session("s2", cx));
    settle(&mock, cx);
    assert_eq!(shown_later(&mock, &store, cx), "s2");
}

#[gpui::test]
fn a_new_session_right_after_start_stays_empty(cx: &mut TestAppContext) {
    let (mock, store) = start_slowly(cx);
    cx.update(|cx| store.new_session(cx));
    assert_eq!(shown_later(&mock, &store, cx), "");
}

#[gpui::test]
fn deleting_the_picked_session_right_after_start_opens_the_next_once(cx: &mut TestAppContext) {
    let (mock, store) = start_slowly(cx);
    mock.set_route("DELETE /api/sessions/s2", route(200, 0, json!({})));
    cx.update(|cx| store.select_session("s2", cx));
    settle(&mock, cx);
    cx.update(|cx| store.delete_session("s2".into(), cx));
    settle(&mock, cx);
    assert_eq!(shown_later(&mock, &store, cx), "s1");
    let opened = mock.requests().into_iter();
    assert_eq!(opened.filter(|r| r.1 == "/api/sessions/s1").count(), 1);
}

/// Sends and settles until the outcome is known.
fn outcome(mock: &Mock, store: &Store, text: &str, cx: &mut TestAppContext) -> Result<(), String> {
    let mut sent = cx.update(|cx| store.send(text.into(), Vec::new(), cx));
    for _ in 0..10 {
        settle(mock, cx);
        if let Ok(Some(outcome)) = sent.try_recv() {
            return outcome;
        }
    }
    panic!("no outcome")
}

fn said(store: &Store, text: &str, cx: &mut TestAppContext) -> usize {
    store.session.read_with(cx, |s, _| {
        let users = s.items.iter().filter_map(|i| match i {
            TranscriptItem::User(u) => Some(u),
            _ => None,
        });
        users.filter(|u| u.text == text).count()
    })
}

#[gpui::test]
fn a_message_refused_for_want_of_a_model_is_answered_as_an_error(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_route(
        "POST /api/sessions/s1/message",
        route(400, 0, json!({"error": "The agent has no model"})),
    );
    assert_eq!(
        outcome(&mock, &store, "go", cx),
        Err("The agent has no model".to_owned())
    );
    assert_eq!(said(&store, "go", cx), 0);
}

#[gpui::test]
fn a_message_to_an_unreachable_server_is_answered_as_an_error(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_down(true);
    assert!(outcome(&mock, &store, "go", cx).is_err());
    assert_eq!(said(&store, "go", cx), 0);
    cx.update(|cx| store.new_session(cx));
    assert!(outcome(&mock, &store, "first", cx).is_err());
}

fn lost() -> Route {
    Route {
        lost: true,
        ..route(202, 0, json!({"seq": 3}))
    }
}

fn session_with(text: &str) -> Value {
    json!({"id": "s1", "project": "/p", "state": "idle", "mode": "execute", "last_seq": 3,
        "entries": [{"seq": 1, "kind": "user", "content": "hi"},
            {"seq": 2, "kind": "assistant", "content": "hello"},
            {"seq": 3, "kind": "user", "content": text}]})
}

#[gpui::test]
fn a_lost_answer_is_settled_by_reading_the_session(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_route("POST /api/sessions/s1/message", lost());
    mock.set_route("GET /api/sessions/s1", route(200, 0, session_with("go")));
    assert_eq!(outcome(&mock, &store, "go", cx), Ok(()));
    assert_eq!(said(&store, "go", cx), 1);
    assert_eq!(posted(&mock, "/api/sessions/s1/message").len(), 1);
}

#[gpui::test]
fn a_lost_answer_the_session_does_not_bear_out_is_an_error(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_route("POST /api/sessions/s1/message", lost());
    // The session holds "hi" once already, which is not this "hi".
    assert!(outcome(&mock, &store, "hi", cx).is_err());
    assert_eq!(said(&store, "hi", cx), 1);
}

#[gpui::test]
fn a_lost_answer_waits_until_the_session_can_be_read(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_route("POST /api/sessions/s1/message", lost());
    mock.set_route("GET /api/sessions/s1", lost());
    let mut sent = cx.update(|cx| store.send("go".into(), Vec::new(), cx));
    for _ in 0..5 {
        settle(&mock, cx);
    }
    assert_eq!(sent.try_recv(), Ok(None));
    assert_eq!(said(&store, "go", cx), 1);
    mock.set_route("GET /api/sessions/s1", route(200, 0, session_with("go")));
    cx.executor().advance_clock(Duration::from_secs(4));
    settle(&mock, cx);
    assert_eq!(sent.try_recv(), Ok(Some(Ok(()))));
    assert_eq!(said(&store, "go", cx), 1);
}

/// The rows of a stopped turn, live: each frame in its own batch.
fn stopped_rows(frames: &[Value], cx: &mut TestAppContext) -> Vec<(&'static str, bool)> {
    let (mock, store) = start(cx);
    drop(cx.update(|cx| store.send("go".into(), Vec::new(), cx)));
    settle(&mock, cx);
    for frame in frames {
        emit(&mock, std::slice::from_ref(frame), cx);
    }
    let ending = [
        json!({"type": "status_entry", "content": "Stopped"}),
        json!({"type": "done", "finish_reason": "stopped", "tokens": 5, "ms": 100}),
    ];
    emit(&mock, &ending, cx);
    shape(&store.session.read_with(cx, |s, _| s.items.clone())[3..])
}

/// Each row's kind, and whether it carries the turn's cost.
fn shape(items: &[TranscriptItem]) -> Vec<(&'static str, bool)> {
    let costed = |i: &TranscriptItem| matches!(i, TranscriptItem::Assistant(a) if a.cost.is_some());
    items.iter().map(|i| (i.kind(), costed(i))).collect()
}

/// The same rows of the turn as reading the stored entries draws them.
fn reloaded_rows(entries: Value) -> Vec<(&'static str, bool)> {
    let snapshot = serde_json::from_value(json!({"id": "s1", "entries": entries}));
    let snapshot: client::protocol::SessionSnapshot = snapshot.expect("a snapshot");
    shape(&client::map::transcript(snapshot, None).0.items[1..])
}

fn card() -> Value {
    json!({"tokens": 5, "ms": 100})
}

#[gpui::test]
fn a_reply_stopped_mid_text_reads_as_reloaded(cx: &mut TestAppContext) {
    let live = stopped_rows(&[json!({"type": "delta", "text": "Half a rep"})], cx);
    let stored = reloaded_rows(json!([
        {"seq": 1, "kind": "user", "content": "go"},
        {"seq": 2, "kind": "assistant", "content": "Half a rep", "meta": card()},
        {"seq": 3, "kind": "status", "content": "Stopped"}]));
    assert_eq!(live, stored);
    assert_eq!(live, [("assistant", true), ("status", false)]);
}

#[gpui::test]
fn a_reply_stopped_while_thinking_reads_as_reloaded(cx: &mut TestAppContext) {
    let live = stopped_rows(&[json!({"type": "reasoning", "text": "Hm"})], cx);
    let stored = reloaded_rows(json!([
        {"seq": 1, "kind": "user", "content": "go"},
        {"seq": 2, "kind": "assistant", "reasoning": "Hm", "meta": card()},
        {"seq": 3, "kind": "status", "content": "Stopped"}]));
    assert_eq!(live, stored);
}

#[gpui::test]
fn a_turn_stopped_before_any_output_reads_as_reloaded(cx: &mut TestAppContext) {
    let live = stopped_rows(&[], cx);
    let stored = reloaded_rows(json!([
        {"seq": 1, "kind": "user", "content": "go"},
        {"seq": 2, "kind": "status", "content": "Stopped"}]));
    assert_eq!(live, stored);
}

#[gpui::test]
fn a_turn_stopped_in_a_later_call_shows_the_cost_reloading_shows(cx: &mut TestAppContext) {
    let call = |index: i64, id: &str| json!({"type": "tool_call", "index": index, "id": id, "name": "bash", "arguments": "{}"});
    let done = json!({"type": "tool_output", "index": 0, "id": "a", "output": "ok"});
    // The newest reply is a call alone, so no row carries the cost.
    let live = stopped_rows(
        &[
            json!({"type": "delta", "text": "Running"}),
            call(0, "a"),
            done,
            call(0, "b"),
        ],
        cx,
    );
    let stored = reloaded_rows(json!([
        {"seq": 1, "kind": "user", "content": "go"},
        {"seq": 2, "kind": "assistant", "content": "Running", "tool_calls": [{"id": "a", "function": {"name": "bash"}}]},
        {"seq": 3, "kind": "tool", "tool_call_id": "a", "content": "ok"},
        {"seq": 4, "kind": "assistant", "tool_calls": [{"id": "b", "function": {"name": "bash"}}], "meta": card()},
        {"seq": 5, "kind": "status", "content": "Stopped"}]));
    assert_eq!(live, stored);
}

#[gpui::test]
fn a_refused_message_ends_the_wait_it_started(cx: &mut TestAppContext) {
    let (mock, store) = start(cx);
    mock.set_route(
        "POST /api/sessions/s1/message",
        route(400, 0, json!({"error": "No"})),
    );
    assert!(outcome(&mock, &store, "go", cx).is_err());
    assert_eq!(said(&store, "go", cx), 0);
    assert!(!cx.update(|cx| store.session.read(cx).awaiting_model));
}

/// The paths asked for when a text link is clicked after the session wrote
/// these files.
fn linked(written: &[&str], link: &str, cx: &mut TestAppContext) -> Vec<String> {
    let (mock, store) = start(cx);
    for (i, path) in written.iter().enumerate() {
        let args = json!({"path": path}).to_string();
        let id = format!("c{i}");
        let call =
            json!({"type": "tool_call", "index": i, "id": id, "name": "write", "arguments": args});
        let done = json!({"type": "tool_output", "index": i, "id": id, "name": "write", "output": "",
            "exit_code": null, "truncated": false, "meta": {"added": 1}});
        emit(&mock, &[call, done], cx);
    }
    cx.update(|cx| store.open_link(link, 0, cx));
    settle(&mock, cx);
    let asked = mock.requests().into_iter();
    asked
        .filter_map(|r| {
            r.1.split_once("/file?path=")
                .map(|p| p.1.replace("%2F", "/"))
        })
        .collect()
}

#[gpui::test]
fn a_link_opens_the_one_written_path_that_ends_in_it(cx: &mut TestAppContext) {
    assert_eq!(linked(&["a/b/hub.go"], "hub.go", cx), ["a/b/hub.go"]);
    assert_eq!(linked(&["/p/a/b/hub.go"], "./hub.go", cx), ["a/b/hub.go"]);
}

#[gpui::test]
fn a_link_two_written_paths_end_in_opens_as_given(cx: &mut TestAppContext) {
    assert_eq!(linked(&["a/hub.go", "b/hub.go"], "hub.go", cx), ["hub.go"]);
}

#[gpui::test]
fn a_link_does_not_match_part_of_a_name(cx: &mut TestAppContext) {
    assert_eq!(linked(&["a/b/hub.go"], "ub.go", cx), ["ub.go"]);
}
