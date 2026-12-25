//! Plays a video attachment in a real window by posted mouse events: the frame,
//! the play button, the seek track, the end, and closing while it plays.
//!
//! `transport <scenario with a video of 20 s> <output dir>`

use std::{
    cell::RefCell,
    path::PathBuf,
    process::Command,
    rc::Rc,
    time::{Duration, Instant},
};

use client::mock::{Mock, Scenario};
use dock::{Dock, Panels};
use gpui::{
    AnyView, App, AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _,
    Render, Styled, Window, WindowBounds, WindowOptions, point, px, size,
};
use media::VideoView;
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSString};
use root::{Options, Root, Slots};
use state::{Store, dock::Section};

const TITLE: &str = "Transport gate";
const PLAY: (f64, f64) = (828.0, 574.0);
const PICTURE: (f64, f64) = (1036.0, 458.0);
const TRACK: (f64, f64) = (888.0, 1186.0);
const BACK: (f64, f64) = (822.0, 77.0);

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

fn ns_app() -> Retained<AnyObject> {
    unsafe { msg_send![class!(NSApplication), sharedApplication] }
}

fn ns_window() -> Option<Retained<AnyObject>> {
    unsafe {
        let windows: Retained<NSArray<AnyObject>> = msg_send![&*ns_app(), windows];
        windows.iter().find(|w| {
            let title: Retained<NSString> = msg_send![&**w, title];
            title.to_string() == TITLE
        })
    }
}

/// Posts a mouse event at a point in pixels from the top left of the content.
fn mouse(kind: usize, (x, y): (f64, f64)) {
    let Some(window) = ns_window() else { return };
    unsafe {
        let _: () = msg_send![&*window, orderFrontRegardless];
        let content: Retained<AnyObject> = msg_send![&*window, contentView];
        let frame: NSRect = msg_send![&*content, frame];
        let number: isize = msg_send![&*window, windowNumber];
        let event: Retained<AnyObject> = msg_send![
            class!(NSEvent),
            mouseEventWithType: kind,
            location: NSPoint::new(x, frame.size.height - y),
            modifierFlags: 0usize,
            timestamp: 0.0f64,
            windowNumber: number,
            context: std::ptr::null::<AnyObject>(),
            eventNumber: 0isize,
            clickCount: 1isize,
            pressure: 1.0f32
        ];
        let _: () = msg_send![&*ns_app(), postEvent: &*event, atStart: false];
    }
}

