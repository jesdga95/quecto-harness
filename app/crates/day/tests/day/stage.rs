//! The assembled app in a window nobody sees, a hand on its mouse and
//! keyboard, and eyes on what it painted.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use client::{TranscriptItem as Item, TurnStatus};
use futures::executor::block_on;
use gpui::{
    App, Bounds, ClipboardItem, ExternalPaths, FileDropEvent, HeadlessAppContext, Keystroke,
    MouseButton, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Window, point, px, size,
};
use serde_json::Value;
use state::Store;
use testkit::headless::{self, Hidden, at, down, up};

use crate::world::World;

pub struct Stage {
    pub world: World,
    pub store: Store,
    app: Option<Hidden>,
    shots: PathBuf,
    size: (f32, f32),
    /// Every toast shown, in order, and how many have been looked at.
    pub toasts: Vec<(u64, String)>,
    /// Words of the toasts a journey was meant to cause.
    meant: Vec<String>,
    pub failures: Vec<String>,
    taken: usize,
    part: String,
}

fn open(world: &World, size: (f32, f32)) -> (Hidden, Store) {
    let mut cx = headless::app();
    cx.allow_parking();
    cx.update(|cx| {
        shell::init(cx).expect("the fonts and theme load");
        shell::appearance::load(&world.home, cx);
        app::init(cx);
    });
    let mut held = None;
    let client = world.app_client();
    let prefs = world.home.join("app.json");
    let mut app = Hidden::open(cx, size, |window, cx| {
        let store = Store::new(client, Some(prefs), cx);
        held = Some(store.clone());
        app::assemble(store, window, cx).into()
    });
    app.with(|w, _| w.activate_window());
    (app, held.expect("opened"))
}

impl Stage {
    pub fn open(world: World, part: &str) -> Stage {
        let shots = PathBuf::from(std::env::var_os("DAY_OUT").expect("DAY_OUT")).join(part);
        std::fs::create_dir_all(&shots).expect("a folder for pictures");
        let size = (1280.0, 860.0);
        let (app, store) = open(&world, size);
        let mut stage = Stage {
            world,
            store,
            app: Some(app),
            shots,
            size,
            toasts: Vec::new(),
            meant: Vec::new(),
            failures: Vec::new(),
            taken: 0,
            part: part.into(),
        };
        stage.until("the server's state", |s, cx| s.app.read(cx).ready);
        stage.rest();
        stage
    }

    /// Presses the cross in a dialog's corner and waits for it to go.
    pub fn close(&mut self) {
        self.until_named("dialog.root");
        let (_, dialog) = self.find("dialog.root").expect("an open dialog");
        let at = point(dialog.right() - px(27.0), dialog.top() + px(27.0));
        self.press_at(at, MouseButton::Left);
        self.until_seen("the dialog closes", |s| !s.has("dialog.root"));
    }

    /// Builds the screen again over the server's present address, as the app
    /// does once its server has come back.
    pub fn rebuild(&mut self) {
        let client = self.world.app_client();
        let prefs = self.world.home.join("app.json");
        let mut held = None;
        self.app.as_mut().expect("open").replace(|window, cx| {
            ui::dismiss_connection_toasts(cx);
            let store = Store::new(client, Some(prefs), cx);
            held = Some(store.clone());
            app::assemble(store, window, cx).into()
        });
        self.store = held.expect("built");
        self.until("the server's state", |s, cx| s.app.read(cx).ready);
        self.rest();
    }

    /// Closes the window and ends the app, leaving the server.
    pub fn quit(&mut self) {
        if let Some(app) = self.app.take() {
            app.close();
        }
        // The old store goes with the app that made it.
        self.toasts.clear();
    }

    /// Opens the app again over the same state folder.
    pub fn reopen(&mut self) {
        self.quit();
        let (app, store) = open(&self.world, self.size);
        self.app = Some(app);
        std::mem::forget(std::mem::replace(&mut self.store, store));
        self.until("the server's state again", |s, cx| s.app.read(cx).ready);
        self.rest();
    }

    fn app(&mut self) -> &mut Hidden {
        self.app.as_mut().expect("the app is open")
    }

