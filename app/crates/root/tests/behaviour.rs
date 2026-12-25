//! What a still picture cannot show: a dragged project, the drawer, keys after
//! focus is gone, the first message's move and the connection notice.

mod common;

use std::time::{Duration, Instant};

use client::mock::{Mock, Seed};
use gpui::{AppContext, Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px, size};
use root::Slots;
use serde_json::json;
use state::notices::ToastKind;

use common::{App, seed, serve_at};
use testkit::server::free_address;

fn moving_seed() -> Seed {
    let mut seed = seed();
    let extra: Seed = serde_json::from_value(json!({"routes": {
        "PUT /api/projects": {"body": {"projects": ["/q", "/p"]}},
        "POST /api/sessions": {"body": {"id": "n", "project": "/p"}},
        "POST /api/sessions/n/messages": {"body": {"queued": false}},
        "GET /api/sessions/n/processes": {"body": {"processes": []}}
    }}))
    .expect("a seed");
    seed.routes.extend(extra.routes);
    seed
}

fn mocked<'a>(cx: &'a mut TestAppContext) -> App<'a> {
    let mock = Mock::new(moving_seed(), ".".into());
    let client = mock.client();
    App::start(cx, client, Some(mock))
}

trait Pointer {
    fn middle(&mut self, name: &'static str) -> Point<Pixels>;
    fn press(&mut self, at: Point<Pixels>);
    fn carry(&mut self, to: Point<Pixels>);
    fn release(&mut self, at: Point<Pixels>);
    fn key(&mut self, keys: &str);
    fn order(&mut self) -> Vec<String>;
    fn reorders(&self) -> usize;
}

impl Pointer for App<'_> {
    fn middle(&mut self, name: &'static str) -> Point<Pixels> {
        self.cx.debug_bounds(name).expect(name).center()
    }

    fn press(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.cx
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        self.settle();
    }

    /// Twice, since the first move past the threshold only starts the drag.
    fn carry(&mut self, to: Point<Pixels>) {
        for step in [point(to.x, to.y + px(12.0)), to] {
            self.cx
                .simulate_mouse_move(step, MouseButton::Left, Modifiers::none());
            self.settle();
        }
    }

    fn release(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.settle();
    }

