//! The permission, question and plan cards answered by keyboard alone, and
//! what a copy holds, in a headless window that takes no focus from the desktop.
#![cfg(feature = "headless")]

use std::path::Path;
use std::time::Duration;

use client::mock::{Mock, Route, Scenario};
use composer::Composer;
use gpui::prelude::*;
use gpui::{
    Context, Entity, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext,
    Window, div,
};
use serde_json::{Value, json};
use state::Store;
use transcript::TranscriptView;

struct Screen {
    /// Left out where Tab should start at the first card.
    transcript: Option<Entity<TranscriptView>>,
    composer: Entity<Composer>,
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().children(self.transcript.clone()))
            .child(self.composer.clone())
    }
}

struct App<'a> {
    mock: Mock,
    transcript: Option<Entity<TranscriptView>>,
    store: Store,
    cx: &'a mut VisualTestContext,
}

fn open<'a>(cx: &'a mut TestAppContext, scenario: &str) -> App<'a> {
    screen(cx, scenario, false)
}

fn screen<'a>(cx: &'a mut TestAppContext, scenario: &str, rows: bool) -> App<'a> {
    seeded(cx, scenario, rows, |_| {})
}

/// [`screen`] with the mock changed before anything is asked of it.
fn seeded<'a>(
    cx: &'a mut TestAppContext,
    scenario: &str,
    rows: bool,
    seed: impl FnOnce(&Mock),
) -> App<'a> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../client/scenarios")
        .join(format!("{scenario}.json"));
    let scenario = Scenario::load(&path).expect("the scenario loads");
    let (mock, client) = Mock::open(&scenario);
    seed(&mock);
    cx.executor().allow_parking();
    let store = cx.update(|cx| {
        shell::init(cx).expect("the theme loads");
        text::init(cx).expect("the faces load");
        let store = Store::new(client, None, cx);
        cx.set_global(store.clone());
        store
    });
    let held = store.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let transcript = rows.then(|| cx.new(|cx| TranscriptView::new(held.clone(), window, cx)));
        let composer = cx.new(|cx| Composer::new(held.clone(), window, cx));
        held.init(cx);
        Screen {
            transcript,
            composer,
        }
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let transcript = cx.update(|_, cx| view.read(cx).transcript.clone());
    App {
        mock,
        transcript,
        store,
        cx,
    }
}

impl App<'_> {
    fn event(&mut self, key: &str, down: bool, held: bool) {
        let keystroke = Keystroke::parse_with_os(key, gpui::OperatingSystem::Mac).expect("a key");
        if down {
            self.cx.simulate_event(KeyDownEvent {
                keystroke,
                is_held: held,
                prefer_character_input: false,
            });
        } else {
            self.cx.simulate_event(KeyUpEvent { keystroke });
        }
        self.cx.run_until_parked();
    }

    fn press(&mut self, key: &str) {
        self.event(key, true, false);
        self.event(key, false, false);
    }

    /// A key held long enough to repeat, then released.
    fn hold(&mut self, key: &str, repeats: usize) {
        self.event(key, true, false);
        self.wait(400);
        for _ in 0..repeats {
            self.event(key, true, true);
            self.wait(50);
        }
        self.event(key, false, false);
    }

    fn click(&mut self, name: &'static str) {
        let bounds = self.cx.debug_bounds(name).expect(name);
        self.cx
            .simulate_click(bounds.center(), gpui::Modifiers::default());
        self.cx.run_until_parked();
    }

    fn wait(&mut self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
    }

    fn tabs(&mut self, n: usize) {
        for _ in 0..n {
            self.press("tab");
        }
    }

    /// The answers sent so far, as the path's last part and the body.
    fn sent(&self) -> Vec<(String, Value)> {
        self.mock
            .requests()
            .into_iter()
            .filter(|(method, path, _)| {
                method == "POST"
                    && (path.starts_with("/api/permissions/")
                        || path.starts_with("/api/questions/"))
            })
            .map(|(_, path, body)| (path.rsplit('/').next().unwrap_or("").to_owned(), body))
            .collect()
    }

    fn open_cards(&mut self) -> Vec<String> {
        let store = self.store.clone();
        self.cx.update(|_, cx| {
            let session = store.session.read(cx);
            session.open_permissions().map(|p| p.id.clone()).collect()
        })
    }
}

const TWO: &str = "parity_permission_two_cards";

fn once() -> (String, Value) {
    ("perm_1".into(), json!({"decision": "once"}))
}

