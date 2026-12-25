//! The assembled app: the screens wired as the window wires them, on the mock
//! server. It is scroll tested with the dock open, and captured for the dialogs
//! and the motion frames, which span several screens.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use client::mock::{Mock, Scenario};
use composer::Composer;
use dock::{Dock, Mount, Panels};
use git::GitView;
use gpui::{
    AnyView, App, AppContext as _, AssetSource, Context, Entity, IntoElement, ParentElement,
    Render, StyleRefinement, Styled, Window, div, point, px, relative,
};
use panels::{ContextPanel, ProcessesPanel, RunsPanel};
use parity::screen::{Fixture, Screen, Scrolling};
use root::{Options, Root, Slots};
use state::Store;
use state::dock::Section;
use testkit::screen::{Served, framed, serve};
use transcript::TranscriptView;

// `PARITY_DOCK` is `none`, `files` or `cached` to tell what the dock costs.
fn dock_is(what: &str) -> bool {
    std::env::var("PARITY_DOCK").is_ok_and(|v| v == what)
}

/// A view reused while nothing in it has changed.
struct Kept(AnyView);

impl Render for Kept {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut style = StyleRefinement::default();
        style.size.width = Some(relative(1.0).into());
        style.size.height = Some(relative(1.0).into());
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.0.clone().cached(style))
    }
}

#[derive(Default)]
struct Assembled {
    mock: RefCell<Option<Rc<Mock>>>,
    transcript: RefCell<Option<Entity<TranscriptView>>>,
    side: Side,
    /// The server of a capture. A timed run moves its server's clock itself.
    still: RefCell<Served>,
    /// Whether this case has said what it opened with.
    said: Cell<bool>,
}

/// The section views the test reads the offset of.
#[derive(Clone, Default)]
struct Side {
    git: Rc<RefCell<Option<Entity<GitView>>>>,
    processes: Rc<RefCell<Option<Entity<ProcessesPanel>>>>,
    agents: Rc<RefCell<Option<Entity<RunsPanel>>>>,
    dock: Rc<RefCell<Option<Entity<Dock>>>>,
}

/// The git section as the dock draws it. The dock builds its own, which could
/// not be asked how far it is scrolled.
struct GitDock(Entity<GitView>);

impl Render for GitDock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.0))
            .child(self.0.clone())
    }
}

/// The dock section under test, when the scroll is in the dock.
fn section() -> Option<Section> {
    match std::env::var("PARITY_DOCK").ok()?.as_str() {
        "git" => Some(Section::Git),
        "plan" => Some(Section::Plan),
        "agents" => Some(Section::Agents),
        "processes" => Some(Section::Processes),
        _ => None,
    }
}

// The transcript is held here to read its offset, so the assembly is spelled out.
fn assemble(
    store: &Store,
    side: &Side,
    traffic_lights: bool,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<Root>, Entity<TranscriptView>) {
    let transcript = cx.new(|cx| TranscriptView::new(store.clone(), window, cx));
    let composer = cx.new(|cx| Composer::new(store.clone(), window, cx));
    let (context, agents, processes) = (store.clone(), store.clone(), store.clone());
    let context: Mount = Rc::new(move |window, cx| {
        cx.new(|cx| ContextPanel::new(context.clone(), window, cx))
            .into()
    });
    let held = side.agents.clone();
    let agents: Mount = Rc::new(move |window, cx| {
        let view = cx.new(|cx| RunsPanel::new(agents.clone(), window, cx));
        *held.borrow_mut() = Some(view.clone());
        view.into()
    });
    let held = side.processes.clone();
    let processes: Mount = Rc::new(move |window, cx| {
        let view = cx.new(|cx| ProcessesPanel::new(processes.clone(), window, cx));
        *held.borrow_mut() = Some(view.clone());
        view.into()
    });
    let panels = Panels {
        context: Some(context),
        agents: Some(agents),
        processes: Some(processes),
    };
    let dock = cx.new(|cx| Dock::new(panels, window, cx));
    *side.dock.borrow_mut() = Some(dock.clone());
    let dialogs = cx.new(|cx| settings::Dialogs::new(store.clone(), cx));
    let focus = composer.clone();
    let slots = Slots {
        transcript: Some(transcript.clone().into()),
        composer: Some(composer.into()),
        focus_composer: Some(Rc::new(move |window, cx| {
            focus.update(cx, |c, cx| c.focus(window, cx))
        })),
        dock: Some(if section() == Some(Section::Git) {
            let git = cx.new(|cx| GitView::new(window, cx));
            *side.git.borrow_mut() = Some(git.clone());
            cx.new(|_| GitDock(git)).into()
        } else if dock_is("cached") {
            cx.new(|_| Kept(dock.into())).into()
        } else {
            dock.into()
        }),
        overlays: vec![dialogs.into()],
    };
    let options = Options { traffic_lights };
    let root = cx.new(|cx| Root::new(store.clone(), slots, options, window, cx));
    store.init(cx);
    (root, transcript)
}