    fn key(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn order(&mut self) -> Vec<String> {
        self.store.app.read_with(self.cx, |a, _| {
            a.projects.iter().map(|p| p.path.clone()).collect()
        })
    }

    fn reorders(&self) -> usize {
        let mock = self.mock.as_ref().expect("a mock");
        mock.requests()
            .iter()
            .filter(|(m, path, _)| m == "PUT" && path == "/api/projects")
            .count()
    }
}

#[gpui::test]
fn a_dragged_project_lands_where_the_line_shows(cx: &mut TestAppContext) {
    let mut app = mocked(cx);
    let (p, q) = (
        app.middle("sidebar.project:/p"),
        app.middle("sidebar.project:/q"),
    );
    let above_p = point(p.x, p.y - px(6.0));

    // Escape gives the drag up.
    app.press(q);
    app.carry(above_p);
    assert!(app.has("sidebar.drop_line"));
    app.key("escape");
    assert!(!app.has("sidebar.drop_line"), "Escape takes the line away");
    app.release(above_p);
    assert_eq!(
        (app.order(), app.reorders()),
        (vec!["/p".into(), "/q".into()], 0)
    );

    // Outside the list there is no place to drop.
    app.press(q);
    app.carry(above_p);
    let outside = point(px(800.0), px(400.0));
    app.carry(outside);
    assert!(!app.has("sidebar.drop_line"), "no line outside the list");
    app.release(outside);
    assert_eq!(app.reorders(), 0);
    assert!(!app.has("sidebar.drop_line"));

    app.press(q);
    app.carry(above_p);
    app.release(above_p);
    assert_eq!(app.order(), ["/q", "/p"]);
    assert_eq!(app.reorders(), 1);
    assert!(!app.has("sidebar.drop_line"));
}

#[gpui::test]
fn the_drawer_opens_over_a_narrow_window(cx: &mut TestAppContext) {
    let mut app = mocked(cx);
    app.cx.simulate_resize(size(px(700.0), px(860.0)));
    app.settle();
    assert!(!app.has("sidebar.root"));
    let beside = point(px(600.0), px(400.0));

    app.click("sidebar.open");
    assert!(app.has("sidebar.root"));
    app.cx.simulate_click(beside, Modifiers::none());
    app.settle();
    assert!(!app.has("sidebar.root"), "a press beside it closes it");

    app.click("sidebar.open");
    app.key("escape");
    assert!(!app.has("sidebar.root"), "Escape closes it");

    app.click("sidebar.open");
    app.click("sidebar.collapse");
    assert!(!app.has("sidebar.root"));

    app.click("sidebar.open");
    app.click("sidebar.session:s2");
    assert!(!app.has("sidebar.root"), "picking a session closes it");

    // Search starts over each time the drawer comes out.
    app.key("cmd-k");
    assert!(app.has("sidebar.search_field"), "the keys still answer");
    app.cx.simulate_input("two");
    app.key("escape");
    assert!(!app.has("sidebar.root"));
    app.click("sidebar.open");
    assert!(!app.has("sidebar.search_field"), "the search was put away");

    app.cx.simulate_resize(size(px(1280.0), px(860.0)));
    app.settle();
    assert!(app.has("sidebar.root"), "wide, it is part of the page");
    app.cx.simulate_resize(size(px(700.0), px(860.0)));
    app.settle();
    assert!(!app.has("sidebar.root"), "narrow again, the drawer is shut");
}

#[gpui::test]
fn keys_answer_after_what_had_focus_is_gone(cx: &mut TestAppContext) {
    let mut app = mocked(cx);
    app.key("cmd-k");
    assert!(app.has("sidebar.search_field"));
    app.click("sidebar.collapse");
    assert!(!app.has("sidebar.root"));
    app.key("cmd-k");
    assert!(
        app.has("sidebar.search_field"),
        "Search brings the sidebar back"
    );
    app.click("sidebar.collapse");
    app.key("cmd-r");
    assert!(
        app.store.app.read_with(app.cx, |a, _| a.routines_open),
        "Routines answers with the sidebar hidden"
    );
}

/// Where the composer is drawn, at times after the first message goes.
fn first_send(cx: &mut TestAppContext, motion: bool) -> Vec<f32> {
    let mock = Mock::new(moving_seed(), ".".into());
    let client = mock.client();
    let mut app = App::start_with(cx, client, Some(mock), motion, |store, window, cx| {
        let composer = cx.new(|cx| composer::Composer::new(store.clone(), window, cx));
        Slots {
            composer: Some(composer.into()),
            ..Default::default()
        }
    });
    app.cx.update(|_, cx| app.store.new_session(cx));
    app.settle();
    // The entrance runs on the real clock.
    std::thread::sleep(Duration::from_millis(900));
    app.cx.update(|window, _| window.refresh());
    app.settle();
    let top = |app: &mut App| {
        app.cx.update(|window, _| window.refresh());
        app.cx.run_until_parked();
        f32::from(
            app.cx
                .debug_bounds("composer.root")
                .expect("a composer")
                .top(),
        )
    };
    let mut seen = vec![top(&mut app)];
    app.cx
        .update(|_, cx| drop(app.store.send("hello".into(), Vec::new(), cx)));
    app.cx.run_until_parked();
    seen.push(top(&mut app));
    for _ in 0..12 {
        app.cx.executor().advance_clock(Duration::from_millis(100));
        seen.push(top(&mut app));
    }
    seen
}

#[gpui::test]
fn the_composer_drops_into_place(cx: &mut TestAppContext) {
    let seen = first_send(cx, true);
    let (from, to) = (seen[0], *seen.last().expect("frames"));
    println!("{seen:?}");
    assert!(to - from > 100.0, "it moves down the page");
    assert!(
        (seen[1] - from).abs() < 2.0,
        "it starts where it was: {seen:?}"
    );
    assert!(seen[2] > from && seen[2] < to, "and travels: {seen:?}");
    assert!(
        seen.iter().any(|y| *y > to),
        "with a small overshoot: {seen:?}"
    );
}

#[gpui::test]
fn reduced_motion_moves_it_at_once(cx: &mut TestAppContext) {
    let seen = first_send(cx, false);
    assert!(seen[1] - seen[0] > 100.0, "{seen:?}");
    assert!(
        seen[1..].iter().all(|y| (*y - seen[1]).abs() < 1.0),
        "{seen:?}"
    );
}

#[gpui::test]
fn a_lost_server_is_noticed_and_found_again(cx: &mut TestAppContext) {
    let Ok(bin) = std::env::var("QUECTO_GO_BIN") else {
        return;
    };
    cx.executor().allow_parking();
    let base = std::env::temp_dir().join(format!("quecto-h-lost-{}", std::process::id()));
    let (home, project) = (base.join("home"), base.join("project"));
    for dir in [&home, &project] {
        std::fs::create_dir_all(dir).expect("a folder");
    }
    let project = project.canonicalize().expect("a path");
    let project = project.to_str().expect("utf-8").to_owned();
    let config = json!({
        "agents": [{"id": "a", "name": "A", "url": "http://127.0.0.1:9", "protocol": "chat", "model": "m"}],
        "agent": "a",
        "projects": [project],
    });
    std::fs::write(home.join("config.json"), config.to_string()).expect("a configuration");
    let address = free_address();
    let (server, client) = serve_at(&bin, &home, &address);
    let session = futures::executor::block_on(client.create_session(&project)).expect("a session");
    let mut app = App::start(cx, client, None);
    app.wait_for("app.root");
    app.cx
        .update(|_, cx| app.store.select_session(&session.id, cx));
    app.settle();

    let lost = |app: &mut App| {
        app.store.toasts.read_with(app.cx, |t, _| {
            t.items.iter().any(|t| t.kind == ToastKind::Connection)
        })
    };
    let wait = |app: &mut App, want: bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while lost(app) != want {
            assert!(Instant::now() < end, "the notice stayed {}", !want);
            app.settle();
        }
    };
    assert!(!lost(&mut app));
    drop(server);
    wait(&mut app, true);
    // Started again as it was, with the window left open.
    let (server, _) = serve_at(&bin, &home, &address);
    wait(&mut app, false);
    assert!(app.store.app.read_with(app.cx, |a, _| a.connected));
    drop(server);
    let _ = std::fs::remove_dir_all(base);
}

