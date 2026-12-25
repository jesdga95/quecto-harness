//! Scrolls a screen in a real window with synthetic events, one per displayed
//! frame, and judges the frame times against 120 Hz. A run in which nothing moved
//! or no frames were shown is invalid, which is neither a pass nor a fail.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use gpui::frame_timing::{self, FrameTiming};
use gpui::{
    AnyView, AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context as ViewContext,
    IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, PlatformInput, Point, Render, ScrollDelta, ScrollEvent, Styled,
    TouchPhase, Window, WindowBounds, WindowOptions, div, point, px, size,
};
use serde::Serialize;

use crate::machine::{Load, Watch};
use crate::screen::{Fixture, Screen, Scrolling};

const REFRESH_MS: f64 = 1000.0 / 120.0;
const REPEATS: usize = 3;
/// Set on the process that already runs under the locks.
const LOCKED: &str = "PARITY_LOCKED";
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Motion {
    Slow,
    Flick,
    Bar,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Pass,
    Fail,
    Invalid,
}

#[derive(Serialize)]
struct Run {
    fixture: String,
    motion: Motion,
    streaming: bool,
    repeat: usize,
    frames: usize,
    /// Layout to the end of the GPU's work, which the limits are on.
    work_p50_ms: f64,
    work_p95_ms: f64,
    work_p99_ms: f64,
    work_max_ms: f64,
    cpu_p95_ms: f64,
    gpu_p95_ms: f64,
    missed: usize,
    longest_missed: usize,
    on_time_percent: f64,
    scrolled_px: f64,
    /// Where refreshes were missed: the shown frame before the gap and how many.
    gaps: Vec<(usize, usize)>,
    /// The longest time the main thread took from one displayed frame to the
    /// next, and the frame it ended at.
    tick_max_ms: f64,
    tick_max_at: usize,
    #[serde(flatten)]
    load: Load,
    verdict: Verdict,
    reasons: Vec<String>,
}

struct Root(AnyView);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut ViewContext<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// One case in flight, advanced by one step each displayed frame.
struct Case {
    screen: Rc<dyn Screen>,
    view: AnyView,
    motion: Motion,
    streaming: bool,
    target: Scrolling,
    /// Content that starts at its top is scrolled down first.
    from_top: bool,
    step: usize,
    warmup: usize,
    ticks: Vec<Instant>,
    frames: Vec<FrameTiming>,
    offsets: Vec<f32>,
    hidden: bool,
    unsupported: bool,
    done: bool,
}

const FRAMES: usize = 360;
const WARMUP: usize = 12;
/// The limits a run has to meet: 120 frames a second or close to it, on a
/// machine that is in use.
const WORK_P95_MS: f64 = 8.3;
const ON_TIME_PERCENT: f64 = 95.0;
const LONGEST_PAUSE: usize = 3;

// The input of one frame. Deltas turn back half way, so the run works from
// either end of the content.
fn input(motion: Motion, step: usize, target: &Scrolling) -> Vec<PlatformInput> {
    let modifiers = Modifiers::default();
    let wheel = |d: f32, touch_phase| {
        PlatformInput::Scroll(ScrollEvent {
            position: target.over,
            delta: ScrollDelta::Pixels(point(px(0.0), px(d))),
            modifiers,
            touch_phase,
            ..Default::default()
        })
    };
    let phase = |i: usize, n: usize| {
        if i == 0 {
            TouchPhase::Started
        } else if i + 1 == n {
            TouchPhase::Ended
        } else {
            TouchPhase::Moved
        }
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
            let Some((thumb, end)) = target.bar else {
                return vec![];
            };
            let half = FRAMES / 2;
            // Down to the end of the track and back.
            let t = if step < half {
                step as f32 / half as f32
            } else {
                (FRAMES - step) as f32 / half as f32
            };
            let position: Point<Pixels> = point(thumb.x, thumb.y + (end.y - thumb.y) * t);
            let pressed_button = Some(MouseButton::Left);
            let mut events = vec![];
            // A bar hidden at rest takes no press, so a small scroll shows it.
            match step {
                0 => return vec![wheel(-2.0, TouchPhase::Started)],
                1 => return vec![wheel(2.0, TouchPhase::Ended)],
                // The pointer arrives a frame before the press, so that the
                // bar is drawn knowing it is under it.
                2 => {
                    return vec![PlatformInput::MouseMove(MouseMoveEvent {
                        position: thumb,
                        pressed_button: None,
                        modifiers,
                    })];
                }
                3 => {
                    events.push(PlatformInput::MouseDown(MouseDownEvent {
                        position: thumb,
                        button: MouseButton::Left,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    }));
                }
                _ => {}
            }
            events.push(PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button,
                modifiers,
            }));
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

