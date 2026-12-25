//! Scrolls a long session full of attachments in a real window, cold and then
//! warm, and follows the process's memory. Run it as
//! `heavy <scenario.json> speed|memory`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use client::mock::{Mock, Scenario};
use client::transport::{Connection, Request, Response, Transport};
use client::{ApiError, Client};
use composer::Composer;
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::BoxFuture;
use gpui::frame_timing::{self, FrameTiming};
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context, Entity, IntoElement,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Render, ScrollDelta, ScrollEvent, Size, TouchPhase, Window, WindowBounds, WindowOptions, point,
    px, size,
};
use root::{Options, Root, Slots};
use state::Store;
use transcript::TranscriptView;

const FRAMES: usize = 360;
const WARMUP: usize = 12;
const REFRESH_MS: f64 = 1000.0 / 120.0;
const WIDTH: f32 = 1280.0;
const HEIGHT: f32 = 860.0;

/// The mock, with attachment files read on another thread as a socket would.
struct Threaded {
    mock: Mock,
    files: HashMap<String, (PathBuf, String)>,
}

impl Transport for Threaded {
    fn request(&self, request: Request) -> BoxFuture<'static, Result<Response, ApiError>> {
        let Some((path, content_type)) = self.files.get(&request.path).cloned() else {
            return self.mock.request(request);
        };
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let response = std::fs::read(&path).map(|body| Response {
                status: 200,
                content_type,
                body,
            });
            tx.send(response.map_err(|_| ApiError::unreachable())).ok();
        });
        async move { rx.await.unwrap_or_else(|_| Err(ApiError::unreachable())) }.boxed()
    }

    fn connect(&self, path: String) -> Connection {
        self.mock.connect(path)
    }

    fn sleep(&self, time: Duration) -> BoxFuture<'static, ()> {
        self.mock.sleep(time)
    }
}

fn files(scenario: &Path) -> anyhow::Result<HashMap<String, (PathBuf, String)>> {
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(scenario)?)?;
    let folder = scenario.parent().unwrap_or(Path::new("."));
    let routes = value["seed"]["routes"].as_object();
    Ok(routes
        .into_iter()
        .flatten()
        .filter_map(|(key, route)| {
            let path = key.strip_prefix("GET ")?;
            let file = folder.join(route["file"].as_str()?);
            let kind = route["content_type"].as_str().unwrap_or_default();
            path.starts_with("/api/files/")
                .then(|| (path.to_owned(), (file, kind.to_owned())))
        })
        .collect())
}

struct Frame {
    root: Entity<Root>,
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        shell::frame(self.root.clone(), window, cx)
    }
}

#[derive(Clone)]
struct Open {
    window: AnyWindowHandle,
    transcript: Entity<TranscriptView>,
    mock: Mock,
}

/// What the window's builder hands back.
type Built = (Entity<TranscriptView>, Mock);

async fn open(cx: &mut AsyncApp, path: &Path) -> anyhow::Result<Open> {
    let scenario = Scenario::load(path)?;
    let files = files(path)?;
    let slot: Rc<RefCell<Option<Built>>> = Rc::default();
    let built = slot.clone();
    let opened = cx.update(|cx| {
        let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            focus: true,
            show: true,
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            let (mock, _) = Mock::open(&scenario);
            let client = Client::new(Arc::new(Threaded {
                mock: mock.clone(),
                files,
            }));
            theme::set_pref(cx, theme::SchemePref::Light);
            let store = Store::new(client, None, cx);
            cx.set_global(store.clone());
            let transcript = cx.new(|cx| TranscriptView::new(store.clone(), window, cx));
            let composer = cx.new(|cx| Composer::new(store.clone(), window, cx));
            let slots = Slots {
                transcript: Some(transcript.clone().into()),
                composer: Some(composer.into()),
                ..Default::default()
            };
            let root = cx.new(|cx| Root::new(store.clone(), slots, Options::default(), window, cx));
            store.init(cx);
            *built.borrow_mut() = Some((transcript, mock));
            cx.new(|_| Frame { root })
        })
    });
    let window = opened.await?;
    cx.update(|cx| cx.activate(true));
    let (transcript, mock) = slot.borrow_mut().take().expect("the window was built");
    Ok(Open {
        window: window.into(),
        transcript,
        mock,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    Slow,
    Flick,
    Bar,
}

/// The input of one frame, in a viewport of this size.
fn input(motion: Motion, step: usize, size: Size<Pixels>) -> Vec<PlatformInput> {
    let modifiers = Modifiers::default();
    let over = point(size.width / 2.0 + px(140.0), size.height / 2.0);
    let wheel = |d: f32, touch_phase| {
        PlatformInput::Scroll(ScrollEvent {
            position: over,
            delta: ScrollDelta::Pixels(point(px(0.0), px(d))),
            modifiers,
            touch_phase,
            ..Default::default()
        })
    };
    let phase = |i: usize, n: usize| match i {
        0 => TouchPhase::Started,
        i if i + 1 == n => TouchPhase::Ended,
        _ => TouchPhase::Moved,
    };
    match motion {
        Motion::Slow => vec![wheel(
            if step < FRAMES / 2 { 3.0 } else { -3.0 },
            phase(step, FRAMES),
        )],
        Motion::Flick => {
            let (flick, i) = (step / 90, step % 90);
            let sign = if flick < 2 { 1.0 } else { -1.0 };
            vec![wheel(sign * 160.0 * 0.955f32.powi(i as i32), phase(i, 90))]
        }
        Motion::Bar => {
            let thumb = point(size.width - px(5.0), size.height - px(150.0));
            let end = px(60.0);
            let half = FRAMES / 2;
            let t = if step < half {
                step as f32 / half as f32
            } else {
                (FRAMES - step) as f32 / half as f32
            };
            let position = point(thumb.x, thumb.y + (end - thumb.y) * t);
            let moved = |position, pressed_button| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button,
                    modifiers,
                })
            };
            let mut events = vec![];
            match step {
                0 => return vec![wheel(-2.0, TouchPhase::Started)],
                1 => return vec![wheel(2.0, TouchPhase::Ended)],
                2 => return vec![moved(thumb, None)],
                3 => events.push(PlatformInput::MouseDown(MouseDownEvent {
                    position: thumb,
                    button: MouseButton::Left,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                })),
                _ => {}
            }
            events.push(moved(position, Some(MouseButton::Left)));
            if step + 1 == FRAMES {
                events.push(PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    modifiers,
                    click_count: 1,
                }));
            }
            events
        }
    }
}