fn always() -> (String, Value) {
    (
        "perm_1".into(),
        json!({"decision": "always", "prefix": "make"}),
    )
}

/// Tab stops of the first card: Allow once, Allow always, prefix, Deny.
const ALLOW: usize = 1;
const ALWAYS: usize = 2;
const DENY: usize = 4;

#[gpui::test]
fn enter_and_space_on_a_focused_button_do_what_it_says(cx: &mut TestAppContext) {
    for key in ["enter", "space"] {
        for (stop, want) in [(ALLOW, once()), (ALWAYS, always())] {
            let mut app = open(cx, TWO);
            assert_eq!(app.open_cards(), ["perm_1", "perm_2"]);
            app.tabs(stop);
            app.press(key);
            assert_eq!(app.sent(), [want], "{key} on stop {stop}");
        }
        let mut app = open(cx, TWO);
        app.tabs(DENY);
        app.press(key);
        assert!(app.sent().is_empty(), "the first {key} on Deny asks why");
        app.press(key);
        let sent = app.sent();
        assert_eq!(sent.len(), 1, "{key} on Deny");
        assert_eq!(sent[0].1["decision"], "deny");
    }
}

#[gpui::test]
fn a_held_key_sends_one_answer(cx: &mut TestAppContext) {
    for key in ["enter", "space"] {
        for (stop, want) in [(ALLOW, once()), (ALWAYS, always())] {
            let mut app = open(cx, TWO);
            app.tabs(stop);
            app.hold(key, 40);
            assert_eq!(app.sent(), [want], "held {key} on stop {stop}");
        }
    }
    let mut app = open(cx, TWO);
    app.hold("enter", 40);
    assert_eq!(app.sent(), [once()], "held Enter with nothing focused");
    let mut app = open(cx, TWO);
    app.hold("escape", 40);
    assert_eq!(app.sent().len(), 1, "held Escape");
    // A repeat alone answers nothing, however long the card has been there.
    let mut app = open(cx, TWO);
    app.event("enter", true, true);
    app.event("escape", true, true);
    assert!(app.sent().is_empty(), "a repeat that began elsewhere");
    app.press("enter");
    assert_eq!(app.sent(), [once()], "the first press after it");
    // The reason field sends on the press, and is gone before the repeats.
    let mut app = open(cx, TWO);
    app.tabs(DENY);
    app.press("enter");
    app.press("tab");
    app.hold("enter", 40);
    let sent = app.sent();
    assert_eq!(sent.len(), 1, "held Enter in the reason field");
    assert_eq!(sent[0].1["decision"], "deny");
}

#[gpui::test]
fn a_second_press_leaves_the_next_card(cx: &mut TestAppContext) {
    for (stop, key) in [(0, "enter"), (ALLOW, "enter"), (ALLOW, "space")] {
        let mut app = open(cx, TWO);
        app.tabs(stop);
        app.press(key);
        app.wait(150);
        app.press(key);
        app.wait(150);
        app.press("enter");
        app.press("escape");
        assert_eq!(app.sent(), [once()], "{key} twice from stop {stop}");
        assert_eq!(app.open_cards(), ["perm_2"]);
        app.wait(250);
        app.press("enter");
        assert_eq!(app.sent().len(), 2, "the first press after half a second");
    }
    let mut app = open(cx, TWO);
    app.tabs(DENY);
    app.press("enter");
    app.press("enter");
    app.press("enter");
    assert_eq!(app.sent().len(), 1, "Deny, then Enter again");
}

#[gpui::test]
fn a_double_click_answers_one_card(cx: &mut TestAppContext) {
    let mut app = open(cx, TWO);
    app.click("permission.allow:perm_1");
    app.click("permission.allow:perm_2");
    assert_eq!(app.sent(), [once()]);
    app.wait(550);
    app.click("permission.allow:perm_2");
    assert_eq!(app.sent().len(), 2, "a click once the card has been seen");
}

#[gpui::test]
fn tab_walks_a_permission_card_both_ways(cx: &mut TestAppContext) {
    let answer = |app: &mut App| {
        app.press("enter");
        app.sent()
    };
    let mut app = open(cx, TWO);
    app.tabs(DENY);
    app.press("shift-tab");
    app.press("shift-tab");
    assert_eq!(answer(&mut app), [always()]);
    let mut app = open(cx, TWO);
    app.tabs(ALWAYS);
    app.press("shift-tab");
    assert_eq!(answer(&mut app), [once()]);
    // The prefix field takes typing and Enter in it answers nothing.
    let mut app = open(cx, TWO);
    app.tabs(ALWAYS + 1);
    app.press("enter");
    app.press("escape");
    assert!(app.sent().is_empty());
    app.press("shift-tab");
    assert_eq!(answer(&mut app), [always()]);
    // A reason typed by keyboard goes with the refusal.
    let mut app = open(cx, TWO);
    app.tabs(DENY);
    app.press("enter");
    app.press("tab");
    app.cx.simulate_input("not now");
    app.press("enter");
    let want = json!({"decision": "deny", "reason": "not now"});
    assert_eq!(app.sent(), [("perm_1".to_owned(), want)]);
}