fn tick(case: Rc<RefCell<Case>>, window: &mut Window, cx: &mut App) {
    {
        let mut c = case.borrow_mut();
        // Frames are drawn steadily before the run, so that the gap from the
        // last loading frame is not counted as missed.
        if c.warmup > 0 {
            c.warmup -= 1;
            frame_timing::take();
            drop(c);
            window.refresh();
            window.on_next_frame(move |window, cx| tick(case, window, cx));
            return;
        }
        c.ticks.push(Instant::now());
        c.hidden |= !window.visibility().is_visible();
        c.frames.extend(frame_timing::take());
        if c.step == FRAMES {
            c.done = true;
            return;
        }
    }
    let (screen, view, motion, streaming, target, step, from_top) = {
        let c = case.borrow();
        (
            c.screen.clone(),
            c.view.clone(),
            c.motion,
            c.streaming,
            c.target,
            c.step,
            c.from_top,
        )
    };
    for mut event in input(motion, step, &target) {
        if from_top
            && motion != Motion::Bar
            && let PlatformInput::Scroll(wheel) = &mut event
            && let ScrollDelta::Pixels(delta) = &mut wheel.delta
        {
            delta.y = -delta.y;
        }
        window.dispatch_event(event, cx);
    }
    if streaming && !screen.stream(&view, "and the next word ", window, cx) {
        let mut c = case.borrow_mut();
        (c.unsupported, c.done) = (true, true);
        return;
    }
    let offset = screen.scroll_offset(&view, cx);
    {
        let mut c = case.borrow_mut();
        c.offsets.push(offset);
        c.step += 1;
    }
    window.refresh();
    window.on_next_frame(move |window, cx| tick(case, window, cx));
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted
        .get(
            ((sorted.len() as f64 * p).ceil() as usize)
                .saturating_sub(1)
                .min(sorted.len().saturating_sub(1)),
        )
        .copied()
        .unwrap_or(0.0)
}

