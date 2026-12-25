//! Types into a 5,000-word draft in a real window while a reply streams, one
//! key and one delta per displayed frame, and prints the frame times.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::frame_timing::{self, FrameTiming};
use gpui::{
    AnyWindowHandle, AppContext as _, AsyncApp, Bounds, Context, Entity, Keystroke, Window,
    WindowBounds, WindowOptions, px, size,
};
use parity::screen::{Fixture, Screen};
use state::Store;

use testkit::screen::Frame;

use crate::Fixtures;

const KEYS: usize = 600;
const WORDS: usize = 5000;

struct Run {
    step: usize,
    frames: Vec<FrameTiming>,
}

fn fixture() -> Fixture {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../parity");
    let list: serde_json::Value = serde_json::from_slice(
        &std::fs::read(format!("{root}/fixtures.json")).expect("the fixtures"),
    )
    .expect("fixtures.json");
    let entry = list["fixtures"]
        .as_array()
        .or_else(|| list.as_array())
        .into_iter()
        .flatten()
        .find(|f| f["name"] == "queue.three.L.light")
        .expect("the queue fixture");
    let scenario = entry["scenario"].as_str().expect("a scenario");
    Fixture {
        name: "typing".into(),
        width: 1280.0,
        height: 860.0,
        scheme: "light".into(),
        mode: "execute".into(),
        path: format!("{root}/../app/crates/client/scenarios/{scenario}.json").into(),
        ..Default::default()
    }
}

fn tick(
    run: Rc<RefCell<Run>>,
    screen: Rc<Fixtures>,
    store: Store,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let step = {
        let mut r = run.borrow_mut();
        r.frames.extend(frame_timing::take());
        r.step += 1;
        r.step - 1
    };
    if step >= KEYS {
        return;
    }
    let key = if step % 6 == 5 { "space" } else { "e" };
    window.dispatch_keystroke(Keystroke::parse(key).expect("a key"), cx);
    let session = store.session.read(cx).id.clone();
    let delta = serde_json::json!({ "type": "delta", "text": "and the next word " });
    screen.held.borrow().served.emit(&session, &delta);
    window.refresh();
    window.on_next_frame(move |window, cx| tick(run, screen, store, window, cx));
}

async fn sleep(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let at = ((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1);
    sorted.get(at).copied().unwrap_or(f64::NAN)
}

async fn measure(screen: Rc<Fixtures>, cx: &mut AsyncApp) -> anyhow::Result<()> {
    let built: Rc<RefCell<Option<Entity<composer::Composer>>>> = Rc::default();
    let (s, b) = (screen.clone(), built.clone());
    let window: AnyWindowHandle = cx
        .update(|cx| {
            let bounds = Bounds::centered(None, size(px(1280.0), px(860.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: true,
                show: true,
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                let view = s.open(&fixture(), window, cx);
                *b.borrow_mut() = s.composer();
                let held = view.downcast::<Frame>().expect("the frame");
                cx.new(|_| Root(held))
            })
        })
        .await?
        .into();
    cx.update(|cx| cx.activate(true));
    let composer = built.borrow().clone().expect("a composer");
    // The mock server's clock moves so the session loads.
    for _ in 0..20 {
        sleep(cx, 100).await;
        let tick = Duration::from_millis(500);
        cx.update(|cx| screen.held.borrow_mut().served.advance(tick, cx));
    }
    window.update(cx, |_, window, cx| {
        let draft = "lorem ".repeat(WORDS);
        composer.update(cx, |c, cx| {
            c.set_draft(draft, window, cx);
            c.focus(window, cx);
        });
    })?;
    sleep(cx, 1500).await;
    let store = cx.update(|cx| cx.global::<Store>().clone());
    let run = Rc::new(RefCell::new(Run {
        step: 0,
        frames: vec![],
    }));
    frame_timing::take();
    let before = cx.update(|cx| composer.read(cx).text(cx).len());
    let (r, s, st) = (run.clone(), screen.clone(), store.clone());
    window.update(cx, |_, window, _| {
        window.refresh();
        window.on_next_frame(move |window, cx| tick(r, s, st, window, cx));
    })?;
    for _ in 0..600 {
        sleep(cx, 100).await;
        if run.borrow().step > KEYS {
            break;
        }
    }
    sleep(cx, 500).await;
    run.borrow_mut().frames.extend(frame_timing::take());
    let typed = cx.update(|cx| composer.read(cx).text(cx).len()) - before;
    let status = cx.update(|cx| store.session.read(cx).status);
    let frames = &run.borrow().frames;
    let sorted = |part: fn(&FrameTiming) -> Duration| {
        let mut out: Vec<f64> = frames
            .iter()
            .map(|f| part(f).as_secs_f64() * 1000.0)
            .collect();
        out.sort_by(f64::total_cmp);
        out
    };
    let work = sorted(|f| f.to_gpu_end);
    let cpu = sorted(|f| f.cpu);
    println!(
        "{} frames, {typed} characters typed, {status:?}. Work ms p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}; cpu p95 {:.2}",
        work.len(),
        percentile(&work, 0.5),
        percentile(&work, 0.95),
        percentile(&work, 0.99),
        percentile(&work, 1.0),
        percentile(&cpu, 0.95),
    );
    Ok(())
}

struct Root(Entity<Frame>);

impl gpui::Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        self.0.clone()
    }
}

pub fn run() {
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(|cx| {
            let screen = Rc::new(Fixtures::default());
            screen.init(cx);
            cx.spawn(async move |cx| {
                if let Err(error) = measure(screen, cx).await {
                    println!("{error:#}");
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
