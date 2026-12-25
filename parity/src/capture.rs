//! Draws a fixture offscreen with GPUI's Metal renderer, applies the
//! scenario's actions, and writes the picture and its layout.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use gpui::{
    AnyView, AnyWindowHandle, AppContext as _, Context as ViewContext, HeadlessAppContext,
    IntoElement, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PlatformInput, Point, Render, ScrollDelta, ScrollEvent, Styled, Window, div,
    point, px, size,
};
use serde_json::Value;

use crate::dump::{Dump, Line, Mark};
use crate::screen::{Fixture, Screen};

/// Long enough to finish every finite animation, and a whole number of periods
/// of the endless ones (1.2 s, 1.8 s, 30 s and 38 s), which so rest at their start.
const SETTLE: Duration = Duration::from_millis(1_710_000);
/// Longer than the fade between two sets of colours.
const FADE: Duration = Duration::from_millis(1200);
/// The server time the reference lets pass after loading and after each action.
/// Long enough for a toast to arrive and too short for it to leave.
const TOAST: Duration = Duration::from_millis(1_500);
/// Short of the time a copy button keeps its tick.
const COPIED: Duration = Duration::from_millis(1_000);
const ANSWERS: Duration = Duration::from_millis(80);

struct Root(AnyView);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut ViewContext<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

struct Stage<'a> {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    screen: &'a dyn Screen,
    view: AnyView,
    size: (f32, f32),
}

