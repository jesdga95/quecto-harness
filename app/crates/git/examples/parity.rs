//! The git section inside the window's frame, on the mock server.

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use client::mock::Scenario;
use gpui::{AnyView, App, AppContext as _, AssetSource, Entity, Window, point, px};
use parity::screen::{Fixture, Screen, Scrolling};
use root::Slots;
use state::Store;
use testkit::screen::{Served, StubComposer, framed, root, serve};

/// The diff of the scroll test, as ten thousand lines.
fn enlarge(scenario: &mut Scenario) {
    let body = scenario
        .seed
        .routes
        .get_mut("GET /api/git")
        .and_then(|r| r.body.as_mut())
        .expect("a git route");
    let lines = &mut body["status"]["unstaged"][0]["hunks"][0]["lines"];
    let held = lines.as_array().expect("lines").clone();
    *lines = held
        .iter()
        .cycle()
        .take(10_000)
        .cloned()
        .collect::<Vec<_>>()
        .into();
}

#[derive(Default)]
struct Held {
    served: Served,
    view: Option<Entity<git::GitView>>,
}

#[derive(Default)]
struct Nav {
    held: Rc<RefCell<Held>>,
}

impl Screen for Nav {
    fn fixtures(&self) -> Vec<String> {
        vec!["git.*".into(), "scroll.git_diff*".into()]
    }

    fn scrolling(&self, _: &Fixture, _: &Window) -> Option<Scrolling> {
        Some(Scrolling {
            over: point(px(1040.0), px(450.0)),
            bar: Some((point(px(1275.0), px(108.0)), point(px(1275.0), px(780.0)))),
        })
    }

    fn scroll_offset(&self, _: &AnyView, cx: &App) -> f32 {
        let view = self.held.borrow().view.clone();
        view.map_or(0.0, |v| v.read(cx).scroll_offset())
    }

    fn only(&self, _: &Fixture) -> Vec<String> {
        vec!["dock.root".into()]
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        shell::init(cx).expect("the fonts and theme load");
    }

    fn open(&self, fixture: &Fixture, window: &mut Window, cx: &mut App) -> AnyView {
        let mut scenario = Scenario::load(&fixture.path).expect("a readable scenario");
        if fixture.state == "git_diff" {
            enlarge(&mut scenario);
        }
        // Stills show fades and endless motion at rest.
        cx.set_reduce_motion(true);
        theme::set_plan(cx, false);
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        let composer: AnyView = cx.new(|_| StubComposer).into();
        let git = cx.new(|cx| git::GitView::new(window, cx));
        let timed = std::env::args().nth(1).as_deref() == Some("scroll");
        // The speed test runs no actions, so the section and diff are opened here.
        if timed {
            git.update(cx, |g, cx| g.expand(false, "hub.go", cx));
        }
        let dock: AnyView = git.clone().into();
        let slots = Slots {
            composer: Some(composer),
            dock: Some(dock),
            ..Default::default()
        };
        let root = root(&store, slots, window, cx);
        *self.held.borrow_mut() = Held {
            served,
            view: Some(git),
        };
        // Nor does it move the mock server's time, which holds back every reply.
        if timed {
            let held = self.held.clone();
            cx.spawn(async move |cx| {
                for _ in 0..50 {
                    let tick = Duration::from_millis(10);
                    cx.background_executor().timer(tick).await;
                    cx.update(|cx| {
                        let hundred = Duration::from_millis(100);
                        held.borrow_mut().served.advance(hundred, cx);
                        let store = cx.global::<Store>().clone();
                        store.show_section(state::dock::Section::Git, cx);
                    });
                }
            })
            .detach();
        }
        framed(root, cx)
    }

    fn advance(&self, _: &AnyView, by: Duration, _: &mut Window, cx: &mut App) {
        self.held.borrow_mut().served.advance(by, cx);
    }

    fn emit(
        &self,
        _: &AnyView,
        session: &str,
        frame: &serde_json::Value,
        _: &mut Window,
        _: &mut App,
    ) {
        self.held.borrow().served.emit(session, frame);
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(Nav::default())])
}