    pub fn cx(&mut self) -> &mut HeadlessAppContext {
        &mut self.app().cx
    }

    pub fn window<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.app().with(f)
    }

    pub fn read<R>(&mut self, f: impl FnOnce(&Store, &App) -> R) -> R {
        let store = self.store.clone();
        self.cx().update(|cx| f(&store, cx))
    }

    // Time.

    /// One step of the app's clock. Only what asked to be drawn is drawn.
    pub fn step(&mut self) {
        self.cx().advance_clock(Duration::from_millis(32));
        self.cx().run_until_parked();
        self.window(|w, cx| {
            w.simulate_next_frame(cx);
        });
        self.cx().run_until_parked();
        let shown: Vec<(u64, String)> = self.read(|s, cx| {
            let toasts = &s.toasts.read(cx).items;
            toasts
                .iter()
                .map(|t| (t.id, format!("{:?}: {}", t.kind, t.text)))
                .collect()
        });
        for toast in shown {
            if !self.toasts.contains(&toast) {
                self.toasts.push(toast);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    /// Long enough for a transition to end and a card to take its place.
    pub fn rest(&mut self) {
        for _ in 0..14 {
            self.step();
        }
    }

    pub fn wait(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.step();
        }
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&Store, &App) -> bool) {
        self.until_seen(what, |s| s.read(|store, cx| done(store, cx)));
    }

    pub fn until_seen(&mut self, what: &str, mut done: impl FnMut(&mut Stage) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            self.step();
            if done(self) {
                return;
            }
            if Instant::now() > end {
                panic!("never: {what}\n{}", self.describe());
            }
        }
    }

    pub fn until_text(&mut self, text: &str) {
        self.until_seen(&format!("the words {text:?} on screen"), |s| s.sees(text));
    }

    pub fn until_named(&mut self, name: &str) {
        self.until_seen(&format!("{name} on screen"), |s| s.has(name));
    }

    pub fn idle(&mut self) {
        self.until("the turn ends", |s, cx| {
            let s = s.session.read(cx);
            s.status == TurnStatus::Idle && !s.id.is_empty()
        });
        self.wait(120);
        // An ended command or a queued message may have started another turn.
        self.until("the turn ends", |s, cx| {
            s.session.read(cx).status == TurnStatus::Idle
        });
        self.rest();
    }

    // Eyes.

    /// The lines painted, those off the window left out.
    pub fn lines(&mut self) -> Vec<(String, Point<Pixels>, Pixels)> {
        let (w, h) = self.size;
        let all = self.window(|w, _| w.painted_text());
        all.into_iter()
            .filter(|(_, at, wide)| {
                at.y > px(0.0) && at.y < px(h) && at.x < px(w) && at.x + *wide > px(0.0)
            })
            .collect()
    }

    pub fn screen(&mut self) -> String {
        let lines: Vec<String> = self.lines().into_iter().map(|l| l.0).collect();
        lines.join("\n")
    }

    /// Whether the words are on screen, however they wrap.
    pub fn sees(&mut self, text: &str) -> bool {
        let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        squash(&self.screen()).contains(&squash(text))
    }

    pub fn names(&mut self) -> Vec<(String, Bounds<Pixels>)> {
        self.app().names()
    }

    /// The last element of that name, which is the one on top. A name ending
    /// in `*` takes the first that starts so, and one in `**` the last.
    pub fn find(&mut self, name: &str) -> Option<(String, Bounds<Pixels>)> {
        let all = self.names();
        if let Some(start) = name.strip_suffix("**") {
            return all.into_iter().rfind(|(n, _)| n.starts_with(start));
        }
        match name.strip_suffix('*') {
            Some(start) => all.into_iter().find(|(n, _)| n.starts_with(start)),
            None => all.into_iter().rfind(|(n, _)| n == name),
        }
    }

    pub fn has(&mut self, name: &str) -> bool {
        self.find(name).is_some()
    }

    pub fn items(&mut self) -> Vec<Item> {
        self.read(|s, cx| s.session.read(cx).items.clone())
    }

    pub fn session(&mut self) -> String {
        self.read(|s, cx| s.session.read(cx).id.clone())
    }

    pub fn status(&mut self) -> TurnStatus {
        self.read(|s, cx| s.session.read(cx).status)
    }

    pub fn describe(&mut self) -> String {
        self.shot("stuck");
        let mut names: Vec<String> = self.names().into_iter().map(|n| n.0).collect();
        names.dedup();
        let items: Vec<String> = self
            .items()
            .iter()
            .map(|i| {
                let text = serde_json::to_string(i).unwrap_or_default();
                format!("  {}", text.chars().take(260).collect::<String>())
            })
            .collect();
        let status = self.status();
        let screen = self.screen();
        format!(
            "status {status:?}, toasts {:?}\nitems\n{}\nnames {names:?}\nscreen\n{}\nmodel {:?}",
            self.toasts,
            items.join("\n"),
            screen,
            self.world.model.problems(),
        )
    }

    pub fn shot(&mut self, name: &str) {
        self.taken += 1;
        let file = self.shots.join(format!("{:02}-{name}.png", self.taken));
        self.app().shot(Some(&file));
    }

    // Hands.

    fn send(&mut self, event: PlatformInput) {
        self.app().send(event);
        self.step();
    }

    pub fn point_at(&mut self, position: Point<Pixels>) {
        self.send(at(position, None));
    }

    pub fn press_at(&mut self, position: Point<Pixels>, button: MouseButton) {
        for event in headless::click(position, button) {
            self.send(event);
        }
        self.rest();
    }

    fn place(&mut self, name: &str) -> Point<Pixels> {
        self.rest();
        let Some((_, bounds)) = self.find(name) else {
            panic!("nothing is named {name}\n{}", self.describe());
        };
        let at = bounds.center();
        let (w, h) = self.size;
        assert!(
            at.x > px(0.0) && at.y > px(0.0) && at.x < px(w) && at.y < px(h),
            "{name} is off the window at {at:?}\n{}",
            self.describe()
        );
        at
    }

    /// Scrolls the dialog's pane until the field is in it.
    fn reveal(&mut self, name: &str) {
        let bodies = self
            .names()
            .into_iter()
            .filter(|(n, _)| n.ends_with("body"));
        for (_, pane) in bodies.collect::<Vec<_>>() {
            for _ in 0..12 {
                let Some((_, field)) = self.find(name) else {
                    return;
                };
                // The footer's buttons are under the pane and never move.
                let fixed = ["save", "test", "delete", "run", "add"];
                let away = field.left() < pane.left() || field.right() > pane.right();
                if away || fixed.iter().any(|f| name.ends_with(f)) {
                    break;
                }
                let below = if field.top() < pane.top() {
                    field.top() - pane.top()
                } else {
                    (field.bottom() - pane.bottom()).max(px(0.0))
                };
                if below == px(0.0) {
                    break;
                }
                let position = pane.center();
                self.send(PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.0), -below - px(20.0 * below.signum()))),
                    ..Default::default()
                }));
                self.rest();
            }
        }
    }

    pub fn click(&mut self, name: &str) {
        self.reveal(name);
        let at = self.place(name);
        self.press_at(at, MouseButton::Left);
    }

    pub fn right_click(&mut self, name: &str) {
        let at = self.place(name);
        self.press_at(at, MouseButton::Right);
        // Two fingers on a trackpad also report a scroll that goes nowhere.
        self.send(PlatformInput::Scroll(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(Point::default()),
            ..Default::default()
        }));
        self.rest();
    }

    pub fn hover(&mut self, name: &str) {
        let at = self.place(name);
        self.point_at(at);
        self.rest();
    }

    /// Presses at one place, moves in steps and lets go at another.
    pub fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        let button = MouseButton::Left;
        self.point_at(from);
        self.send(down(from, button));
        for i in 1..=8 {
            self.send(at(from + (to - from) * (i as f32 / 8.0), Some(button)));
        }
        self.send(up(to, button));
        self.rest();
    }

    /// Both ends of the painted line that holds the words.
    pub fn line_of(&mut self, text: &str) -> (Point<Pixels>, Point<Pixels>) {
        let Some((_, at, wide)) = self.lines().into_iter().rfind(|(t, ..)| t.contains(text)) else {
            panic!("the words {text:?} are not on screen\n{}", self.describe());
        };
        let y = at.y - px(4.0);
        (point(at.x, y), point(at.x + wide, y))
    }

    /// Clicks the middle of the last line painted that holds the words.
    pub fn click_text(&mut self, text: &str) {
        self.rest();
        let Some((_, at, wide)) = self.lines().into_iter().rfind(|(t, ..)| t.contains(text)) else {
            panic!("the words {text:?} are not on screen\n{}", self.describe());
        };
        self.press_at(point(at.x + wide / 2.0, at.y - px(4.0)), MouseButton::Left);
    }

    pub fn scroll(&mut self, name: &str, by: f32) {
        let position = self.place(name);
        self.point_at(position);
        self.send(PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
            ..Default::default()
        }));
        self.rest();
    }

    pub fn key(&mut self, keys: &str) {
        for one in keys.split(' ') {
            let key = Keystroke::parse_with_os(one, gpui::OperatingSystem::Mac)
                .unwrap_or_else(|e| panic!("key {one}: {e}"));
            self.app().key(key);
            self.step();
        }
        self.rest();
    }

    /// Types into whatever holds the caret.
    pub fn write(&mut self, text: &str) {
        for c in text.chars() {
            self.app().key(headless::typed(c));
        }
        self.rest();
    }

    pub fn fill(&mut self, name: &str, text: &str) {
        self.click(name);
        self.key("cmd-a");
        self.key("backspace");
        self.write(text);
    }

    pub fn paste(&mut self, item: ClipboardItem) {
        self.cx().update(|cx| cx.write_to_clipboard(item));
        self.key("cmd-v");
    }

    /// Puts words on the clipboard, chooses a menu item and says whether a PNG
    /// took their place.
    pub fn copies_a_png(&mut self, item: &str) -> bool {
        let words = ClipboardItem::new_string("before".into());
        self.cx().update(|cx| cx.write_to_clipboard(words));
        self.click_text(item);
        self.wait(400);
        let held = self.cx().update(|cx| cx.read_from_clipboard());
        held.is_some_and(|held| {
            held.entries().iter().any(|e| {
                matches!(e, gpui::ClipboardEntry::Image(i) if i.bytes().starts_with(b"\x89PNG"))
            })
        })
    }

    pub fn clipboard(&mut self) -> String {
        self.cx()
            .update(|cx| cx.read_from_clipboard())
            .and_then(|i| i.text())
            .unwrap_or_default()
    }

    pub fn drop_files(&mut self, name: &str, paths: &[&Path]) {
        let position = self.place(name);
        let paths = ExternalPaths(paths.iter().map(|p| p.to_path_buf()).collect());
        self.send(PlatformInput::FileDrop(FileDropEvent::Entered {
            position,
            paths,
        }));
        self.send(PlatformInput::FileDrop(FileDropEvent::Pending { position }));
        self.send(PlatformInput::FileDrop(FileDropEvent::Submit { position }));
        self.rest();
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        self.size = (w, h);
        self.window(|window, cx| {
            window.resize(size(px(w), px(h)));
            window.bounds_changed(cx);
        });
        self.rest();
        self.rest();
    }

    /// Writes a message and sends it with Enter.
    pub fn say(&mut self, text: &str) {
        self.click("composer.input");
        self.write(text);
        self.key("enter");
    }

    /// Says something and waits for the turn to end.
    pub fn ask(&mut self, text: &str) {
        let before = self.world.model.asked();
        self.say(text);
        self.until_seen("the model is asked", |s| s.world.model.asked() > before);
        self.idle();
    }

    // Judgement.

    pub fn check(&mut self, ok: bool, what: &str) {
        if !ok {
            self.shot("wrong");
            self.failures.push(what.to_owned());
            println!("  wrong: {what}");
        }
    }

    pub fn same(&mut self, got: impl std::fmt::Debug, want: impl std::fmt::Debug, what: &str) {
        let (got, want) = (format!("{got:?}"), format!("{want:?}"));
        self.check(got == want, &format!("{what}: got {got}, want {want}"));
    }

    /// Words of a reply go on appearing for a moment after its turn has ended.
    pub fn expect_text(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(2);
        let mut ok = self.sees(text);
        while !ok && Instant::now() < end {
            self.step();
            ok = self.sees(text);
        }
        self.check(ok, &format!("the words {text:?} are not on screen"));
    }

    pub fn expect_no_text(&mut self, text: &str) {
        let ok = !self.sees(text);
        self.check(ok, &format!("the words {text:?} are still on screen"));
    }

    /// Takes a toast that was meant to show off the list.
    pub fn expect_toast(&mut self, text: &str) {
        if self.toasts.iter().any(|(_, t)| t.contains(text)) {
            self.meant.push(text.to_owned());
        } else {
            let shown = format!("{:?}", self.toasts);
            self.check(false, &format!("no toast said {text:?}, only {shown}"));
        }
    }

    /// After a journey: the open conversation against the server's answer and
    /// the log on disk, a full redraw against what was on screen, and no error
    /// nobody expected.
    pub fn agree(&mut self) {
        // The last words of a reply are still coming in when its turn ends.
        self.wait(700);
        let id = self.session();
        if !id.is_empty() && self.world.server.is_some() {
            let client = self.world.client();
            // The list holds the title; a session alone is named by its first words.
            let project = self.read(|s, cx| s.app.read(cx).project_path.clone());
            if let Err(e) = block_on(client.list_sessions(&project)) {
                self.check(false, &format!("the sessions cannot be listed: {e:?}"));
            }
            match block_on(client.get_session(&id)) {
                Ok(fresh) => self.compare(&id, fresh),
                Err(e) => self.check(false, &format!("the open session cannot be read: {e:?}")),
            }
        }
        let before = self.steady();
        self.window(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
        let after = self.steady();
        if before != after {
            let gone: Vec<&String> = before.iter().filter(|l| !after.contains(l)).collect();
            let new: Vec<&String> = after.iter().filter(|l| !before.contains(l)).collect();
            if !gone.is_empty() || !new.is_empty() {
                let what = format!("a redraw changed the screen: {gone:?} became {new:?}");
                self.check(false, &what);
            }
        }
        let loud: Vec<String> = std::mem::take(&mut self.toasts)
            .into_iter()
            .map(|t| t.1)
            .filter(|t| !self.meant.iter().any(|m| t.contains(m)))
            .filter(|t| {
                ["Error", "Warn", "Connection"]
                    .iter()
                    .any(|k| t.starts_with(k))
            })
            .collect();
        self.check(loud.is_empty(), &format!("unexpected toasts {loud:?}"));
        let (error, connected) = self.read(|s, cx| {
            let a = s.app.read(cx);
            (a.error.clone(), a.connected)
        });
        self.check(connected, "the app thinks the server is gone");
        let meant = std::mem::take(&mut self.meant);
        let fine = error.is_empty() || meant.iter().any(|m| error.contains(m));
        self.check(fine, &format!("the error bar says {error:?}"));
        let log = self.world.file("server.log");
        let bad = log
            .lines()
            .find(|l| l.contains("panic") || l.contains("fatal error"));
        if let Some(line) = bad {
            self.check(false, &format!("the server said {line:?}"));
        }
        let problems = self.world.model.problems();
        self.check(problems.is_empty(), &format!("the model: {problems:?}"));
    }

    /// What is painted, without what tells the time.
    fn steady(&mut self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .lines()
            .into_iter()
            .map(|l| l.0)
            .filter(|l| !l.contains(" ago") && !l.ends_with('s') && !l.contains("just now"))
            .collect();
        lines.sort();
        lines
    }

    fn compare(&mut self, id: &str, fresh: client::Transcript) {
        let here = rows(&self.items());
        let there = rows(&fresh.items);
        if here != there {
            let at = here.iter().zip(&there).position(|(a, b)| a != b);
            let at = at.unwrap_or(here.len().min(there.len()));
            let (a, b) = (here.get(at), there.get(at));
            let what = format!(
                "row {at} of {} here and {} on the server differs:\n    app    {}\n    server {}",
                here.len(),
                there.len(),
                a.map_or("none".into(), Value::to_string),
                b.map_or("none".into(), Value::to_string)
            );
            self.check(false, &what);
        }
        let (title, todos, mode, steers) = self.read(|s, cx| {
            let app = s.app.read(cx);
            let session = s.session.read(cx);
            let title = app
                .sessions
                .values()
                .flatten()
                .find(|x| x.id == session.id)
                .map(|x| x.title.clone());
            (
                title,
                format!("{:?}", session.todos),
                format!("{:?}", session.work_mode),
                session.steers.len(),
            )
        });
        if let Some(title) = title {
            self.same(
                title,
                fresh.session.title.clone(),
                "the title in the sidebar",
            );
        }
        self.same(todos, format!("{:?}", fresh.todos), "the todo list");
        self.same(mode, format!("{:?}", fresh.mode), "the mode");
        self.same(steers, fresh.steers.len(), "the queue");
        // Every message and reply is in the log on disk.
        let log: String = self
            .world
            .log(id)
            .iter()
            .flat_map(strings)
            .collect::<Vec<_>>()
            .join("\n");
        self.check(!log.is_empty(), "the session has no log on disk");
        for item in self.items() {
            let text = match &item {
                Item::User(u) => u.text.clone(),
                Item::Assistant(a) => a.text.clone(),
                Item::Reasoning(r) => r.text.clone(),
                _ => continue,
            };
            let held = log.contains(text.trim());
            let head: String = text.chars().take(60).collect();
            self.check(held, &format!("not in the log on disk: {head:?}"));
        }
    }

    pub fn journey(&mut self, name: &str, play: impl FnOnce(&mut Stage)) {
        let start = Instant::now();
        let before = self.failures.len();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            play(self);
            self.agree();
        }));
        if let Err(why) = done {
            let why = why
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| why.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            self.failures.push(why);
            // What is still open would stop the next journey as well.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.key("escape");
                self.key("escape");
                for _ in 0..3 {
                    if self.has("confirm.confirm") {
                        self.click("confirm.confirm");
                    } else if self.has("dialog.root") {
                        self.key("escape");
                    }
                }
            }));
        }
        let bad = self.failures[before..].to_vec();
        let took = start.elapsed().as_secs_f32();
        if bad.is_empty() {
            println!("PASS {}: {name} ({took:.1} s)", self.part);
        } else {
            println!("FAIL {}: {name} ({took:.1} s)", self.part);
            for line in bad {
                println!("  - {line}");
            }
        }
    }
}