impl Stage<'_> {
    fn draw(&mut self) -> Result<()> {
        self.cx.run_until_parked();
        self.cx.update_window(self.window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })?;
        self.cx.run_until_parked();
        Ok(())
    }

    fn advance(&mut self, by: Duration) -> Result<()> {
        self.cx.advance_clock(by);
        self.draw()
    }

    fn serve(&mut self, by: Duration) -> Result<()> {
        let (screen, view) = (self.screen, self.view.clone());
        self.cx.update_window(self.window, |_, window, cx| {
            screen.advance(&view, by, window, cx)
        })?;
        self.draw()
    }

    fn bounds(&mut self, name: &str) -> Result<Vec<(String, [f32; 4])>> {
        let all = self
            .cx
            .update_window(self.window, |_, window, _| window.debug_bounds_all())?;
        let round = |v: gpui::Pixels| (f32::from(v) * 10_000.0).round() / 10_000.0;
        Ok(all
            .into_iter()
            .filter(|(n, _)| name.is_empty() || n == name)
            .map(|(n, b)| {
                (
                    n,
                    [
                        round(b.origin.x),
                        round(b.origin.y),
                        round(b.size.width),
                        round(b.size.height),
                    ],
                )
            })
            .collect())
    }

    fn centre(&mut self, name: &str) -> Result<Point<gpui::Pixels>> {
        let (_, [x, y, w, h]) = self
            .bounds(name)?
            .into_iter()
            .next()
            .with_context(|| format!("No element named {name}"))?;
        Ok(point(px(x + w / 2.0), px(y + h / 2.0)))
    }

    fn send(&mut self, event: PlatformInput) -> Result<()> {
        self.cx.update_window(self.window, |_, window, cx| {
            window.dispatch_event(event, cx);
        })?;
        self.draw()
    }

    fn move_to(
        &mut self,
        position: Point<gpui::Pixels>,
        pressed_button: Option<MouseButton>,
    ) -> Result<()> {
        self.send(PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button,
            modifiers: Modifiers::default(),
        }))
    }

    fn button(
        &mut self,
        position: Point<gpui::Pixels>,
        button: MouseButton,
        click_count: usize,
        down: bool,
    ) -> Result<()> {
        let modifiers = Modifiers::default();
        self.send(if down {
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button,
                modifiers,
                click_count,
                first_mouse: false,
            })
        } else {
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button,
                modifiers,
                click_count,
            })
        })
    }

    fn click(&mut self, name: &str, button: MouseButton, times: usize) -> Result<()> {
        let at = self.centre(name)?;
        // The reference's driver reaches nothing outside the window, where a
        // click here would close whatever is open.
        let (w, h) = self.size;
        if f32::from(at.x) >= w || f32::from(at.y) >= h || at.x < px(0.0) || at.y < px(0.0) {
            return Ok(());
        }
        self.move_to(at, None)?;
        for n in 1..=times {
            self.button(at, button, n, true)?;
            self.button(at, button, n, false)?;
        }
        Ok(())
    }

    fn wheel_up(&mut self, name: &str) -> Result<()> {
        let at = self.centre(name)?;
        self.move_to(at, None)?;
        self.send(PlatformInput::Scroll(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(gpui::point(px(0.0), px(1.0e6))),
            ..Default::default()
        }))
    }

    fn key(&mut self, source: &str, typed: Option<String>) -> Result<()> {
        let mut keystroke = Keystroke::parse_with_os(source, gpui::OperatingSystem::Mac)
            .map_err(|e| anyhow::anyhow!("key {source}: {e}"))?;
        if typed.is_some() {
            keystroke.key_char = typed;
        }
        self.cx.update_window(self.window, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        })?;
        self.draw()
    }

    fn act(&mut self, action: &Value) -> Result<()> {
        let (verb, value) = action
            .as_object()
            .and_then(|o| o.iter().find(|(k, _)| *k != "to"))
            .context("An action has one verb")?;
        let name = value.as_str().unwrap_or_default();
        match verb.as_str() {
            "click" => self.click(name, MouseButton::Left, 1)?,
            "right_click" => self.click(name, MouseButton::Right, 1)?,
            "double_click" => self.click(name, MouseButton::Left, 2)?,
            "hover" => {
                let at = self.centre(name)?;
                self.move_to(at, None)?;
            }
            "type" => {
                for c in name.chars() {
                    match c {
                        '\n' => self.key("shift-enter", None)?,
                        ' ' => self.key("space", Some(" ".into()))?,
                        c => self.key(&c.to_lowercase().to_string(), Some(c.to_string()))?,
                    }
                }
            }
            "key" => self.key(&name.replace('+', "-").to_lowercase(), None)?,
            "scroll" => {
                let to = action.get("to").cloned().unwrap_or_default();
                // Scrolling up is the wheel, as a person does it, so no screen needs a hook.
                if to.as_str() == Some("top") {
                    self.wheel_up(name)?;
                }
                let (screen, view) = (self.screen, self.view.clone());
                self.cx.update_window(self.window, |_, window, cx| {
                    screen.scroll_to(&view, name, &to, window, cx)
                })?;
                self.draw()?;
            }
            "emit" => {
                let session = value["session"].as_str().unwrap_or_default().to_string();
                let (screen, view, frame) =
                    (self.screen, self.view.clone(), value["frame"].clone());
                self.cx.update_window(self.window, |_, window, cx| {
                    screen.emit(&view, &session, &frame, window, cx)
                })?;
                self.draw()?;
            }
            "wait" => {
                let by = Duration::from_millis(value.as_u64().unwrap_or(0));
                self.serve(by)?;
                self.advance(by)?;
            }
            other => bail!("Unknown action {other}"),
        }
        self.serve(ANSWERS)
    }
}

