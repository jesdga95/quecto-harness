//! The application around the screens: one instance, the server process and
//! its loss, the menu bar, and the window with its theme, zoom and place.

pub mod appearance;
pub mod crash;
pub mod instance;
pub mod menus;
pub mod placement;
pub mod server;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc},
    time::Duration,
};

use gpui::{
    AnyElement, AnyView, App, AppContext, AsyncApp, Context, IntoElement, ParentElement,
    PromptLevel, Render, Styled, Subscription, TitlebarOptions, Window, WindowOptions, div, point,
    px, size,
};
use theme::{ActiveTheme, FontExt, u};

use crate::placement::Placement;
use crate::server::Server;

/// The app's name, which a build may change to stand beside another.
const TITLE: &str = match option_env!("QUECTO_APP_NAME") {
    Some(name) => name,
    None => "Quecto Harness Next",
};
/// How often a server this app did not start is asked whether it is there.
const PROBE_EVERY: u32 = 10;

/// Builds the screen shown in the window, against a connected server.
pub type Screen = Rc<dyn Fn(Arc<Server>, &mut Window, &mut App) -> AnyView>;
/// Builds the screen shown in the window.
pub type Offline = Rc<dyn Fn(&mut Window, &mut App) -> AnyView>;
/// The fonts, theme, controls and menus. Call once, before any window.
pub fn init(cx: &mut App) -> anyhow::Result<()> {
    theme::init(cx)?;
    ui::init(cx);
    menus::init(cx);
    Ok(())
}

/// The window's background, type and zoom around `child`. The overlays belong
/// to the child: a second set draws every question and toast twice.
pub fn frame(child: impl IntoElement, window: &mut Window, cx: &mut App) -> AnyElement {
    theme::apply_zoom(window, cx);
    let t = cx.theme();
    let (page, ink) = (t.page, t.text);
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(page)
        .text_color(ink)
        .sans()
        .text_size(u(theme::FONT_SIZE))
        .line_height(u(theme::FONT_SIZE * theme::LINE_HEIGHT))
        .child(child)
        .into_any_element()
}

/// The last known place of the window, written when it settles and on the way
/// out.
#[derive(Clone, Default)]
struct Place(Rc<RefCell<Option<Placement>>>);

impl Place {
    fn write(&self, home: &std::path::Path) {
        if let Some(place) = self.0.borrow().as_ref() {
            place.save(home);
        }
    }
}

struct Root {
    screen: AnyView,
    _subscriptions: [Subscription; 4],
    saving: Option<gpui::Task<()>>,
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        frame(self.screen.clone(), window, cx)
    }
}

pub fn window_options(cx: &mut App) -> WindowOptions {
    let saved = Placement::load(&server::home());
    let (bounds, display_id) = placement::restore(saved.as_ref(), cx);
    WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        window_min_size: Some(size(px(placement::MIN.0), px(placement::MIN.1))),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            appears_transparent: true,
            // Centred on the 56px title row.
            traffic_light_position: Some(point(px(16.), px(21.))),
        }),
        ..Default::default()
    }
}

/// Prints when the first frame reached the screen, for measuring launch.
fn time_first_frame(window: &mut Window) {
    if std::env::var_os("QUECTO_HARNESS_TIMING").is_none() {
        return;
    }
    // The second callback follows the first frame's presentation.
    window.on_next_frame(|window, _| {
        window.on_next_frame(|_, _| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            println!("first-frame {now}");
        });
    });
}

#[derive(Clone)]
struct Shell {
    build: Offline,
    home: PathBuf,
    place: Place,
}

impl Shell {
    fn open(&self, cx: &mut App) {
        let options = window_options(cx);
        let (build, home, place) = (self.build.clone(), self.home.clone(), self.place.clone());
        let opened = cx.open_window(options, move |window, cx| {
            let follow = theme::follow_system(window, cx);
            let screen = build(window, cx);
            time_first_frame(window);
            #[cfg(debug_assertions)]
            if std::env::var_os(PANIC).is_some() {
                window.on_next_frame(|_, _| panic!("asked for by {PANIC}"));
            }
            cx.new(|cx| {
                let (moved, gone) = (place.clone(), place.clone());
                let (at, left) = (home.clone(), home.clone());
                Root {
                    screen,
                    saving: None,
                    _subscriptions: [
                        follow,
                        // The setting can only change while another app is in front.
                        cx.observe_window_activation(window, |_: &mut Root, window, cx| {
                            if window.is_window_active() {
                                appearance::read_reduce_motion(cx);
                            }
                        }),
                        cx.observe_window_bounds(window, move |root: &mut Root, window, cx| {
                            *moved.0.borrow_mut() = Some(Placement::of(window, cx));
                            let (moved, at) = (moved.clone(), at.clone());
                            // A drag reports every frame; only where it ends is written.
                            root.saving = Some(cx.spawn(async move |_, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(400))
                                    .await;
                                moved.write(&at);
                            }));
                        }),
                        cx.on_release(move |_, _| gone.write(&left)),
                    ],
                }
            })
        });
        opened.detach();
    }

    /// Brings the window forward, opening one if it was closed.
    fn raise(&self, cx: &mut App) {
        match cx.windows().first() {
            Some(window) => {
                let _ = window.update(cx, |_, window, _| window.activate_window());
            }
            None => self.open(cx),
        }
        cx.activate(true);
    }

    /// Replaces the screen, for a new server.
    fn rebuild(&self, cx: &mut App) {
        // The new screen's store never heard of the loss, so it cannot take these down.
        ui::dismiss_connection_toasts(cx);
        for window in cx.windows() {
            if let Some(window) = window.downcast::<Root>() {
                let build = self.build.clone();
                let _ = window.update(cx, |root, window, cx| {
                    root.screen = build(window, cx);
                    cx.notify();
                });
            }
        }
    }

    fn prepare(&self, cx: &mut App) -> bool {
        if let Err(e) = init(cx) {
            eprintln!("{TITLE} could not start: {e:#}");
            cx.quit();
            return false;
        }
        appearance::load(&self.home, cx);
        appearance::read_reduce_motion(cx);
        let (place, home) = (self.place.clone(), self.home.clone());
        cx.on_app_quit(move |_| {
            place.write(&home);
            async {}
        })
        .detach();
        true
    }
}