fn answered(option: &[i64], text: &str) -> Value {
    let mut body = json!({"options": option});
    body["text"] = json!(text);
    body
}

/// Tabs until Enter sends an answer, in a new window each time, and returns
/// what each stop sent.
fn stops(cx: &mut TestAppContext, scenario: &str, back: bool) -> Vec<Value> {
    (1..=14)
        .filter_map(|n| {
            let mut app = open(cx, scenario);
            for _ in 0..n {
                app.press(if back { "shift-tab" } else { "tab" });
            }
            app.press("enter");
            app.sent().first().map(|s| s.1.clone())
        })
        .collect()
}

#[gpui::test]
fn a_question_is_answered_by_keyboard_alone(cx: &mut TestAppContext) {
    // Its field takes the keyboard as it opens.
    let mut app = open(cx, "parity_question_single");
    app.cx.simulate_input("neither");
    app.press("enter");
    let sent = app.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, answered(&[], "neither"));
    let (first, second) = (answered(&[0], ""), answered(&[1], ""));
    let forward = stops(cx, "parity_question_single", false);
    assert_eq!(forward, [first.clone(), second.clone()]);
    let back = stops(cx, "parity_question_single", true);
    assert_eq!(back, [second, first]);
    for n in [1, 2] {
        let mut app = open(cx, "parity_question_batch");
        for _ in 0..n {
            app.press("shift-tab");
        }
        app.hold("enter", 20);
        app.press("enter");
        assert_eq!(app.sent().len(), 1, "held Enter after {n} Shift+Tabs");
    }
}

#[gpui::test]
fn a_second_press_leaves_the_next_question(cx: &mut TestAppContext) {
    let mut app = open(cx, "parity_question_batch");
    app.press("shift-tab");
    app.press("shift-tab");
    app.press("enter");
    assert_eq!(app.sent().len(), 1);
    app.wait(50);
    app.mock.emit(
        "sess_a",
        json!({"type": "question", "id": "call_q", "ask": "q_2", "index": 1}),
    );
    app.wait(200);
    app.press("enter");
    app.press("enter");
    assert_eq!(app.sent().len(), 1, "two presses on the second question");
    app.wait(350);
    for _ in 0..2 {
        app.press("tab");
        app.press("enter");
    }
    let sent = app.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].0, "q_2");
}

/// Tab stops of the plan card, after the reply's link.
const APPROVE: usize = 2;
const KEEP: usize = 3;

#[gpui::test]
fn a_plan_is_answered_by_keyboard_alone(cx: &mut TestAppContext) {
    let plan = "parity_question_plan_card";
    let approve = [("q_p".to_owned(), answered(&[0], ""))];
    for key in ["enter", "space"] {
        let mut app = screen(cx, plan, true);
        app.tabs(APPROVE);
        app.hold(key, 40);
        app.press(key);
        assert_eq!(app.sent(), approve, "{key} on Approve");
    }
    let mut app = screen(cx, plan, true);
    app.tabs(KEEP);
    app.press("shift-tab");
    app.press("enter");
    assert_eq!(app.sent(), approve, "Shift+Tab from Keep planning");
    let mut app = screen(cx, plan, true);
    app.tabs(KEEP);
    app.press("enter");
    assert!(app.sent().is_empty(), "Keep planning opens its field");
    app.press("enter");
    assert!(app.sent().is_empty(), "an empty field sends nothing");
    app.cx.simulate_input("no tests");
    app.press("enter");
    assert_eq!(app.sent(), [("q_p".to_owned(), answered(&[1], "no tests"))]);
}