fn judge(
    c: &Case,
    fixture: &str,
    repeat: usize,
    load: Load,
    mut invalid: Vec<String>,
    notes: Vec<String>,
) -> Run {
    let sorted = |part: fn(&FrameTiming) -> Duration| {
        let mut out: Vec<f64> = c
            .frames
            .iter()
            .map(|f| part(f).as_secs_f64() * 1000.0)
            .collect();
        out.sort_by(f64::total_cmp);
        out
    };
    let (work, cpu, gpu) = (
        sorted(|f| f.to_gpu_end),
        sorted(|f| f.cpu),
        sorted(|f| f.gpu),
    );
    // Refreshes that passed between one shown frame and the next.
    let shown_at: Vec<f64> = c.frames.iter().filter_map(|f| f.presented).collect();
    let (mut missed, mut longest) = (0, 0);
    let mut gaps = vec![];
    for (at, pair) in shown_at.windows(2).enumerate() {
        let gap = ((pair[1] - pair[0]) * 1000.0 / REFRESH_MS).round() as usize;
        let lost = gap.saturating_sub(1);
        missed += lost;
        longest = longest.max(lost);
        if lost > 0 {
            gaps.push((at, lost));
        }
    }
    let shown = shown_at.len().saturating_sub(1);
    let on_time = 100.0 * shown as f64 / (shown + missed).max(1) as f64;
    let scrolled: f32 = c.offsets.windows(2).map(|p| (p[1] - p[0]).abs()).sum();

    let (tick_max_at, tick_max_ms) = c
        .ticks
        .windows(2)
        .map(|p| (p[1] - p[0]).as_secs_f64() * 1000.0)
        .enumerate()
        .fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
    let mut failed = vec![];
    if percentile(&work, 0.95) > WORK_P95_MS {
        failed.push(format!(
            "95th percentile work {:.2} ms is over {WORK_P95_MS} ms",
            percentile(&work, 0.95)
        ));
    }
    if on_time < ON_TIME_PERCENT {
        failed.push(format!(
            "{on_time:.1}% of frames on time, under {ON_TIME_PERCENT}%"
        ));
    }
    if longest > LONGEST_PAUSE {
        failed.push(format!("{longest} frames missed in a row"));
    }
    if scrolled < 100.0 {
        invalid.push(format!("The content did not scroll ({scrolled:.0} px)"));
    }
    if shown_at.len() < FRAMES / 2 {
        invalid.push(format!(
            "Only {} of {} frames reached the screen",
            shown_at.len(),
            work.len()
        ));
    }
    let verdict = if !invalid.is_empty() {
        Verdict::Invalid
    } else if !failed.is_empty() {
        Verdict::Fail
    } else {
        Verdict::Pass
    };
    failed.extend(invalid);
    // What may explain the numbers, without changing what they show.
    if c.hidden {
        failed.push("Note: the window was covered".into());
    }
    failed.extend(notes);
    failed.extend(load.starved().map(|why| format!("Note: {why}")));
    Run {
        fixture: fixture.into(),
        motion: c.motion,
        streaming: c.streaming,
        repeat,
        frames: shown,
        work_p50_ms: percentile(&work, 0.5),
        work_p95_ms: percentile(&work, 0.95),
        work_p99_ms: percentile(&work, 0.99),
        work_max_ms: percentile(&work, 1.0),
        cpu_p95_ms: percentile(&cpu, 0.95),
        gpu_p95_ms: percentile(&gpu, 0.95),
        missed,
        longest_missed: longest,
        on_time_percent: on_time,
        scrolled_px: scrolled as f64,
        gaps,
        tick_max_ms,
        tick_max_at,
        load: load.clone(),
        verdict,
        reasons: failed,
    }
}