/// Every string in a JSON value.
fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().flat_map(strings).collect(),
        Value::Object(o) => o.values().flat_map(strings).collect(),
        _ => Vec::new(),
    }
}

/// The rows without the ids and clocks each side makes for itself.
fn rows(items: &[Item]) -> Vec<Value> {
    fn strip(v: &mut Value) {
        if let Value::Object(o) = v {
            for key in [
                "id",
                "at",
                "streaming",
                "open",
                "startedAt",
                "ranMs",
                "cost",
            ] {
                o.remove(key);
            }
            // Known only while the call runs.
            o.remove("writing");
            if o.get("running") != Some(&Value::Bool(true)) {
                o.remove("timeoutS");
                o.remove("askIndex");
            }
            // An answered card keeps only what it asked.
            if o.get("outcome").is_some_and(|v| !v.is_null()) {
                o.remove("prefix");
                o.remove("description");
            }
        }
    }
    // A failed request that was tried again shows while the turn is watched and
    // is gone when it is read again.
    // So does the error of a turn that failed, which no session stores.
    let passing = |i: &&Item| match i {
        Item::Status(s) => s.text.contains("Trying again"),
        i => i.kind() == "error",
    };
    items
        .iter()
        .filter(|i| !passing(i))
        .map(|i| {
            let mut v = serde_json::to_value(i).unwrap_or_default();
            strip(&mut v);
            v
        })
        .collect()
}