/// Two subagents asking through one parent session, in the frames the server
/// sends for them.
#[gpui::test]
fn a_card_arriving_beside_another_waits_its_turn(cx: &mut TestAppContext) {
    let mut app = open(cx, "parity_permission_bash");
    let first = app.open_cards();
    assert_eq!(first.len(), 1);
    let frame = json!({
        "type": "permission", "id": "perm_b", "tool": "bash", "command": "echo from-b",
        "prefix": "echo from-b", "args": "{\"command\":\"echo from-b\"}",
        "description": "", "path": ""
    });
    app.mock.emit("sess_a", frame);
    app.wait(200);
    assert_eq!(app.open_cards(), [first[0].as_str(), "perm_b"]);
    app.press("enter");
    app.press("enter");
    assert_eq!(app.sent().len(), 1);
    assert_eq!(app.sent()[0].0, first[0]);
    assert_eq!(app.open_cards(), ["perm_b"]);
    app.wait(550);
    app.press("escape");
    assert_eq!(app.sent()[1].0, "perm_b");
    assert_eq!(app.sent()[1].1["decision"], "deny");
}

/// What a copy of everything would put on the clipboard, without writing to it.
#[gpui::test]
fn a_copy_holds_text_and_html(cx: &mut TestAppContext) {
    let app = screen(cx, TWO, true);
    let (plain, html) = app.cx.update(|window, cx| {
        text::select_all(window, cx, 0);
        text::selection(window, cx).expect("a selection")
    });
    assert!(plain.starts_with("Two tabs on one session"));
    assert!(plain.ends_with("see the pipelines post."));
    for part in [
        "<p style=\"white-space:pre-wrap\">Two tabs",
        "<code>map[string][]chan Event</code>",
        "<pre><code>// Publish sends",
        "ch &lt;- ev",
        "<strong>slow</strong>",
        "<a href=\"https://go.dev/blog/pipelines\">the pipelines post</a>",
    ] {
        assert!(html.contains(part), "{part}");
    }
}

/// The server's reply to a send carries the message's place, which is what a
/// resend names, so the message offers both actions.
#[gpui::test]
fn a_sent_message_offers_edit_and_resend(cx: &mut TestAppContext) {
    let app = screen(cx, "parity_motion_first_send", true);
    let reply = json!({"state": "preflight", "queued": false, "seq": 8, "attachments": []});
    app.mock.set_route(
        "POST /api/sessions/sess_a/message",
        client::mock::Route {
            status: Some(202),
            body: Some(reply),
            ..Default::default()
        },
    );
    let store = app.store.clone();
    drop(
        app.cx
            .update(|_, cx| store.send("Go.".into(), Vec::new(), cx)),
    );
    app.cx.run_until_parked();
    let drawn = app.cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.debug_bounds_all()
    });
    for name in ["transcript.edit:", "transcript.resend:"] {
        assert!(drawn.iter().any(|(n, _)| n.starts_with(name)), "{name}");
    }
}

#[gpui::test]
fn a_quoted_message_copies_as_a_quote_and_paragraphs(cx: &mut TestAppContext) {
    let app = screen(cx, "parity_motion_first_send", true);
    let store = app.store.clone();
    let quoted = state::quote::Quote {
        text: "a <b> passage".into(),
        note: "my note".into(),
    };
    let message = state::quote::with_quotes(&[quoted], "Fix it");
    drop(app.cx.update(|_, cx| store.send(message, Vec::new(), cx)));
    app.cx.run_until_parked();
    let (plain, html) = app.cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        text::select_all(window, cx, 0);
        text::selection(window, cx).expect("a selection")
    });
    assert_eq!(plain, "a <b> passage\nmy note\n\nFix it");
    let p = "<p style=\"white-space:pre-wrap\">";
    assert_eq!(
        html,
        format!("<blockquote>{p}a &lt;b&gt; passage</p></blockquote>{p}my note</p>{p}Fix it</p>")
    );
}

/// Each tile keeps its size while its file loads, and opens the file under the
/// key the panel lists it by.
#[gpui::test]
fn a_sent_file_keeps_its_tile_and_opens(cx: &mut TestAppContext) {
    let mut app = screen(cx, "parity_attachments_grid", true);
    app.wait(500);
    let bounds = |app: &mut App, name: &'static str| app.cx.debug_bounds(name).expect(name);
    for name in [
        "transcript.tile:shot.png",
        "transcript.tile:notes.txt",
        "transcript.tile:report.pdf",
        "transcript.tile:huge.bin",
    ] {
        assert_eq!(bounds(&mut app, name).size.width, gpui::px(112.0), "{name}");
        assert_eq!(
            bounds(&mut app, name).size.height,
            gpui::px(112.0),
            "{name}"
        );
    }
    app.click("transcript.tile:notes.txt");
    let store = app.store.clone();
    let open = app
        .cx
        .update(|_, cx| store.dock.read(cx).attachment.clone());
    assert!(open.ends_with(":2"), "{open}");
}

