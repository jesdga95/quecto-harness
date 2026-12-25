//! The three sections inside the window's frame, on the mock server.

use std::cell::RefCell;
use std::rc::Rc;
use std::{sync::Arc, time::Duration};

use client::mock::Scenario;
use gpui::{
    AnyView, App, AppContext as _, AssetSource, Context, Entity, IntoElement, ParentElement,
    Render, Styled, Window, div, point, px,
};
use panels::{ContextPanel, ProcessesPanel, RunsPanel};
use parity::screen::{Fixture, Screen, Scrolling};
use root::Slots;
use state::Store;
use state::dock::Section;
use testkit::screen::{Served, StubComposer, framed, root, serve};

/// How long the log of the scroll test is.
const LINES: usize = 50_000;

/// The dock's place: whichever section is open, mounted when it opens.
struct Dock {
    store: Store,
    shown: Option<(Section, AnyView)>,
    processes: Option<Entity<ProcessesPanel>>,
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = self.store.dock.read(cx).section;
        if self.shown.as_ref().is_none_or(|(s, _)| *s != section) {
            let store = self.store.clone();
            self.processes = None;
            let view: Option<AnyView> = match section {
                Section::Context => Some(cx.new(|cx| ContextPanel::new(store, window, cx)).into()),
                Section::Agents => Some(cx.new(|cx| RunsPanel::new(store, window, cx)).into()),
                Section::Processes => {
                    let panel = cx.new(|cx| ProcessesPanel::new(store, window, cx));
                    self.processes = Some(panel.clone());
                    Some(panel.into())
                }
                _ => None,
            };
            self.shown = view.map(|v| (section, v));
        }
        div()
            .size_full()
            .children(self.shown.as_ref().map(|(_, v)| v.clone()))
    }
}

#[derive(Default)]
struct Held {
    served: Served,
    dock: Option<Entity<Dock>>,
    /// The whole log still to be asked for, for the scroll test.
    whole: bool,
}

#[derive(Default)]
struct Panels {
    held: Rc<RefCell<Held>>,
}

/// Gives the running command a log of [`LINES`] lines, read whole.
fn lengthen(scenario: &mut Scenario) {
    let output: String = (0..LINES)
        .map(|i| {
            format!(
                "--- PASS: TestHub/{i} (0.00s) subscriber {} received every event\n",
                i % 7
            )
        })
        .collect();
    let routes = &mut scenario.seed.routes;
    let list = "GET /api/sessions/sess_a/processes";
    let Some(response) = routes.get_mut(list) else {
        return;
    };
    let Some(proc) = response
        .body
        .as_mut()
        .and_then(|b| b.pointer_mut("/processes/0"))
    else {
        return;
    };
    proc["spill"] = "/tmp/p1.log".into();
    proc["truncated"] = true.into();
    let mut whole = response.clone();
    let proc = whole
        .body
        .as_ref()
        .and_then(|b| b.pointer("/processes/0"))
        .cloned();
    whole.body = Some(serde_json::json!({
        "process": proc, "output": output, "truncated": false,
    }));
    routes.insert(format!("{list}/p1/output"), whole);
}

/// Moves the mock on and asks for whatever the fixture still owes.
fn step(held: &RefCell<Held>, by: Duration, cx: &mut App) {
    let mut held = held.borrow_mut();
    held.served.advance(by, cx);
    let store = cx.global::<Store>().clone();
    let panel = held
        .dock
        .as_ref()
        .and_then(|d| d.read(cx).processes.clone());
    if let Some(panel) = panel
        && held.whole
        && !store.procs.read(cx).procs.is_empty()
    {
        held.whole = false;
        panel.update(cx, |p, cx| p.show_whole("p1".into(), cx));
    }
}

impl Screen for Panels {
    fn fixtures(&self) -> Vec<String> {
        vec![
            "context.*".into(),
            "tasks.*".into(),
            "scroll.process_log.*".into(),
        ]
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
        let long = fixture.name.starts_with("scroll.");
        if long {
            lengthen(&mut scenario);
        }
        // Stills show fades and endless motion at rest.
        cx.set_reduce_motion(true);
        theme::set_plan(cx, false);
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        let composer: AnyView = cx.new(|_| StubComposer).into();
        let dock = cx.new(|_| Dock {
            store: store.clone(),
            shown: None,
            processes: None,
        });
        let slots = Slots {
            composer: Some(composer),
            dock: Some(dock.clone().into()),
            ..Default::default()
        };
        let root = root(&store, slots, window, cx);
        *self.held.borrow_mut() = Held {
            served,
            dock: Some(dock),
            whole: long,
        };
        // A scroll run clicks nothing and moves no clock, so both happen here.
        if long {
            let held = self.held.clone();
            window
                .spawn(cx, async move |cx| {
                    let tick = Duration::from_millis(50);
                    let mut shown = false;
                    while held.borrow().whole {
                        cx.background_executor().timer(tick).await;
                        let moved = cx.update(|_, cx| {
                            let store = cx.global::<Store>().clone();
                            if !shown && store.app.read(cx).ready {
                                shown = true;
                                store.show_processes(Some("p1".into()), cx);
                            }
                            step(&held, tick, cx);
                        });
                        if moved.is_err() {
                            break;
                        }
                    }
                })
                .detach();
        }
        framed(root, cx)
    }

    fn advance(&self, _: &AnyView, by: Duration, _: &mut Window, cx: &mut App) {
        step(&self.held, by, cx);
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

    fn scrolling(&self, _: &Fixture, window: &Window) -> Option<Scrolling> {
        let size = window.viewport_size();
        // The log follows its end, so the thumb starts at the bottom.
        let x = size.width - px(16.0);
        Some(Scrolling {
            over: point(size.width - px(200.0), size.height - px(200.0)),
            bar: Some((
                point(x, size.height - px(40.0)),
                point(x, size.height * 0.45),
            )),
        })
    }

    fn scroll_offset(&self, _: &AnyView, cx: &App) -> f32 {
        let dock = self.held.borrow().dock.clone();
        dock.and_then(|d| d.read(cx).processes.clone())
            .map_or(0.0, |p| p.read(cx).scroll_offset())
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(Panels::default())])
}
