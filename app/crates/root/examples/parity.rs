//! The frame's screens on the mock server, for captures and the scroll test.
//! The panel is left empty.

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use client::mock::Scenario;
use composer::Composer;
use gpui::{AnyView, App, AppContext as _, AssetSource, Entity, Window, point, px};
use parity::screen::{Fixture, Screen, Scrolling};
use root::{Root, Slots};
use testkit::screen::{Frame, Served, framed, root, serve};
use transcript::TranscriptView;

/// Repeats the longest session list until it has `count` rows.
fn pad_sessions(scenario: &mut Scenario, count: usize) {
    let lists = scenario
        .seed
        .routes
        .iter_mut()
        .filter(|(k, _)| k.starts_with("GET /api/sessions?"));
    let longest = lists
        .filter_map(|(_, r)| r.body.as_mut()?.get_mut("sessions")?.as_array_mut())
        .max_by_key(|a| a.len());
    let Some(sessions) = longest.filter(|a| !a.is_empty()) else {
        return;
    };
    for i in sessions.len()..count {
        let mut next = sessions[i % sessions.len()].clone();
        next["id"] = format!("sess_pad_{i}").into();
        sessions.push(next);
    }
}

#[derive(Default)]
struct Nav {
    served: RefCell<Served>,
}

fn root_of(view: &AnyView, cx: &App) -> Option<Entity<Root>> {
    let frame = view.clone().downcast::<Frame>().ok()?;
    frame.read(cx).0.clone().downcast().ok()
}

impl Screen for Nav {
    fn fixtures(&self) -> Vec<String> {
        [
            "shell.*",
            "sidebar.*",
            "header.*",
            "hero.*",
            "onboarding.*",
            "scroll.sidebar*",
        ]
        .map(String::from)
        .to_vec()
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        shell::init(cx).expect("the fonts and theme load");
    }

    fn open(&self, fixture: &Fixture, window: &mut Window, cx: &mut App) -> AnyView {
        let mut scenario = Scenario::load(&fixture.path).expect("a readable scenario");
        if fixture.name.starts_with("scroll.") {
            pad_sessions(&mut scenario, 500);
        }
        // The Tab keys act on the active window.
        window.activate_window();
        // Stills show fades and endless motion at rest.
        cx.set_reduce_motion(true);
        theme::set_plan(cx, false);
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        let transcript = cx.new(|cx| TranscriptView::new(store.clone(), window, cx));
        let composer = cx.new(|cx| Composer::new(store.clone(), window, cx));
        let focus = composer.clone();
        let slots = Slots {
            transcript: Some(transcript.into()),
            composer: Some(composer.into()),
            focus_composer: Some(Rc::new(move |window, cx| {
                focus.update(cx, |c, cx| c.focus(window, cx))
            })),
            ..Default::default()
        };
        let root = root(&store, slots, window, cx);
        // The reference moves, caught at the start of its drift. Plan mode
        // arrives later and keeps its fade off.
        if fixture.mode != "plan" {
            cx.set_reduce_motion(scenario.prefs.reduced_motion);
            let glow = root.read(cx).glow().clone();
            glow.update(cx, |g, cx| g.hold_at(Duration::ZERO, cx));
        }
        *self.served.borrow_mut() = served;
        framed(root, cx)
    }

    fn advance(&self, _: &AnyView, by: Duration, _: &mut Window, cx: &mut App) {
        self.served.borrow_mut().advance(by, cx);
    }

    /// The one focus asked for is a disabled button, which takes none.
    fn focus(&self, _: &AnyView, _: &str, _: &mut Window, _: &mut App) {}

    fn emit(
        &self,
        _: &AnyView,
        session: &str,
        frame: &serde_json::Value,
        _: &mut Window,
        _: &mut App,
    ) {
        self.served.borrow().emit(session, frame);
    }

    fn scrolling(&self, _: &Fixture, _: &Window) -> Option<Scrolling> {
        Some(Scrolling {
            over: point(px(138.0), px(500.0)),
            bar: Some((point(px(271.0), px(215.0)), point(px(271.0), px(800.0)))),
        })
    }

    fn scroll_offset(&self, view: &AnyView, cx: &App) -> f32 {
        root_of(view, cx).map_or(0.0, |root| {
            let sidebar = root.read(cx).sidebar().read(cx);
            f32::from(sidebar.list_state().scroll_px_offset_for_scrollbar().y)
        })
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(Nav::default())])
}