/// Sixty turns, each with two pictures of its own.
fn many_pictures(mock: &Mock) {
    let picture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../client/scenarios/media/shot.png");
    let picture = picture.to_string_lossy().into_owned();
    let mut entries = Vec::new();
    for turn in 0..60 {
        let files: Vec<Value> = (turn * 2..turn * 2 + 2)
            .map(|n| {
                let route = Route {
                    file: Some(picture.clone()),
                    content_type: Some("image/png".into()),
                    ..Default::default()
                };
                mock.set_route(&format!("GET /api/files/f_{n}"), route);
                json!({"path": format!("{n}.png"), "kind": "image", "file": format!("f_{n}"), "bytes": 12000})
            })
            .collect();
        let at = "2026-12-24T11:45:01.000Z";
        entries.push(json!({"seq": turn * 2 + 1, "kind": "user", "content": "Look.", "at": at, "attachments": files}));
        entries
            .push(json!({"seq": turn * 2 + 2, "kind": "assistant", "content": "Seen.", "at": at}));
    }
    let body = json!({"id": "sess_a", "project": "/Users/demo/Projects/quecto-harness", "title": "Pictures",
        "state": "idle", "mode": "execute", "last_seq": 120, "entries": entries});
    let route = Route {
        body: Some(body),
        ..Default::default()
    };
    mock.set_route("GET /api/sessions/sess_a", route);
}

impl App<'_> {
    fn view<R>(
        &mut self,
        f: impl FnOnce(&mut TranscriptView, &mut Context<TranscriptView>) -> R,
    ) -> R {
        let view = self.transcript.clone().expect("the rows");
        let out = self.cx.update(|_, cx| view.update(cx, f));
        self.draw();
        out
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
        self.cx.run_until_parked();
    }

    /// The display frames something asked for over the next 40, which have to
    /// have stopped by the end.
    fn frames(&mut self) -> usize {
        let asked: Vec<bool> = (0..40)
            .map(|_| {
                let ran = self.cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.simulate_next_frame(cx)
                });
                self.wait(16);
                ran > 0
            })
            .collect();
        assert!(
            !asked[20..].contains(&true),
            "frames kept running: {asked:?}"
        );
        asked.iter().filter(|a| **a).count()
    }
}

#[gpui::test]
fn a_preview_far_away_is_released_and_comes_back_in_place(cx: &mut TestAppContext) {
    let mut app = seeded(cx, "parity_attachments_grid", true, many_pictures);
    app.draw();
    app.draw();
    let tile = |app: &mut App| app.cx.debug_bounds("transcript.tile:119.png");
    let held =
        |app: &mut App, file: &str| app.view(|v, _| v.held_previews().contains(&file.to_owned()));
    let before = tile(&mut app).expect("the last tile is drawn");
    assert!(held(&mut app, "f_119"));

    let mut at = app.view(|v, _| v.scroll_offset());
    while at > 0.0 {
        at = (at - 300.0).max(0.0);
        app.view(|v, cx| v.scroll_to(at, cx));
    }
    assert!(!held(&mut app, "f_119"), "still held at the other end");
    assert!(held(&mut app, "f_0"));
    let count = app.view(|v, _| v.held_previews().len());
    assert!(count <= 64, "{count} held");

    app.view(|v, cx| v.scroll_to_end(cx));
    app.draw();
    assert!(held(&mut app, "f_119"));
    assert_eq!(tile(&mut app), Some(before));
}

#[gpui::test]
fn a_caret_turns_for_a_moment_and_jumps_under_reduced_motion(cx: &mut TestAppContext) {
    let mut app = screen(cx, "parity_motion_caret_turn", true);
    let fold = app.cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let all = window.debug_bounds_all();
        let found = all
            .into_iter()
            .find(|(n, _)| n.starts_with("transcript.fold:"));
        found.expect("a fold").1.center()
    });
    for reduced in [false, true] {
        app.cx.update(|_, cx| cx.set_reduce_motion(reduced));
        app.cx
            .simulate_mouse_move(fold, None, gpui::Modifiers::default());
        app.wait(500);
        app.frames();
        app.cx.simulate_click(fold, gpui::Modifiers::default());
        app.cx.run_until_parked();
        let ran = app.frames();
        if reduced {
            assert_eq!(ran, 0, "nothing to animate");
        } else {
            assert!((3..=12).contains(&ran), "{ran} frames for 120 ms");
        }
    }
}
