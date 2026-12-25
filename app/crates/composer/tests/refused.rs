//! A refused message is given back, and an unsent one is kept over a restart,
//! against the mock harness.

use std::path::PathBuf;
use std::time::Duration;

use client::mock::{Mock, Seed};
use composer::Composer;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div,
};
use serde_json::{Value, json};
use state::Store;

/// Sends are answered after this long, so a test can act in between.
const ANSWER_MS: u64 = 500;

fn seed(refused: &Value) -> Seed {
    let session = |id: &str| {
        json!({"body": {"id": id, "project": "/p", "state": "idle", "mode": "execute",
            "toolset": "full", "last_seq": 1,
            "entries": [{"seq": 1, "kind": "user", "content": "hi"}]}})
    };
    let mut routes = json!({
        "GET /api/state": {"body": {"mode": "router", "agents": [{"id": "g", "name": "G"}],
            "agent": "g", "config": {"agent": "g", "permissions": "ask"}, "projects": ["/p"],
            "models": [{"id": "m"}]}},
        "GET /api/sessions": {"body": {"sessions": [
            {"id": "s1", "project": "/p", "title": "One"},
            {"id": "s2", "project": "/p", "title": "Two"}]}},
        "GET /api/sessions/s1": session("s1"),
        "GET /api/sessions/s2": session("s2"),
        "GET /api/sessions/s1/processes": {"body": {"processes": []}},
        "GET /api/sessions/s2/processes": {"body": {"processes": []}},
        "GET /api/sessions/new": session("new"),
        "GET /api/sessions/new/processes": {"body": {"processes": []}},
        "GET /api/git": {"body": {"repo": false}},
        "GET /api/models": {"body": {"models": [{"id": "m"}]}},
        "GET /api/allowlist": {"body": {"prefixes": []}},
        "GET /api/routines": {"body": {"routines": []}},
        "POST /api/sessions": {"body": {"id": "new", "project": "/p"}, "delay_ms": ANSWER_MS},
    });
    for id in ["s1", "s2", "new"] {
        routes[format!("POST /api/sessions/{id}/message")] = refused.clone();
    }
    serde_json::from_value(json!({ "routes": routes })).expect("a seed")
}

fn refusal() -> Value {
    json!({"status": 409, "body": {"error": "This agent has no model"}, "delay_ms": ANSWER_MS})
}

struct Frame(Entity<Composer>);

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.0.clone())
            .child(ui::overlays(window, cx))
    }
}

struct Run<'a> {
    mock: Mock,
    store: Store,
    composer: Entity<Composer>,
    file: PathBuf,
    cx: &'a mut VisualTestContext,
}

