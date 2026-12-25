//! The dock inside the window's frame, on the mock server.

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use client::mock::Scenario;
use dock::{Dock, Mount, Panels};
use gpui::{
    AnyView, App, AppContext as _, AssetSource, Context, Entity, IntoElement, ParentElement as _,
    Render, Styled, Window, point, px,
};
use panels::{ContextPanel, ProcessesPanel, RunsPanel};
use parity::screen::{Fixture, Screen, Scrolling};
use root::{Root, Slots};
use state::Store;
use state::dock::Section;
use testkit::screen::{Served, StubComposer, root, serve};
use transcript::TranscriptView;

struct Frame {
    root: Entity<Root>,
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        gpui::div()
            .relative()
            .size_full()
            .child(shell::frame(self.root.clone(), window, cx))
            .child(ui::overlays(window, cx))
    }
}

type Processes = Rc<RefCell<Option<Entity<ProcessesPanel>>>>;

#[derive(Default)]
struct Held {
    served: Served,
    dock: Option<Entity<Dock>>,
    processes: Processes,
}

#[derive(Default)]
struct Docked {
    held: RefCell<Held>,
}

fn panels(store: &Store, processes: &Processes) -> Panels {
    let context: Mount = {
        let store = store.clone();
        Rc::new(move |window, cx| {
            cx.new(|cx| ContextPanel::new(store.clone(), window, cx))
                .into()
        })
    };
    let agents: Mount = {
        let store = store.clone();
        Rc::new(move |window, cx| {
            cx.new(|cx| RunsPanel::new(store.clone(), window, cx))
                .into()
        })
    };
    let listed: Mount = {
        let (store, held) = (store.clone(), processes.clone());
        Rc::new(move |window, cx| {
            let view = cx.new(|cx| ProcessesPanel::new(store.clone(), window, cx));
            *held.borrow_mut() = Some(view.clone());
            view.into()
        })
    };
    Panels {
        context: Some(context),
        agents: Some(agents),
        processes: Some(listed),
    }
}

impl Screen for Docked {
    fn fixtures(&self) -> Vec<String> {
        ["files.*", "attachments.*", "plan.*", "scroll.file*"]
            .map(String::from)
            .to_vec()
    }

    fn scrolling(&self, _: &Fixture, _: &Window) -> Option<Scrolling> {
        Some(Scrolling {
            over: point(px(1040.0), px(450.0)),
            // The file starts at its top, so the thumb does too.
            bar: Some((point(px(1275.0), px(150.0)), point(px(1275.0), px(800.0)))),
        })
    }

    fn scroll_offset(&self, _: &AnyView, cx: &App) -> f32 {
        let held = self.held.borrow();
        if let Some(processes) = held.processes.borrow().as_ref() {
            return processes.read(cx).scroll_offset();
        }
        held.dock
            .as_ref()
            .map_or(0.0, |d| d.read(cx).scroll_offset(cx))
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
        let scenario = Scenario::load(&fixture.path).expect("a readable scenario");
        cx.set_reduce_motion(scenario.prefs.reduced_motion);
        theme::set_plan(cx, false);
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        let processes = Processes::default();
        let composer: AnyView = cx.new(|_| StubComposer).into();
        let transcript = cx.new(|cx| TranscriptView::new(store.clone(), window, cx));
        let dock = cx.new(|cx| Dock::new(panels(&store, &processes), window, cx));
        let slots = Slots {
            transcript: Some(transcript.into()),
            composer: Some(composer),
            dock: Some(dock.clone().into()),
            ..Default::default()
        };
        let root = root(&store, slots, window, cx);
        *self.held.borrow_mut() = Held {
            served,
            dock: Some(dock),
            processes,
        };
        // A scroll run clicks nothing and moves no clock, so both happen here.
        if fixture.name.starts_with("scroll.") {
            let mock = self.held.borrow().served.mock.clone();
            window
                .spawn(cx, async move |cx| {
                    let tick = Duration::from_millis(50);
                    let mut opened = false;
                    for _ in 0..20 {
                        cx.background_executor().timer(tick).await;
                        let moved = cx.update(|_, cx| {
                            if let Some(mock) = &mock {
                                mock.advance(tick.as_millis() as u64);
                            }
                            let store = cx.global::<Store>().clone();
                            if !opened && store.app.read(cx).ready {
                                opened = true;
                                store.toggle_section(Section::Files, cx);
                                store.open_file("hub.go", 0, cx);
                            }
                        });
                        if moved.is_err() {
                            break;
                        }
                    }
                })
                .detach();
        }
        cx.new(|_| Frame { root }).into()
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

/// Captures the fixtures of another list, for a look at a width that has none
/// of its own: `parity looks <list> <output dir>`.
#[cfg(feature = "capture")]
fn looks(list: &str, out: &str) -> anyhow::Result<()> {
    let scenarios = concat!(env!("CARGO_MANIFEST_DIR"), "/../client/scenarios");
    let list: serde_json::Value = serde_json::from_slice(&std::fs::read(list)?)?;
    let one = std::env::var("DOCK_LOOK").ok();
    for f in list.as_array().into_iter().flatten() {
        let text = |key: &str| f[key].as_str().unwrap_or_default().to_string();
        if one.as_ref().is_some_and(|one| *one != text("name")) {
            continue;
        }
        if one.is_none() {
            // A renderer used for one fixture does not settle for the next.
            std::process::Command::new(std::env::current_exe()?)
                .args(std::env::args().skip(1))
                .env("DOCK_LOOK", text("name"))
                .status()?;
            continue;
        }
        let path = std::path::PathBuf::from(scenarios).join(text("scenario") + ".json");
        let mut scenario: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        if let (Some(base), Some(set)) = (scenario.as_object_mut(), f["set"].as_object()) {
            base.extend(set.clone());
        }
        let fixture = Fixture {
            name: text("name"),
            group: text("group"),
            state: text("state"),
            width: f["width"].as_f64().unwrap_or(800.0) as f32,
            height: f["height"].as_f64().unwrap_or(860.0) as f32,
            scheme: text("scheme"),
            mode: text("mode"),
            animation_ms: None,
            path,
            scenario,
        };
        parity::capture::take(&Docked::default(), &fixture, out.as_ref())?;
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    #[cfg(feature = "capture")]
    if let [verb, list, out] = std::env::args().skip(1).collect::<Vec<_>>().as_slice()
        && verb == "looks"
    {
        return looks(list, out);
    }
    parity::main(vec![Box::new(Docked::default())])
}