async fn sleep(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

/// Runs one motion in a fresh window. `None` when the screen cannot do it.
async fn case(
    cx: &mut AsyncApp,
    screen: Rc<dyn Screen>,
    fixture: Fixture,
    motion: Motion,
    streaming: bool,
    repeat: usize,
) -> Result<Option<Run>> {
    let mut invalid: Vec<String> = vec![];
    let mut notes = vec![];
    let slot: Rc<RefCell<Option<AnyView>>> = Rc::default();
    let (s, f, built) = (screen.clone(), fixture.clone(), slot.clone());
    let window: AnyWindowHandle = cx
        .update(|cx| {
            let bounds = Bounds::centered(None, size(px(f.width), px(f.height)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: true,
                show: true,
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                let view = s.open(&f, window, cx);
                *built.borrow_mut() = Some(view.clone());
                cx.new(|_| Root(view))
            })
        })
        .await?
        .into();
    cx.update(|cx| cx.activate(true));
    let view = slot.borrow().clone().context("The screen built no view")?;
    // Loading, first layout and image decoding are over before the clock runs.
    sleep(cx, 1500).await;

    let (target, interval) = window.update(cx, |_, window, cx| {
        (
            screen.scrolling(&fixture, window),
            window.refresh_interval(cx),
        )
    })?;
    let Some(target) = target.filter(|t| motion != Motion::Bar || t.bar.is_some()) else {
        window.update(cx, |_, window, _| window.remove_window())?;
        return Ok(None);
    };
    match interval {
        Some(i) if (i.as_secs_f64() * 1000.0 - REFRESH_MS).abs() < 0.1 => {}
        other => notes.push(format!(
            "Note: the display is not at 120 Hz (refresh interval {other:?})"
        )),
    }

    let state = Rc::new(RefCell::new(Case {
        screen: screen.clone(),
        view,
        motion,
        streaming,
        target,
        from_top: false,
        step: 0,
        warmup: WARMUP,
        ticks: vec![],
        frames: vec![],
        offsets: vec![],
        hidden: false,
        unsupported: false,
        done: false,
    }));
    let at_top = {
        let view = state.borrow().view.clone();
        cx.update(|cx| screen.scroll_offset(&view, cx) < 1.0)
    };
    state.borrow_mut().from_top = at_top;
    // Frames drawn while loading are not part of the run.
    frame_timing::take();
    let watch = Watch::start();
    let start = state.clone();
    window.update(cx, |_, window, _| {
        window.refresh();
        window.on_next_frame(move |window, cx| tick(start, window, cx));
    })?;
    let began = Instant::now();
    while !state.borrow().done {
        sleep(cx, 100).await;
        // A covered window is sent no frames at all.
        if began.elapsed() > Duration::from_secs(20) {
            invalid.push("The window stopped receiving frames".into());
            break;
        }
    }
    let load = watch.finish();
    // The last frames report when they were shown.
    sleep(cx, 600).await;
    state.borrow_mut().frames.extend(frame_timing::take());
    window.update(cx, |_, window, _| window.remove_window())?;
    // One frame is drawn for each step. What is drawn after the last one, at
    // no steady pace, is not part of the run.
    state.borrow_mut().frames.truncate(FRAMES);
    let c = state.borrow();
    if c.unsupported {
        return Ok(None);
    }
    Ok(Some(judge(&c, &fixture.name, repeat, load, invalid, notes)))
}

/// Runs each fixture as its own process under the window and quiet locks, so
/// that neither is held for more than a few minutes.
fn locked(names: &[String]) -> Result<bool> {
    let root = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
    let lock = root.join("tools/lock");
    let lane = std::env::var("PARITY_LANE").unwrap_or_else(|_| "e".into());
    let exe = std::env::current_exe()?;
    let mut pass = true;
    for name in names {
        let status = std::process::Command::new(&lock)
            .args(["capture", &lane, "--limit", "150", "--"])
            .arg(&lock)
            .args(["quiet", &lane, "--limit", "150", "--"])
            .arg(&exe)
            .args(["scroll", name])
            .env(LOCKED, "1")
            .status()
            .context("run tools/lock")?;
        pass &= status.success();
    }
    Ok(pass)
}

fn report(runs: &[Run]) -> Result<bool> {
    let name = runs.first().map_or("none", |r| r.fixture.as_str());
    let part = std::env::var("PARITY_MOTION").map_or(String::new(), |m| format!("-{m}"));
    let path = crate::out().join(format!("scroll-{name}{part}.json"));
    std::fs::create_dir_all(crate::out())?;
    std::fs::write(&path, serde_json::to_string_pretty(runs)?)?;
    println!(
        "\n{:<34}{:<7}{:<8}{:>9}{:>9}{:>9}{:>8}{:>6}{:>9}  Result",
        "Fixture", "Motion", "Stream", "p50 ms", "p95 ms", "p99 ms", "missed", "run", "on time"
    );
    for r in runs {
        println!(
            "{:<34}{:<7}{:<8}{:>9.2}{:>9.2}{:>9.2}{:>8}{:>6}{:>8.1}%  {}",
            r.fixture,
            format!("{:?}", r.motion),
            if r.streaming { "yes" } else { "no" },
            r.work_p50_ms,
            r.work_p95_ms,
            r.work_p99_ms,
            r.missed,
            r.longest_missed,
            r.on_time_percent,
            match r.verdict {
                Verdict::Pass => "Pass",
                Verdict::Fail => "Fail",
                Verdict::Invalid => "Invalid",
            }
        );
    }
    let mut reasons: Vec<&String> = runs.iter().flat_map(|r| &r.reasons).collect();
    reasons.sort();
    reasons.dedup();
    for reason in reasons.iter().take(12) {
        println!("  {reason}");
    }
    let worst = |part: fn(&Load) -> f64| runs.iter().map(|r| part(&r.load)).fold(0.0, f64::max);
    println!(
        "Worst run: woke {:.1} ms late (95th), others {:.1} cores and {:.0}% of the GPU",
        worst(|l| l.delay_p95_ms),
        worst(|l| l.other_cores),
        worst(|l| l.other_gpu_percent)
    );
    // Every repeat of every case has to pass.
    let count = |v: Verdict| runs.iter().filter(|r| r.verdict == v).count();
    println!(
        "{} pass, {} fail, {} invalid. Times are layout to end of GPU. Details: {}",
        count(Verdict::Pass),
        count(Verdict::Fail),
        count(Verdict::Invalid),
        path.display()
    );
    Ok(count(Verdict::Pass) == runs.len())
}

/// `scroll [name or prefix* ...]`, over the `scroll` fixtures when none is named.
pub fn run(screens: Vec<Box<dyn Screen>>, wanted: &[String]) -> Result<bool> {
    let screens: Vec<Rc<dyn Screen>> = screens.into_iter().map(Rc::from).collect();
    let mut cases = vec![];
    for fixture in crate::run::fixtures()? {
        let picked = if wanted.is_empty() {
            fixture.group == "scroll"
        } else {
            crate::named(wanted, &fixture.name)
        };
        if let Some(screen) = screens
            .iter()
            .find(|s| picked && crate::named(&s.fixtures(), &fixture.name))
        {
            cases.push((screen.clone(), fixture));
        }
    }
    if cases.is_empty() {
        bail!("No screen here scrolls any of those fixtures");
    }
    if std::env::var_os(LOCKED).is_none() {
        let names: Vec<String> = cases.iter().map(|c| c.1.name.clone()).collect();
        return locked(&names);
    }
    let assets = cases[0].0.assets();
    gpui_platform::application()
        .with_assets(Assets(assets))
        .run(move |cx: &mut App| {
            for screen in &screens {
                screen.init(cx);
            }
            cx.spawn(async move |cx| {
                let mut runs = vec![];
                let mut error = None;
                let only = std::env::var("PARITY_MOTION").ok();
                let repeats = std::env::var("PARITY_REPEATS")
                    .ok()
                    .and_then(|r| r.parse().ok())
                    .unwrap_or(REPEATS);
                'all: for (screen, fixture) in cases {
                    for motion in [Motion::Slow, Motion::Flick, Motion::Bar] {
                        // One motion at a time keeps a run under a minute.
                        if only
                            .as_deref()
                            .is_some_and(|o| !format!("{motion:?}").eq_ignore_ascii_case(o))
                        {
                            continue;
                        }
                        for streaming in [false, true] {
                            for repeat in 1..=repeats {
                                match case(
                                    cx,
                                    screen.clone(),
                                    fixture.clone(),
                                    motion,
                                    streaming,
                                    repeat,
                                )
                                .await
                                {
                                    Ok(Some(run)) => runs.push(run),
                                    Ok(None) => {
                                        println!(
                                            "{}: No {motion:?} case{}",
                                            fixture.name,
                                            if streaming { " while streaming" } else { "" }
                                        );
                                        break;
                                    }
                                    Err(e) => {
                                        error = Some(e);
                                        break 'all;
                                    }
                                }
                            }
                        }
                    }
                }
                let pass = match (error, report(&runs)) {
                    (None, Ok(pass)) => pass,
                    (e, r) => {
                        eprintln!("{:?}", e.map(Err).unwrap_or(r));
                        false
                    }
                };
                // Quitting the application would exit with success whatever happened.
                std::process::exit(if pass { 0 } else { 1 });
            })
            .detach();
        });
    Ok(false)
}

struct Assets(std::sync::Arc<dyn gpui::AssetSource>);

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        self.0.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<gpui::SharedString>> {
        self.0.list(path)
    }
}
