//! Pointer and scroll behaviour of the sections on the mock server, in a
//! headless window.

use client::mock::{Mock, Scenario};
use gpui::{
    AnyView, AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement, Pixels,
    Point, Render, ScrollDelta, ScrollEvent, Styled, TestAppContext, VisualTestContext, Window,
    div, point, px, size,
};
use serde_json::{Value, json};
use state::Store;

use crate::{ContextPanel, ProcessesPanel};

struct Host(Option<AnyView>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().flex_col().children(self.0.clone())
    }
}

struct Bench<'a> {
    mock: Mock,
    store: Store,
    host: Entity<Host>,
    cx: &'a mut VisualTestContext,
}

impl<'a> Bench<'a> {
    fn open(name: &str, dark: bool, change: fn(&mut Value), cx: &'a mut TestAppContext) -> Self {
        let path = format!(
            "{}/../client/scenarios/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut scenario = Scenario::load(path.as_ref()).expect("a scenario");
        if let Some(body) = scenario
            .seed
            .routes
            .get_mut("GET /api/sessions/sess_a")
            .and_then(|r| r.body.as_mut())
        {
            change(body);
        }
        let (mock, client) = Mock::open(&scenario);
        let store = cx.update(|cx| {
            cx.set_reduce_motion(true);
            theme::init(cx).expect("theme");
            ui::init(cx);
            theme::set_pref(
                cx,
                if dark {
                    theme::SchemePref::Dark
                } else {
                    theme::SchemePref::Light
                },
            );
            let store = Store::new(client, None, cx);
            cx.set_global(store.clone());
            store.init(cx);
            store
        });
        let (host, cx) = cx.add_window_view(|_, _| Host(None));
        let mut bench = Bench {
            mock,
            store,
            host,
            cx,
        };
        bench.settle();
        bench
    }

    fn settle(&mut self) {
        for _ in 0..20 {
            self.mock.advance(50);
            self.cx.run_until_parked();
        }
        self.cx.update(|window, _| window.refresh());
        self.cx.run_until_parked();
    }

    fn mount<V: Render>(
        &mut self,
        width: f32,
        view: impl FnOnce(Store, &mut Window, &mut gpui::App) -> Entity<V>,
    ) -> Entity<V> {
        self.cx.simulate_resize(size(px(width), px(700.0)));
        let store = self.store.clone();
        let host = self.host.clone();
        let view = self.cx.update(|window, cx| {
            let view = view(store, window, cx);
            host.update(cx, |h, cx| {
                h.0 = Some(view.clone().into());
                cx.notify();
            });
            view
        });
        self.settle();
        view
    }

    fn wheel(&mut self, at: Point<Pixels>, dy: f32) {
        self.cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
            ..Default::default()
        });
        self.settle();
    }

    fn print(&mut self, lines: usize) {
        let procs = self.store.procs.clone();
        self.cx.update(|_, cx| {
            procs.update(cx, |p, cx| {
                let proc = &mut p.procs[0];
                proc.tail
                    .extend((0..lines).map(|i| format!("more output {i}")));
                proc.bytes += 20 * lines as i64;
                cx.notify();
            });
        });
        self.settle();
    }
}

/// A second turn, so that the growth chart has two readings.
fn two_turns(body: &mut Value) {
    let entries = body["entries"].as_array_mut().expect("entries");
    entries.push(json!({"seq": 8, "kind": "user", "content": "And the test?",
        "at": "2026-12-24T11:46:00.000Z"}));
    entries.push(json!({"seq": 9, "kind": "assistant", "content": "Added.",
        "at": "2026-12-24T11:46:05.000Z",
        "meta": {"tokens": 400, "ms": 5000, "input_tokens": 9000,
            "window_tokens": 32768, "cached_tokens": 7000}}));
    body["last_seq"] = 9.into();
}

#[gpui::test]
fn the_charts_answer_the_pointer(cx: &mut TestAppContext) {
    let mut bench = Bench::open("parity_context_normal", false, two_turns, cx);
    let panel = bench.mount(460.0, |s, w, cx| cx.new(|cx| ContextPanel::new(s, w, cx)));
    let chart = bench
        .cx
        .debug_bounds("context.growth")
        .expect("two turns draw the growth chart");
    assert!(bench.cx.debug_bounds("context.tip").is_none());
    let mut read = vec![];
    for share in [0.1, 0.9] {
        let at = point(chart.left() + chart.size.width * share, chart.center().y);
        bench.cx.simulate_mouse_move(at, None, Modifiers::default());
        bench.settle();
        read.push(bench.cx.read(|cx| panel.read(cx).hover));
        assert!(bench.cx.debug_bounds("context.tip").is_some());
    }
    assert_ne!(read[0], read[1], "each end reads its own point");

    let ring = bench.cx.debug_bounds("context.gauge").expect("the ring");
    let top = point(
        ring.center().x + ring.size.width * 0.25,
        ring.center().y - ring.size.height * 0.34,
    );
    bench
        .cx
        .simulate_mouse_move(top, None, Modifiers::default());
    bench.settle();
    bench.cx.read(|cx| {
        assert!(panel.read(cx).arc.is_some(), "the arc under the pointer");
        assert_eq!(panel.read(cx).hover, None, "the chart let go");
    });
    assert!(bench.cx.debug_bounds("context.tip").is_none());
}

#[gpui::test]
fn the_log_follows_until_it_is_scrolled_24_px_up(cx: &mut TestAppContext) {
    for (dark, width) in [(false, 460.0), (true, 460.0), (false, 400.0), (true, 360.0)] {
        let mut app = cx.clone();
        let mut bench = Bench::open("parity_scroll_process_log", dark, |_| {}, &mut app);
        bench
            .cx
            .update(|_, cx| bench.store.show_processes(Some("p1".into()), cx));
        bench.settle();
        let panel = bench.mount(width, |s, w, cx| cx.new(|cx| ProcessesPanel::new(s, w, cx)));
        bench.print(200);
        let offset = |b: &Bench| b.cx.read(|cx| panel.read(cx).scroll_offset());
        let end = offset(&bench);
        assert!(end > 1000.0, "a long log rests at its end, not at {end}");
        let over = point(px(width / 2.0), px(600.0));

        bench.wheel(over, 10.0);
        assert!((offset(&bench) - (end - 10.0)).abs() < 1.0);
        bench.print(5);
        let followed = offset(&bench);
        assert!(followed > end + 50.0, "10 px up still follows: {followed}");

        bench.wheel(over, 40.0);
        let held = offset(&bench);
        assert!((held - (followed - 40.0)).abs() < 1.0);
        bench.print(5);
        assert!(
            (offset(&bench) - held).abs() < 1.0,
            "40 px up lets go (dark {dark}, width {width})"
        );
    }
}