async fn sleep(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn click(cx: &mut AsyncApp, at: (f64, f64)) {
    mouse(1, at);
    sleep(cx, 60).await;
    mouse(2, at);
    sleep(cx, 250).await;
}

/// The processes holding the sound output open.
fn sounding() -> Vec<i32> {
    let text = Command::new("pmset")
        .args(["-g", "assertions"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut found = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if !line.contains("coreaudiod") {
            continue;
        }
        let (mut audio_out, mut owner) = (false, None);
        while let Some(next) = lines.peek() {
            if next.trim_start().starts_with("pid ") {
                break;
            }
            let next = lines.next().unwrap_or_default();
            audio_out |= next.contains("audio-out");
            if let Some((_, pid)) = next.split_once("Created for PID:") {
                owner = pid.trim().trim_end_matches('.').parse::<i32>().ok();
            }
        }
        if audio_out {
            found.extend(owner);
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

fn alive(pid: i32) -> bool {
    Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|o| {
            let state = String::from_utf8_lossy(&o.stdout).trim().to_string();
            !state.is_empty() && !state.starts_with('Z')
        })
}

#[derive(Clone, Copy, Debug)]
struct State {
    playing: bool,
    now: f64,
    length: f64,
}

fn read(cx: &mut AsyncApp, video: &Entity<VideoView>) -> State {
    video.read_with(cx, |v, _| {
        let (now, length) = v.position();
        State {
            playing: v.playing(),
            now,
            length,
        }
    })
}

struct Run {
    store: Store,
    dock: Entity<Dock>,
    out: PathBuf,
    number: isize,
    failed: bool,
}

impl Run {
    fn check(&mut self, name: &str, ok: bool, detail: impl std::fmt::Debug) {
        self.failed |= !ok;
        println!("{} {name}: {detail:?}", if ok { "PASS" } else { "FAIL" });
    }

    fn shot(&self, name: &str) {
        Command::new("screencapture")
            .args(["-x", "-o", &format!("-l{}", self.number)])
            .arg(self.out.join(format!("{name}.png")))
            .status()
            .ok();
    }

    fn video(&self, cx: &mut AsyncApp) -> Option<Entity<VideoView>> {
        self.dock.read_with(cx, |d, cx| {
            d.attachments()
                .and_then(|a| a.read(cx).player_view().cloned())
        })
    }

    async fn open(&self, cx: &mut AsyncApp) -> Option<Entity<VideoView>> {
        let store = self.store.clone();
        cx.update(|cx| store.open_attachment("u1:4".into(), cx));
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(12) {
            sleep(cx, 100).await;
            if let Some(video) = self.video(cx)
                && video.read_with(cx, |v, _| v.facts().is_some() || v.failed())
            {
                sleep(cx, 600).await;
                return Some(video);
            }
        }
        None
    }

    async fn transport(&mut self, cx: &mut AsyncApp) {
        let before = sounding();
        let Some(video) = self.open(cx).await else {
            self.check("the video opens", false, "no video view");
            return;
        };
        let web = video.read_with(cx, |v, _| v.by_web());
        let at = read(cx, &video);
        println!("opened by_web={web} {at:?} sound before={before:?}");
        self.shot("opened");

        click(cx, PICTURE).await;
        sleep(cx, 1500).await;
        let a = read(cx, &video);
        let sound: Vec<i32> = sounding()
            .into_iter()
            .filter(|p| !before.contains(p))
            .collect();
        self.check("a click on the picture plays", a.playing && a.now > 0.8, a);
        self.check("sound is open while it plays", !sound.is_empty(), &sound);
        self.shot("playing");
        click(cx, PICTURE).await;
        sleep(cx, 300).await;
        let b = read(cx, &video);
        sleep(cx, 700).await;
        let c = read(cx, &video);
        self.check(
            "a second click pauses",
            !c.playing && (c.now - b.now).abs() < 0.05,
            (b, c),
        );
        click(cx, PLAY).await;
        sleep(cx, 700).await;
        let d = read(cx, &video);
        self.check("the button plays on", d.playing && d.now > c.now, d);
        click(cx, PLAY).await;
        sleep(cx, 300).await;

        let along = |f: f64| (TRACK.0 + (TRACK.1 - TRACK.0) * f, PLAY.1);
        click(cx, along(0.5)).await;
        sleep(cx, 500).await;
        let e = read(cx, &video);
        self.check(
            "a press on the track seeks",
            (e.now - e.length * 0.5).abs() < 0.5,
            e,
        );
        mouse(1, along(0.5));
        sleep(cx, 60).await;
        for step in 1..=10 {
            mouse(6, along(0.5 - step as f64 * 0.03));
            sleep(cx, 30).await;
        }
        // Past the track's ends and off its line, as a hand drifts.
        mouse(6, (along(0.2).0, PLAY.1 + 60.0));
        sleep(cx, 100).await;
        mouse(2, (along(0.2).0, PLAY.1 + 60.0));
        sleep(cx, 500).await;
        let f = read(cx, &video);
        self.check(
            "a drag seeks",
            (f.now - f.length * 0.2).abs() < 0.5 && !f.playing,
            f,
        );
        mouse(5, along(0.8));
        sleep(cx, 400).await;
        let g = read(cx, &video);
        self.check(
            "after release the pointer moves nothing",
            (g.now - f.now).abs() < 0.05,
            g,
        );
        self.shot("sought");

        click(cx, along(0.93)).await;
        click(cx, PLAY).await;
        sleep(cx, 3500).await;
        let h = read(cx, &video);
        self.check(
            "it stops at the end",
            !h.playing && h.now > h.length - 0.2,
            h,
        );
        self.shot("ended");
        click(cx, PLAY).await;
        sleep(cx, 1000).await;
        let i = read(cx, &video);
        self.check("play starts it over", i.playing && i.now < 3.0, i);

        // Closing while it plays, by the back arrow and then by the section.
        // Nothing here may hold the view, or it would not close.
        drop(video);
        for way in ["back arrow", "section button"] {
            let Some(video) = self.video(cx) else {
                self.check("reopened", false, way);
                return;
            };
            if !read(cx, &video).playing {
                click(cx, PLAY).await;
                sleep(cx, 1200).await;
            }
            let at = read(cx, &video);
            let open: Vec<i32> = sounding()
                .into_iter()
                .filter(|p| !before.contains(p))
                .collect();
            let pid = video.read_with(cx, |v, _| v.web_pid());
            let weak = video.downgrade();
            drop(video);
            if way == "back arrow" {
                click(cx, BACK).await;
            } else {
                let store = self.store.clone();
                cx.update(|cx| store.toggle_section(Section::Attachments, cx));
            }
            let started = Instant::now();
            let mut left = open.clone();
            while started.elapsed() < Duration::from_secs(20) && !left.is_empty() {
                sleep(cx, 250).await;
                let now = sounding();
                left.retain(|p| now.contains(p));
            }
            let gone = weak.upgrade().is_none();
            let dead = pid == 0 || !alive(pid);
            self.check(
                &format!("closing by the {way} stops the sound"),
                at.playing && !open.is_empty() && left.is_empty() && gone && dead,
                format!(
                    "was {at:?} sound={open:?} still={left:?} after {:.1}s view_gone={gone} web_pid={pid} dead={dead}",
                    started.elapsed().as_secs_f64()
                ),
            );
            self.shot(if way == "back arrow" {
                "closed"
            } else {
                "section-closed"
            });
            if way == "back arrow" && self.open(cx).await.is_none() {
                self.check("reopened", false, "no video view");
                return;
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [scenario, out] = args.as_slice() else {
        eprintln!("transport <scenario> <output dir>");
        std::process::exit(2);
    };
    let scenario = Scenario::load(scenario.as_ref()).expect("a readable scenario");
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).expect("an output folder");
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(150));
        std::process::exit(3);
    });
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx: &mut App| {
            shell::init(cx).expect("the fonts and theme load");
            let (mock, client) = Mock::open(&scenario);
            let store = Store::new(client, None, cx);
            cx.set_global(store.clone());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui::Bounds {
                    origin: point(px(60.0), px(60.0)),
                    size: size(px(1280.0), px(860.0)),
                })),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(TITLE.into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let held = Rc::new(RefCell::new(None));
            let kept = held.clone();
            let drawn = store.clone();
            let opened = cx.open_window(options, move |window, cx| {
                let dock = cx.new(|cx| {
                    let panels = Panels {
                        context: None,
                        agents: None,
                        processes: None,
                    };
                    Dock::new(panels, window, cx)
                });
                *kept.borrow_mut() = Some(dock.clone());
                let slots = Slots {
                    dock: Some(AnyView::from(dock)),
                    ..Default::default()
                };
                let root =
                    cx.new(|cx| Root::new(drawn.clone(), slots, Options::default(), window, cx));
                drawn.init(cx);
                cx.new(|_| Frame { root })
            });
            cx.activate(true);
            cx.spawn(async move |cx| {
                let _window = opened.await.expect("a window");
                let dock = held.borrow_mut().take().expect("a dock");
                let mut asked = false;
                for _ in 0..30 {
                    sleep(cx, 50).await;
                    mock.advance(50);
                    let store = store.clone();
                    cx.update(|cx| {
                        if !asked && store.app.read(cx).ready {
                            asked = true;
                            store.toggle_section(Section::Attachments, cx);
                        }
                    });
                }
                // The mock's clock runs on by itself from here.
                let clock = mock.clone();
                cx.spawn(async move |cx| {
                    loop {
                        sleep(cx, 50).await;
                        clock.advance(50);
                    }
                })
                .detach();
                sleep(cx, 500).await;
                let number: isize =
                    ns_window().map_or(0, |w| unsafe { msg_send![&*w, windowNumber] });
                let mut run = Run {
                    store,
                    dock,
                    out,
                    number,
                    failed: false,
                };
                run.transport(cx).await;
                let failed = run.failed;
                println!("done failed={failed}");
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