#[gpui::test]
fn a_project_held_at_an_edge_scrolls_the_list(cx: &mut TestAppContext) {
    let mut seed = moving_seed();
    let many: Vec<_> = (0..10)
        .map(|i| json!({"id": format!("m{i}"), "project": "/p", "title": format!("S{i}")}))
        .collect();
    let route = json!({"body": {"sessions": many}});
    seed.routes.insert(
        "GET /api/sessions?project=/p".into(),
        serde_json::from_value(route).expect("a route"),
    );
    let mock = Mock::new(seed, ".".into());
    let client = mock.client();
    let mut app = App::start(cx, client, Some(mock));
    app.cx.simulate_resize(size(px(1280.0), px(480.0)));
    app.settle();
    let list = app.cx.debug_bounds("sidebar.list").expect("a list");
    let head = app.middle("sidebar.project:/p");
    let below = point(head.x, list.bottom() - px(3.0));
    let above = point(head.x, list.top() + px(3.0));
    let shows = |app: &mut App, name: &'static str| {
        app.cx
            .debug_bounds(name)
            .is_some_and(|b| list.contains(&b.center()))
    };
    let wait = |app: &mut App| {
        for _ in 0..10 {
            app.settle();
        }
    };
    assert!(!shows(&mut app, "sidebar.project:/q"), "below the list");

    // The pointer rests by the bottom edge while the list comes to it.
    app.press(head);
    app.carry(below);
    wait(&mut app);
    assert!(shows(&mut app, "sidebar.project:/q"));
    assert!(app.has("sidebar.drop_line"), "the line follows the rows");

    app.carry(above);
    wait(&mut app);
    assert!(shows(&mut app, "sidebar.project:/p"), "and back up");

    // Away from the edges it holds still.
    app.carry(below);
    app.carry(list.center());
    let rest = app.cx.debug_bounds("sidebar.session:m3");
    wait(&mut app);
    assert_eq!(app.cx.debug_bounds("sidebar.session:m3"), rest);

    app.carry(below);
    wait(&mut app);
    app.release(below);
    assert_eq!(app.order(), ["/q", "/p"]);
    assert_eq!(app.reorders(), 1);
}

#[gpui::test]
fn typing_goes_on_in_the_composer_after_the_first_message(cx: &mut TestAppContext) {
    let mock = Mock::new(moving_seed(), ".".into());
    let client = mock.client();
    let mut made = None;
    let mut app = App::start_with(cx, client, Some(mock), false, |store, window, cx| {
        let composer = cx.new(|cx| composer::Composer::new(store.clone(), window, cx));
        made = Some(composer.clone());
        Slots {
            composer: Some(composer.into()),
            ..Default::default()
        }
    });
    let composer = made.expect("a composer");
    app.cx.update(|_, cx| app.store.new_session(cx));
    app.settle();
    app.cx
        .update(|window, cx| composer.update(cx, |c, cx| c.focus(window, cx)));
    app.settle();
    app.cx
        .update(|_, cx| drop(app.store.send("hello".into(), Vec::new(), cx)));
    app.settle();
    app.cx.simulate_input("more");
    let typed = composer.read_with(app.cx, |c, cx| c.text(cx));
    assert_eq!(typed, "more");
}

#[gpui::test]
fn the_page_fades_in_over_the_loading_screen_once(cx: &mut TestAppContext) {
    let mock = Mock::new(seed(), ".".into());
    let client = mock.client();
    let mut app = App::start_with(cx, client, Some(mock), true, |_, _, _| Slots::default());
    app.wait_for("app.root");
    assert!(app.has("app.loading"), "nothing under the page fading in");
    for _ in 0..3 {
        app.settle();
    }
    assert!(!app.has("app.loading"), "the loading screen stayed");
    assert!(app.has("app.root"));
}

#[gpui::test]
fn the_page_is_there_at_once_under_reduced_motion(cx: &mut TestAppContext) {
    let mut app = mocked(cx);
    app.wait_for("app.root");
    assert!(!app.has("app.loading"));
}
