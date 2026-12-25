//! The transcript and the cards on the mock server, for captures and the scroll
//! test, with the composer under it.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use client::mock::Scenario;
use composer::Composer;
use gpui::{AnyView, App, AppContext as _, AssetSource, Entity, Window, point, px};
use parity::screen::{Fixture, Screen, Scrolling};
use root::Slots;
use testkit::screen::{Served, framed, root, serve};
use transcript::TranscriptView;

#[derive(Default)]
struct Held {
    served: Served,
    transcript: Option<Entity<TranscriptView>>,
}

#[derive(Default)]
struct Transcript {
    held: RefCell<Held>,
}

impl Screen for Transcript {
    fn fixtures(&self) -> Vec<String> {
        [
            "transcript.*",
            "footer.*",
            "permission.*",
            "question.*",
            "scroll.transcript*",
        ]
        .map(String::from)
        .to_vec()
    }

    fn only(&self, fixture: &Fixture) -> Vec<String> {
        let parts: &[&str] = match (fixture.group.as_str(), fixture.state.as_str()) {
            ("permission", _) => &["permission.*"],
            ("question", "plan_card" | "plan_revise") => &["plan.*"],
            ("question", _) => &["question.*"],
            _ => &["transcript.scroller"],
        };
        parts.iter().map(|p| (*p).to_owned()).collect()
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
        // Stills are compared with a page whose animations are stopped.
        cx.set_reduce_motion(scenario.prefs.reduced_motion || !fixture.name.starts_with("scroll."));
        theme::set_plan(cx, false);
        let (store, served) = serve(&scenario, &fixture.scheme, &fixture.mode, cx);
        let transcript = cx.new(|cx| TranscriptView::new(store.clone(), window, cx));
        let composer = cx.new(|cx| Composer::new(store.clone(), window, cx));
        let slots = Slots {
            transcript: Some(transcript.clone().into()),
            composer: Some(composer.into()),
            ..Default::default()
        };
        let root = root(&store, slots, window, cx);
        *self.held.borrow_mut() = Held {
            served,
            transcript: Some(transcript),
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

    fn scrolling(&self, _: &Fixture, window: &Window) -> Option<Scrolling> {
        let size = window.viewport_size();
        // The column is beside the sidebar and the bar is at its right edge.
        let over = point(size.width / 2.0 + px(140.0), size.height / 2.0);
        let x = size.width - px(5.0);
        Some(Scrolling {
            over,
            bar: Some((point(x, size.height - px(150.0)), point(x, px(60.0)))),
        })
    }

    fn scroll_offset(&self, _: &AnyView, cx: &App) -> f32 {
        let held = self.held.borrow();
        held.transcript
            .as_ref()
            .map_or(0.0, |t| t.read(cx).scroll_offset())
    }

    fn stream(&self, _: &AnyView, text: &str, _: &mut Window, _: &mut App) -> bool {
        self.held.borrow().served.stream(text)
    }
}

fn main() -> anyhow::Result<()> {
    // The scenarios' clock times are written for this zone.
    // SAFETY: no other thread is running yet.
    unsafe { std::env::set_var("TZ", "UTC") };
    parity::main(vec![Box::new(Transcript::default())])
}
