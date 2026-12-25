//! The step rows inside the transcript and the window's frame, on the mock server.

use std::{cell::RefCell, sync::Arc, time::Duration};

use client::mock::Scenario;
use gpui::{AnyView, App, AppContext as _, AssetSource, Window};
use parity::screen::{Fixture, Screen};
use root::Slots;
use testkit::screen::{Served, StubComposer, framed, root, serve};

#[derive(Default)]
struct Nav {
    served: RefCell<Served>,
}

impl Screen for Nav {
    fn fixtures(&self) -> Vec<String> {
        vec!["step.*".into()]
    }

    fn only(&self, fixture: &Fixture) -> Vec<String> {
        // A running step is the live line of its turn, not a row of its own.
        if fixture.name.starts_with("step.running") {
            return vec!["transcript.fold:u1".into()];
        }
        vec!["transcript.step:*".into()]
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
        cx.set_reduce_motion(true);
        theme::set_plan(cx, false);
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        let composer: AnyView = cx.new(|_| StubComposer).into();
        let page: AnyView = cx
            .new(|cx| transcript::TranscriptView::new(store.clone(), window, cx))
            .into();
        let slots = Slots {
            composer: Some(composer),
            transcript: Some(page),
            ..Default::default()
        };
        let root = root(&store, slots, window, cx);
        *self.served.borrow_mut() = served;
        framed(root, cx)
    }

    fn advance(&self, _: &AnyView, by: Duration, _: &mut Window, cx: &mut App) {
        self.served.borrow_mut().advance(by, cx);
    }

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
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(Nav::default())])
}