/// An alert with nothing behind it, after which the app quits.
fn fail(title: &'static str, detail: String, cx: &mut App) {
    let options = window_options(cx);
    let shown = cx.open_window(options, |_, cx| cx.new(|_| gpui::Empty));
    cx.spawn(async move |cx| {
        let answer = match shown.await {
            Ok(window) => window
                .update(cx, |_, window, cx| {
                    window.prompt(PromptLevel::Critical, title, Some(&detail), &["Quit"], cx)
                })
                .ok(),
            Err(_) => {
                eprintln!("{title}: {detail}");
                None
            }
        };
        if let Some(answer) = answer {
            let _ = answer.await;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// The server in use and where it says it has gone.
type Connected = Rc<RefCell<Option<Arc<Server>>>>;

async fn connect(
    home: PathBuf,
    crashed: mpsc::Sender<String>,
    cx: &mut AsyncApp,
) -> Result<Arc<Server>, String> {
    cx.background_executor()
        .spawn(async move {
            Server::connect(&home, &server::binary(), server::login_env, move |why| {
                let _ = crashed.send(why);
            })
            .map(Arc::new)
        })
        .await
}

/// Says the server has gone and asks what to do. False means quit.
async fn ask_restart(shell: &Shell, why: &str, cx: &mut AsyncApp) -> bool {
    cx.update(|cx| shell.raise(cx));
    // A window that has just opened is not there until the next turn.
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let answer = cx.update(|cx| {
        let window = *cx.windows().first()?;
        window
            .update(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Critical,
                    "The server stopped",
                    Some(why),
                    &["Restart the server", "Quit"],
                    cx,
                )
            })
            .ok()
    });
    match answer {
        Some(answer) => answer.await == Ok(0),
        None => false,
    }
}

/// Runs for as long as the app: raises the window on a second launch and
/// recovers from the loss of the server.
async fn watch(
    shell: Shell,
    connected: Connected,
    shown: mpsc::Receiver<()>,
    crashed: (mpsc::Sender<String>, mpsc::Receiver<String>),
    cx: &mut AsyncApp,
) {
    let (mut ticks, mut misses) = (0u32, 0);
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        ticks = ticks.wrapping_add(1);
        if shown.try_iter().count() > 0 {
            cx.update(|cx| shell.raise(cx));
        }
        let Some(server) = connected.borrow().clone() else {
            continue;
        };
        let mut lost = crashed.1.try_recv().ok();
        if !server.owned() && ticks % PROBE_EVERY == 0 {
            let (url, home) = (server.url.clone(), shell.home.clone());
            // A service that restarted has written a new address.
            let (there, moved) = cx
                .background_executor()
                .spawn(async move {
                    let there = server::reachable(&url);
                    let moved = !there && server::running(&home).is_some_and(|now| now != url);
                    (there, moved)
                })
                .await;
            misses = if there { 0 } else { misses + 1 };
            if moved && let Ok(next) = connect(shell.home.clone(), crashed.0.clone(), cx).await {
                *connected.borrow_mut() = Some(next);
                misses = 0;
                cx.update(|cx| shell.rebuild(cx));
                continue;
            }
            // One slow answer, as just after waking, is not a loss.
            if misses >= 3 {
                lost = Some("The server no longer answers.".into());
            }
        }
        let Some(mut why) = lost else { continue };
        loop {
            if !ask_restart(&shell, &why, cx).await {
                cx.update(|cx| cx.quit());
                return;
            }
            match connect(shell.home.clone(), crashed.0.clone(), cx).await {
                Ok(next) => {
                    *connected.borrow_mut() = Some(next);
                    misses = 0;
                    cx.update(|cx| shell.rebuild(cx));
                    break;
                }
                Err(e) => why = e,
            }
        }
    }
}

struct Claimed {
    home: PathBuf,
    shown: mpsc::Receiver<()>,
}

/// None when another instance has been told to show itself.
fn claim() -> anyhow::Result<Option<Claimed>> {
    let home = server::home();
    Ok(match instance::claim(&home)? {
        instance::Instance::First(shown) => {
            crash::install(&home, std::env::current_exe().ok());
            Some(Claimed { home, shown })
        }
        instance::Instance::Second => None,
    })
}

fn application(shell: &Shell) -> gpui::Application {
    let application = gpui_platform::application().with_assets(ui::Assets);
    let shell = shell.clone();
    application.on_reopen(move |cx| shell.raise(cx));
    application
}

/// Set to make a debug build panic after its first frame, to see what a crash does.
#[cfg(debug_assertions)]
const PANIC: &str = "QUECTO_HARNESS_PANIC";

fn restart(exe: &std::path::Path) -> std::io::Result<std::process::Child> {
    let mut command = std::process::Command::new(exe);
    #[cfg(debug_assertions)]
    command.env_remove(PANIC);
    command.spawn()
}

/// Waits to see whether the app at `pid` outlives its panic, and if it does
/// not, says so and offers to start it again.
pub fn report_crash(pid: i32, log: &str) -> anyhow::Result<()> {
    // SAFETY: signal 0 only asks whether the process is there.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    for _ in 0..30 {
        if !alive() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if alive() {
        return Ok(());
    }
    let detail = format!("Details were written to {log}");
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx: &mut App| {
            if let Err(e) = init(cx) {
                eprintln!("{TITLE} stopped: {detail} ({e:#})");
                return cx.quit();
            }
            let options = window_options(cx);
            let shown = cx.open_window(options, |_, cx| cx.new(|_| gpui::Empty));
            cx.activate(true);
            cx.spawn(async move |cx| {
                let answer = match shown.await {
                    Ok(window) => window
                        .update(cx, |_, window, cx| {
                            window.prompt(
                                PromptLevel::Critical,
                                &format!("{TITLE} stopped"),
                                Some(&detail),
                                &["Restart", "Quit"],
                                cx,
                            )
                        })
                        .ok(),
                    Err(_) => None,
                };
                if let Some(answer) = answer
                    && answer.await == Ok(0)
                    && let Ok(exe) = std::env::current_exe()
                    && let Err(e) = restart(&exe)
                {
                    eprintln!("Could not start {TITLE} again: {e}");
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}

/// Puts the state folder in the environment, for what only reads it there.
fn name_state_folder() {
    let home = server::home();
    // SAFETY: called first in `run`, before another thread exists.
    unsafe { std::env::set_var("QUECTO_HARNESS_HOME", home) };
}

/// Runs the app against a server until it quits.
pub fn run(screen: Screen) -> anyhow::Result<()> {
    name_state_folder();
    let Some(Claimed { home, shown }) = claim()? else {
        return Ok(());
    };
    let connected: Connected = Rc::default();
    let current = connected.clone();
    let shell = Shell {
        build: Rc::new(move |window, cx| {
            let server = current.borrow().clone().expect("a window needs a server");
            screen(server, window, cx)
        }),
        home,
        place: Place::default(),
    };
    let app = gpui_platform::application().with_assets(ui::Assets);
    let (reopen, ready) = (shell.clone(), connected.clone());
    app.on_reopen(move |cx| {
        if ready.borrow().is_some() {
            reopen.raise(cx);
        }
    });
    app.run(move |cx: &mut App| {
        if !shell.prepare(cx) {
            return;
        }
        let quitting = connected.clone();
        cx.on_app_quit(move |_| {
            // The server finishes its turns and ends after this process has gone.
            if let Some(server) = quitting.borrow().as_ref() {
                server.release();
            }
            async {}
        })
        .detach();
        cx.spawn(async move |cx| {
            let crashed = mpsc::channel();
            match connect(shell.home.clone(), crashed.0.clone(), cx).await {
                Ok(server) => *connected.borrow_mut() = Some(server),
                Err(why) => {
                    cx.update(|cx| fail("Quecto Harness could not start", why, cx));
                    return;
                }
            }
            cx.update(|cx| shell.raise(cx));
            watch(shell, connected, shown, crashed, cx).await;
        })
        .detach();
    });
    Ok(())
}

/// Runs the app with no server, for screens fed by something else.
pub fn run_offline(screen: Offline) -> anyhow::Result<()> {
    let Some(Claimed { home, shown }) = claim()? else {
        return Ok(());
    };
    let shell = Shell {
        build: screen,
        home,
        place: Place::default(),
    };
    application(&shell).run(move |cx: &mut App| {
        if !shell.prepare(cx) {
            return;
        }
        shell.raise(cx);
        cx.spawn(async move |cx| {
            watch(shell, Rc::default(), shown, mpsc::channel(), cx).await;
        })
        .detach();
    });
    Ok(())
}

#[cfg(all(test, feature = "shot"))]
mod recovery_tests;