impl<'a> Run<'a> {
    fn new(answer: Value, cx: &'a mut TestAppContext) -> Run<'a> {
        Run::over(None, answer, cx)
    }

    /// An app whose preferences, and drafts beside them, are in a file.
    fn over(prefs: Option<PathBuf>, answer: Value, cx: &'a mut TestAppContext) -> Run<'a> {
        let mock = Mock::new(seed(&answer), ".".into());
        let client = mock.client();
        let store = cx.update(|cx| {
            theme::init(cx).expect("the theme");
            ui::init(cx);
            Store::new(client, prefs, cx)
        });
        let held = store.clone();
        let (frame, cx) = cx
            .add_window_view(move |window, cx| Frame(cx.new(|cx| Composer::new(held, window, cx))));
        let composer = cx.update(|_, cx| frame.read(cx).0.clone());
        cx.update(|_, cx| store.init(cx));
        let file = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        let mut run = Run {
            mock,
            store,
            composer,
            file,
            cx,
        };
        run.pass(100);
        run
    }

    fn pass(&mut self, ms: u64) {
        for _ in 0..ms / 20 + 1 {
            self.cx.run_until_parked();
            self.mock.advance(20);
            self.cx.executor().advance_clock(Duration::from_millis(20));
        }
        self.cx.run_until_parked();
    }

    fn open(&mut self, session: &str) {
        let store = self.store.clone();
        self.cx.update(|_, cx| store.select_session(session, cx));
        self.pass(100);
    }

    fn empty_screen(&mut self) {
        let store = self.store.clone();
        self.cx.update(|_, cx| store.clear_session(cx));
        self.pass(100);
    }

    fn write(&mut self, text: &str) {
        let composer = self.composer.clone();
        let text = text.to_owned();
        self.cx.update(|window, cx| {
            composer.update(cx, |c, cx| {
                c.set_draft(text, window, cx);
                c.focus(window, cx);
            })
        });
        self.cx.run_until_parked();
    }

    /// A message with a quote and a file, sent with Enter.
    fn send(&mut self, text: &str) {
        let (composer, store, file) =
            (self.composer.clone(), self.store.clone(), self.file.clone());
        self.cx.update(|_, cx| {
            store.quotes.update(cx, |q, cx| {
                q.add("a passage", "why");
                cx.notify();
            });
            composer.update(cx, |c, cx| c.attach_paths(vec![file], cx));
        });
        self.write(text);
        self.cx.simulate_keystrokes("enter");
        assert_eq!(self.shown(), ("".into(), 0, 0), "it left the composer");
    }

    /// The text, and how many quotes and files are waiting.
    fn shown(&mut self) -> (String, usize, usize) {
        let (composer, store) = (self.composer.clone(), self.store.clone());
        self.cx.update(|_, cx| {
            let c = composer.read(cx);
            let quotes = store.quotes.read(cx).items.len();
            (c.text(cx).to_string(), quotes, c.attached().len())
        })
    }

    fn session(&mut self) -> String {
        let store = self.store.clone();
        self.cx.update(|_, cx| store.session.read(cx).id.clone())
    }
}

#[gpui::test]
fn an_empty_composer_takes_it_back(cx: &mut TestAppContext) {
    let mut run = Run::new(refusal(), cx);
    run.open("s1");
    run.send("look at @src/lib.rs ");
    run.pass(ANSWER_MS * 2);
    assert_eq!(run.shown(), ("look at @src/lib.rs ".into(), 1, 1));
    // The caret is at the end.
    run.cx.simulate_input("now");
    assert_eq!(run.shown().0, "look at @src/lib.rs now");
}

#[gpui::test]
fn it_goes_ahead_of_what_was_typed_since(cx: &mut TestAppContext) {
    let mut run = Run::new(refusal(), cx);
    run.open("s1");
    run.send("first");
    run.write("second");
    run.pass(ANSWER_MS * 2);
    assert_eq!(run.shown(), ("first\n\nsecond".into(), 1, 1));
}

#[gpui::test]
fn another_session_is_not_written_over(cx: &mut TestAppContext) {
    let mut run = Run::new(refusal(), cx);
    run.open("s1");
    run.send("first");
    run.open("s2");
    run.write("about two");
    run.pass(ANSWER_MS * 2);
    assert_eq!(run.shown(), ("about two".into(), 0, 0));
    run.open("s1");
    assert_eq!(run.shown(), ("first".into(), 1, 1));
    run.open("s2");
    assert_eq!(run.shown().0, "about two");
}

#[gpui::test]
fn the_first_message_stays_with_the_session_it_made(cx: &mut TestAppContext) {
    let mut run = Run::new(refusal(), cx);
    run.empty_screen();
    run.send("build it");
    run.pass(ANSWER_MS * 3);
    assert_eq!(run.session(), "new");
    assert_eq!(run.shown(), ("build it".into(), 1, 1));
}

#[gpui::test]
fn the_first_message_waits_on_the_empty_screen_left_early(cx: &mut TestAppContext) {
    let mut run = Run::new(refusal(), cx);
    run.empty_screen();
    run.send("build it");
    run.open("s2");
    run.write("about two");
    run.pass(ANSWER_MS * 3);
    assert_eq!(run.shown(), ("about two".into(), 0, 0));
    run.empty_screen();
    assert_eq!(run.shown(), ("build it".into(), 1, 1));
}

#[gpui::test]
fn a_session_that_cannot_be_made_gives_it_back(cx: &mut TestAppContext) {
    let mut run = Run::new(refusal(), cx);
    run.empty_screen();
    let route = serde_json::from_value(refusal()).expect("a route");
    run.mock.set_route("POST /api/sessions", route);
    run.send("build it");
    run.pass(ANSWER_MS * 2);
    assert_eq!(run.session(), "");
    assert_eq!(run.shown(), ("build it".into(), 1, 1));
}

#[gpui::test]
fn a_taken_message_stays_gone(cx: &mut TestAppContext) {
    let taken = json!({"status": 202, "body": {"seq": 2, "attachments": []}});
    let mut run = Run::new(taken, cx);
    run.open("s1");
    run.send("first");
    run.pass(ANSWER_MS * 2);
    assert_eq!(run.shown(), ("".into(), 0, 0));
}

#[gpui::test]
fn drafts_are_kept_over_a_restart(cx: &mut TestAppContext) {
    let folder = std::env::temp_dir().join(format!("quecto-drafts-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let prefs = || Some(folder.join("app.json"));
    let file = folder.join("drafts.json");
    {
        let mut run = Run::over(prefs(), refusal(), cx);
        run.open("s1");
        let (composer, attached) = (run.composer.clone(), run.file.clone());
        run.cx
            .update(|_, cx| composer.update(cx, |c, cx| c.attach_paths(vec![attached], cx)));
        run.write("half a thought");
        run.open("s2");
        run.write("another");
        run.pass(1200);
    }
    assert!(file.exists());
    {
        let mut run = Run::over(prefs(), refusal(), cx);
        run.open("s1");
        assert_eq!(run.shown(), ("half a thought".into(), 0, 1));
        run.open("s2");
        assert_eq!(run.shown(), ("another".into(), 0, 0));
        // Quitting writes what the timer has not.
        run.write("another one");
        TestAppContext::update(run.cx, |cx| cx.shutdown());
    }
    let kept = std::fs::read_to_string(&file).expect("the drafts");
    assert!(kept.contains("another one"), "{kept}");
    assert!(kept.contains("half a thought"), "{kept}");
    let _ = std::fs::remove_dir_all(folder);
}
