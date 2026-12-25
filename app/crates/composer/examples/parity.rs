//! The composer's fixtures, in the whole window: the frame, the transcript
//! behind the glass, and the composer.

#[path = "parity/typing.rs"]
mod typing;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use client::mock::Scenario;
use composer::Composer;
use gpui::{AnyView, App, AppContext as _, AssetSource, Entity, Window};
use parity::screen::{Fixture, Screen};
use root::Slots;
use testkit::screen::{Served, framed, root, serve};
use transcript::TranscriptView;

#[derive(Default)]
struct Held {
    served: Served,
    composer: Option<Entity<Composer>>,
}

#[derive(Default)]
struct Fixtures {
    held: RefCell<Held>,
}

impl Fixtures {
    fn composer(&self) -> Option<Entity<Composer>> {
        self.held.borrow().composer.clone()
    }
}

impl Screen for Fixtures {
    fn fixtures(&self) -> Vec<String> {
        ["composer.*", "chips.*", "queue.*"]
            .map(String::from)
            .to_vec()
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        shell::init(cx).expect("the fonts and theme load");
        text::init(cx).expect("the text faces load");
    }

    fn open(&self, fixture: &Fixture, window: &mut Window, cx: &mut App) -> AnyView {
        let scenario = Scenario::load(&fixture.path).expect("a readable scenario");
        // A plan fixture starts in its colours: the fade between the two runs on
        // the wall clock, which a capture does not move.
        cx.set_reduce_motion(true);
        theme::set_plan(cx, fixture.mode == "plan");
        cx.set_reduce_motion(scenario.prefs.reduced_motion);
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        let transcript = cx.new(|cx| TranscriptView::new(store.clone(), window, cx));
        let composer = cx.new(|cx| Composer::new(store.clone(), window, cx));
        let focus = composer.clone();
        let slots = Slots {
            transcript: Some(transcript.into()),
            composer: Some(composer.clone().into()),
            focus_composer: Some(Rc::new(move |window, cx| {
                focus.update(cx, |c, cx| c.focus(window, cx))
            })),
            ..Default::default()
        };
        let root = root(&store, slots, window, cx);
        *self.held.borrow_mut() = Held {
            served,
            composer: Some(composer),
        };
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

    fn focus(&self, _: &AnyView, name: &str, window: &mut Window, cx: &mut App) {
        // The edge's fade to the focused colour runs on a clock a still holds.
        cx.set_reduce_motion(true);
        if name == "composer.input"
            && let Some(composer) = &self.held.borrow().composer
        {
            composer.update(cx, |c, cx| c.focus(window, cx));
        }
    }
}

fn main() -> anyhow::Result<()> {
    // The scenarios' clock times are written for this zone.
    // SAFETY: no other thread is running yet.
    unsafe { std::env::set_var("TZ", "UTC") };
    if std::env::args().nth(1).as_deref() == Some("typing") {
        typing::run();
        return Ok(());
    }
    parity::main(vec![Box::new(Fixtures::default())])
}