struct Case {
    open: Open,
    motion: Motion,
    streaming: bool,
    step: usize,
    warmup: usize,
    frames: Vec<FrameTiming>,
    offsets: Vec<f32>,
    done: bool,
}

fn tick(case: Rc<RefCell<Case>>, window: &mut Window, cx: &mut App) {
    let mut c = case.borrow_mut();
    if c.warmup > 0 {
        c.warmup -= 1;
        frame_timing::take();
    } else {
        c.frames.extend(frame_timing::take());
        if c.step == FRAMES {
            c.done = true;
            return;
        }
        let (motion, step) = (c.motion, c.step);
        let (mock, streaming) = (c.open.mock.clone(), c.streaming);
        drop(c);
        for event in input(motion, step, window.viewport_size()) {
            window.dispatch_event(event, cx);
        }
        if streaming {
            let delta = serde_json::json!({ "type": "delta", "text": "and the next word " });
            mock.emit("sess_a", delta);
        }
        c = case.borrow_mut();
        let offset = c.open.transcript.read(cx).scroll_offset();
        c.offsets.push(offset);
        c.step += 1;
    }
    drop(c);
    window.refresh();
    window.on_next_frame(move |window, cx| tick(case, window, cx));
}

async fn sleep(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let at = (sorted.len() as f64 * p).ceil() as usize;
    sorted
        .get(at.saturating_sub(1).min(sorted.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0.0)
}

/// Runs one motion and prints its line. True when it met the limits.
async fn run(cx: &mut AsyncApp, open: &Open, motion: Motion, label: &str, streaming: bool) -> bool {
    let case = Rc::new(RefCell::new(Case {
        open: open.clone(),
        motion,
        streaming,
        step: 0,
        warmup: WARMUP,
        frames: vec![],
        offsets: vec![],
        done: false,
    }));
    frame_timing::take();
    let start = case.clone();
    open.window
        .update(cx, |_, window, _| {
            window.refresh();
            window.on_next_frame(move |window, cx| tick(start, window, cx));
        })
        .ok();
    for _ in 0..200 {
        if case.borrow().done {
            break;
        }
        sleep(cx, 100).await;
    }
    sleep(cx, 600).await;
    let mut c = case.borrow_mut();
    let late = frame_timing::take();
    c.frames.extend(late);
    c.frames.truncate(FRAMES);
    let mut work: Vec<f64> = c
        .frames
        .iter()
        .map(|f| f.to_gpu_end.as_secs_f64() * 1000.0)
        .collect();
    work.sort_by(f64::total_cmp);
    let shown: Vec<f64> = c.frames.iter().filter_map(|f| f.presented).collect();
    let (mut missed, mut longest) = (0, 0);
    for pair in shown.windows(2) {
        let lost = (((pair[1] - pair[0]) * 1000.0 / REFRESH_MS).round() as usize).saturating_sub(1);
        missed += lost;
        longest = longest.max(lost);
    }
    let steps = shown.len().saturating_sub(1);
    let on_time = 100.0 * steps as f64 / (steps + missed).max(1) as f64;
    let scrolled: f32 = c.offsets.windows(2).map(|p| (p[1] - p[0]).abs()).sum();
    let valid = c.done && scrolled >= 100.0 && shown.len() >= FRAMES / 2;
    let pass = valid && percentile(&work, 0.95) <= 8.3 && on_time >= 95.0 && longest <= 3;
    println!(
        "{:<6}{:<5}{:<7}p50 {:>5.2}  p95 {:>5.2}  p99 {:>5.2}  max {:>6.2}  missed {:>3} run {:>2}  on time {:>5.1}%  {:>7.0} px  {}",
        format!("{motion:?}"),
        label,
        if streaming { "stream" } else { "idle" },
        percentile(&work, 0.5),
        percentile(&work, 0.95),
        percentile(&work, 0.99),
        percentile(&work, 1.0),
        missed,
        longest,
        on_time,
        scrolled,
        if !valid {
            "INVALID"
        } else if pass {
            "pass"
        } else {
            "FAIL"
        },
    );
    pass
}

/// The offset of the end, leaving the view there.
async fn end(cx: &mut AsyncApp, open: &Open) -> f32 {
    open.transcript.update(cx, |t, cx| t.scroll_to_end(cx));
    sleep(cx, 300).await;
    open.transcript.read_with(cx, |t, _| t.scroll_offset())
}

fn memory(label: &str, open: &Open, cx: &mut AsyncApp) {
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("/usr/bin/footprint")
        .arg(&pid)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let lines: Vec<&str> = out
        .lines()
        .filter(|l| l.contains("Footprint:") || l.contains("phys_footprint"))
        .map(str::trim)
        .collect();
    let held = open
        .transcript
        .read_with(cx, |t, _| t.held_previews().len());
    println!("{label}: {held} previews held; {}", lines.join("; "));
}

/// Stops at every screenful, so that each file on the way is decoded.
async fn walk(cx: &mut AsyncApp, open: &Open) {
    let mut at = end(cx, open).await;
    while at > 0.0 {
        at = (at - 600.0).max(0.0);
        open.transcript.update(cx, |t, cx| t.scroll_to(at, cx));
        sleep(cx, 120).await;
    }
}

async fn memory_run(cx: &mut AsyncApp, path: &Path) -> anyhow::Result<()> {
    let open = open(cx, path).await?;
    sleep(cx, 3000).await;
    memory("Loaded, at the end", &open, cx);
    for pass in 1..=3 {
        walk(cx, &open).await;
        sleep(cx, 1500).await;
        memory(&format!("After walk {pass}, at the top"), &open, cx);
    }
    for motion in [Motion::Flick, Motion::Bar] {
        end(cx, &open).await;
        run(cx, &open, motion, "mem", false).await;
    }
    memory("After the flicks and the bar", &open, cx);
    end(cx, &open).await;
    sleep(cx, 30_000).await;
    memory("30 s after scrolling away", &open, cx);
    Ok(())
}

async fn speed_run(cx: &mut AsyncApp, path: &Path) -> anyhow::Result<()> {
    let repeats: usize = std::env::var("HEAVY_REPEATS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(3);
    let only = std::env::var("HEAVY_MOTION").ok();
    let (mut passed, mut total) = (0, 0);
    for motion in [Motion::Slow, Motion::Flick, Motion::Bar] {
        if only
            .as_deref()
            .is_some_and(|o| !format!("{motion:?}").eq_ignore_ascii_case(o))
        {
            continue;
        }
        for streaming in [false, true] {
            for _ in 0..repeats {
                let open = open(cx, path).await?;
                sleep(cx, 1500).await;
                let max = end(cx, &open).await;
                // The wheel motions start among the attachments, the bar at the end.
                let from = if motion == Motion::Bar {
                    max
                } else {
                    max * 0.5
                };
                for label in ["cold", "warm"] {
                    open.transcript.update(cx, |t, cx| {
                        if motion == Motion::Bar {
                            t.scroll_to_end(cx)
                        } else {
                            t.scroll_to(from, cx)
                        }
                    });
                    total += 1;
                    passed += run(cx, &open, motion, label, streaming).await as usize;
                }
                open.window
                    .update(cx, |_, window, _| window.remove_window())?;
            }
        }
    }
    println!("{passed} of {total} runs pass");
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().expect("a scenario file"));
    let speed = args.next().as_deref() != Some("memory");
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx: &mut App| {
            shell::init(cx).expect("the fonts and theme load");
            text::init(cx).expect("the text faces load");
            cx.spawn(async move |cx| {
                let done = if speed {
                    speed_run(cx, &path).await
                } else {
                    memory_run(cx, &path).await
                };
                if let Err(error) = &done {
                    println!("{error:#}");
                }
                std::process::exit(done.is_err() as i32);
            })
            .detach();
        });
    Ok(())
}