/// Writes `<name>.png` and `<name>.json` into `dir`.
pub fn take(screen: &dyn Screen, fixture: &Fixture, dir: &Path) -> Result<()> {
    let _slot = crate::slot::capture()?;
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text_system,
        screen.assets(),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| screen.init(cx));
    let mut view = None;
    let window = cx.open_window(size(px(fixture.width), px(fixture.height)), |window, cx| {
        let built = screen.open(fixture, window, cx);
        view = Some(built.clone());
        cx.new(|_| Root(built))
    })?;
    let mut stage = Stage {
        cx,
        window: window.into(),
        screen,
        view: view.context("The screen built no view")?,
        size: (fixture.width, fixture.height),
    };
    // A still is taken with motion off, as the reference is.
    let still = fixture.animation_ms.is_none();
    if still {
        stage.cx.update(|cx| cx.set_reduce_motion(true));
    }
    stage.draw()?;
    stage.serve(ANSWERS)?;
    // A toast leaves by the clock, so a fixture that shows one is moved on
    // only far enough for it to have arrived.
    // A movement is sampled from its own start, so nothing runs ahead of it.
    let settle = if !still {
        Duration::ZERO
    } else if fixture.name.contains(".copied.") {
        COPIED
    } else if shows_toast(&fixture.name) {
        TOAST
    } else {
        SETTLE
    };
    stage.advance(settle)?;

    let actions = fixture.scenario["actions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for action in &actions {
        stage
            .act(action)
            .with_context(|| format!("action {action}"))?;
    }
    // The pointer ends at the window's corner, so that no tooltip or hover
    // style is left behind, unless the state is one of pointing at something.
    let last = actions.iter().rev().find(|a| {
        ["click", "right_click", "double_click", "hover"]
            .iter()
            .any(|verb| a.get(verb).is_some())
    });
    let pointing = ["hover", "press"]
        .iter()
        .any(|key| fixture.scenario[*key].is_string())
        || last.is_some_and(|a| a.get("hover").is_some());
    // In motion the light would lean to it.
    if still && !pointing {
        stage.move_to(point(px(0.0), px(0.0)), None)?;
    }
    if still {
        stage.cx.update(|cx| cx.set_reduce_motion(true));
    }
    stage.advance(fixture.animation_ms.map_or(settle, Duration::from_millis))?;

    // Pointer and keyboard states go on last and the clock stays where it is.
    let target = |key: &str| fixture.scenario[key].as_str().map(String::from);
    if let Some(name) = target("hover") {
        let at = stage.centre(&name)?;
        stage.move_to(at, None)?;
    }
    if let Some(name) = target("focus") {
        let (screen, view) = (stage.screen, stage.view.clone());
        stage.cx.update_window(stage.window, |_, window, cx| {
            screen.focus(&view, &name, window, cx)
        })?;
        stage.draw()?;
    }
    if let Some(name) = target("press") {
        let at = stage.centre(&name)?;
        stage.move_to(at, None)?;
        stage.button(at, MouseButton::Left, 1, true)?;
    }

    // Icons and images are prepared in the background, so draw until two
    // pictures agree.
    // The theme's colours fade on the wall clock, which the stage does not move.
    if fixture.scheme == "dark" || (still && fixture.mode == "plan") {
        std::thread::sleep(FADE);
        stage.draw()?;
    }
    let mut image = stage.cx.capture_screenshot(stage.window)?;
    for attempt in 0.. {
        stage.draw()?;
        let next = stage.cx.capture_screenshot(stage.window)?;
        let same = next.as_raw() == image.as_raw();
        image = next;
        if same {
            break;
        }
        if attempt == 12 {
            bail!("The picture never settled");
        }
    }

    let mut dump = Dump {
        fixture: fixture.name.clone(),
        width: fixture.width,
        height: fixture.height,
        scale: 2.0,
        has_lines: true,
        ..Dump::default()
    };
    for (name, rect) in stage.bounds("")? {
        if !dump.marks.iter().any(|m| m.name == name && m.rect == rect) {
            dump.marks.push(Mark {
                name,
                rect,
                ..Mark::default()
            });
        }
    }
    let painted = stage
        .cx
        .update_window(stage.window, |_, window, _| window.painted_text())?;
    let mut painted: Vec<(String, f32, f32, f32)> = painted
        .into_iter()
        .map(|(text, at, width)| (text.to_string(), at.x.into(), at.y.into(), width.into()))
        .collect();
    let (screen, view) = (stage.screen, stage.view.clone());
    painted.extend(stage.cx.update(|cx| screen.lines(&view, cx)));
    for (text, x, base, w) in painted {
        if !text.trim().is_empty() && base > 0.0 && base < fixture.height + 4.0 && x < fixture.width
        {
            dump.lines.push(Line {
                text: text.trim_end().into(),
                x,
                w,
                base,
                ..Line::default()
            });
        }
    }
    let only = dir.join(format!("{}.only", fixture.name));
    match screen.only(fixture) {
        parts if parts.is_empty() => drop(std::fs::remove_file(only)),
        parts => std::fs::write(only, parts.join("\n"))?,
    }
    image.save(dir.join(format!("{}.png", fixture.name)))?;
    std::fs::write(
        dir.join(format!("{}.json", fixture.name)),
        serde_json::to_string(&dump)?,
    )?;
    Ok(())
}

/// Whether the reference of this fixture has a toast on it.
fn shows_toast(name: &str) -> bool {
    let dump = crate::out().join("ref").join(format!("{name}.json"));
    std::fs::read_to_string(dump).is_ok_and(|d| d.contains("toast.item"))
}