impl Screen for Assembled {
    fn fixtures(&self) -> Vec<String> {
        // The second holds a filled dock, for scrolls inside it.
        [
            "scroll.transcript*",
            "scroll.assembled*",
            "dialogs.*",
            "motion.*",
        ]
        .map(String::from)
        .into_iter()
        // Any other fixture can be drawn by the whole app for a run.
        .chain(
            std::env::var("PARITY_CLAIM")
                .unwrap_or_default()
                .split(',')
                .filter(|p| !p.is_empty())
                .map(String::from),
        )
        .collect()
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        shell::init(cx).expect("the fonts and theme load");
        app::init(cx);
        theme::set_plan(cx, false);
    }

    fn open(&self, fixture: &Fixture, window: &mut Window, cx: &mut App) -> AnyView {
        let scenario = Scenario::load(&fixture.path).expect("a readable scenario");
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        *self.side.git.borrow_mut() = None;
        *self.side.processes.borrow_mut() = None;
        *self.side.agents.borrow_mut() = None;
        let timed = fixture.group == "scroll";
        // The pictures have no window buttons to leave room for.
        let (root, transcript) = assemble(&store, &self.side, timed, window, cx);
        if !timed {
            // The glow rests in a window that is not the active one. This one is
            // offscreen, so activating it shows and focuses nothing.
            window.activate_window();
            *self.still.borrow_mut() = served;
            return framed(root, cx);
        }
        let side = self.side.clone();
        // The mock's clock follows the real one, as in the app.
        let mock = Rc::new(served.mock.expect("a server"));
        let clock = Rc::downgrade(&mock);
        let held = store.clone();
        cx.spawn(async move |cx| {
            let mut opened = false;
            let mut ticks = 0u64;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let Some(mock) = clock.upgrade() else {
                    break;
                };
                mock.advance(16);
                ticks += 1;
                // The command keeps writing to its log, ten times a second.
                if section() == Some(Section::Processes) && ticks.is_multiple_of(6) {
                    let lines: Vec<String> = (0..3)
                        .map(|i| format!("--- PASS: TestHub/live/{ticks}/{i} (0.00s)"))
                        .collect();
                    mock.emit(
                        "sess_a",
                        serde_json::json!({ "type": "proc_output", "id": "p1",
                            "lines": lines, "bytes": 9000 + ticks * 40, "truncated": false }),
                    );
                }
                // Opening a session closes the dock, so it is opened after.
                if !opened {
                    cx.update(|cx| {
                        if !held.session.read(cx).items.is_empty() {
                            opened = true;
                            let wanted = section().unwrap_or(if dock_is("files") {
                                Section::Files
                            } else {
                                Section::Context
                            });
                            if wanted == Section::Processes {
                                held.show_processes(Some("p1".into()), cx);
                            } else if !dock_is("none") {
                                held.dock.update(cx, |d, cx| {
                                    d.show_section(wanted);
                                    cx.notify();
                                });
                            }
                        }
                    });
                }
                // The diff arrives after the section does, so it is opened until
                // there is something to open.
                if ticks <= 40 && ticks.is_multiple_of(10) {
                    cx.update(|cx| {
                        if let Some(git) = side.git.borrow().as_ref() {
                            git.update(cx, |g, cx| g.expand(false, "hub.go", cx));
                        }
                    });
                }
            }
        })
        .detach();
        *self.mock.borrow_mut() = Some(mock);
        *self.transcript.borrow_mut() = Some(transcript);
        self.said.set(false);
        framed(root, cx)
    }

    fn advance(&self, _: &AnyView, by: Duration, _: &mut Window, cx: &mut App) {
        self.still.borrow_mut().advance(by, cx);
    }

    fn emit(
        &self,
        _: &AnyView,
        session: &str,
        frame: &serde_json::Value,
        _: &mut Window,
        _: &mut App,
    ) {
        self.still.borrow().emit(session, frame);
    }

    fn scrolling(&self, _: &Fixture, window: &Window) -> Option<Scrolling> {
        let size = window.viewport_size();
        // The dock takes 38% of the width, and the bar is at the column's edge.
        let dock = (size.width * 0.38).clamp(px(400.0), px(820.0));
        if let Some(section) = section() {
            let over = point(size.width - dock / 2.0, size.height / 2.0);
            let (top, bottom) = (px(110.0), size.height - px(80.0));
            let bar = match section {
                // The log follows its end, and its own bar is inside its box.
                Section::Processes => {
                    let x = size.width - px(16.0);
                    (
                        point(x, size.height - px(40.0)),
                        point(x, size.height * 0.45),
                    )
                }
                _ => (
                    point(size.width - px(5.0), top),
                    point(size.width - px(5.0), bottom),
                ),
            };
            return Some(Scrolling {
                over,
                bar: Some(bar),
            });
        }
        let over = point((size.width - dock) / 2.0 + px(130.0), size.height / 2.0);
        let x = size.width - dock - px(5.0);
        Some(Scrolling {
            over,
            bar: Some((point(x, size.height - px(150.0)), point(x, px(60.0)))),
        })
    }

    fn scroll_offset(&self, _: &AnyView, cx: &App) -> f32 {
        match section() {
            Some(Section::Git) => {
                let git = self.side.git.borrow();
                return git.as_ref().map_or(0.0, |g| g.read(cx).scroll_offset());
            }
            Some(Section::Processes) => {
                let processes = self.side.processes.borrow();
                return processes
                    .as_ref()
                    .map_or(0.0, |p| p.read(cx).scroll_offset());
            }
            Some(Section::Agents) => {
                let agents = self.side.agents.borrow();
                return agents.as_ref().map_or(0.0, |a| a.read(cx).scroll_offset());
            }
            Some(Section::Plan) => {
                let dock = self.side.dock.borrow();
                return dock.as_ref().map_or(0.0, |d| d.read(cx).scroll_offset(cx));
            }
            _ => {}
        }
        let offset = self
            .transcript
            .borrow()
            .as_ref()
            .map_or(0.0, |t| t.read(cx).scroll_offset());
        if !self.said.replace(true) {
            let store = cx.global::<Store>();
            println!(
                "Opened: {} rows, dock {}, offset {offset:.0}",
                store.session.read(cx).items.len(),
                if store.dock.read(cx).panel {
                    "open"
                } else {
                    "closed"
                }
            );
        }
        offset
    }

    fn stream(&self, _: &AnyView, text: &str, _: &mut Window, _: &mut App) -> bool {
        let Some(mock) = self.mock.borrow().clone() else {
            return false;
        };
        mock.emit(
            "sess_a",
            serde_json::json!({ "type": "delta", "text": text }),
        );
        true
    }
}

fn main() -> anyhow::Result<()> {
    // The scenarios' clock times are written for this zone.
    // SAFETY: no other thread is running yet.
    unsafe { std::env::set_var("TZ", "UTC") };
    parity::main(vec![Box::new(Assembled::default())])
}
