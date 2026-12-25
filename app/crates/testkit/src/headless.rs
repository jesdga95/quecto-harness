//! A window nobody sees, its pointer and its keys.

use std::path::Path;
use std::sync::Arc;

use gpui::{
    AnyView, AnyWindowHandle, App, AppContext as _, Bounds, HeadlessAppContext, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Point, Window, px, size,
};

use crate::screen::Frame;

pub struct Hidden {
    pub cx: HeadlessAppContext,
    window: AnyWindowHandle,
}

/// An app that draws with the Mac's own text and graphics. The platform has to
/// be made on the main thread.
pub fn app() -> HeadlessAppContext {
    HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(ui::Assets),
        gpui_platform::current_headless_renderer,
    )
}

impl Hidden {
    /// Opens one window with the content in its frame.
    pub fn open(
        mut cx: HeadlessAppContext,
        (w, h): (f32, f32),
        content: impl FnOnce(&mut Window, &mut App) -> AnyView,
    ) -> Hidden {
        let window = cx
            .open_window(size(px(w), px(h)), |window, cx| {
                let content = content(window, cx);
                cx.new(|_| Frame(content))
            })
            .expect("a headless window");
        Hidden {
            cx,
            window: window.into(),
        }
    }

    pub fn with<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx
            .update_window(self.window, |_, w, cx| f(w, cx))
            .expect("the window is open")
    }

    /// Puts other content in the frame, as the app does for a new server.
    pub fn replace(&mut self, content: impl FnOnce(&mut Window, &mut App) -> AnyView) {
        self.cx
            .update_window(self.window, |root, window, cx| {
                let content = content(window, cx);
                let frame = root.downcast::<Frame>().expect("the frame");
                frame.update(cx, |frame, cx| {
                    frame.0 = content;
                    cx.notify();
                });
            })
            .expect("the window is open");
    }

    /// Draws the whole window again.
    pub fn draw(&mut self) {
        self.with(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    /// Every named element, in the order it was painted.
    pub fn names(&mut self) -> Vec<(String, Bounds<Pixels>)> {
        self.with(|w, _| w.debug_bounds_all())
    }

    pub fn send(&mut self, event: PlatformInput) {
        self.with(|w, cx| {
            w.dispatch_event(event, cx);
        });
    }

    pub fn key(&mut self, key: Keystroke) {
        self.with(|w, cx| {
            w.dispatch_keystroke(key, cx);
        });
    }

    /// Draws a frame and keeps it when a file is named.
    pub fn shot(&mut self, file: Option<&Path>) {
        let image = self.cx.capture_screenshot(self.window).expect("a frame");
        if let Some(file) = file {
            image.save(file).expect("the picture saves");
        }
    }

    pub fn close(mut self) {
        self.with(|w, _| w.remove_window());
        self.cx.run_until_parked();
    }
}

/// The pointer at a place, with a button held or not.
pub fn at(position: Point<Pixels>, pressed_button: Option<MouseButton>) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position,
        pressed_button,
        modifiers: Modifiers::default(),
    })
}

pub fn down(position: Point<Pixels>, button: MouseButton) -> PlatformInput {
    PlatformInput::MouseDown(MouseDownEvent {
        button,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    })
}

pub fn up(position: Point<Pixels>, button: MouseButton) -> PlatformInput {
    PlatformInput::MouseUp(MouseUpEvent {
        button,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
    })
}

/// A press where the pointer has just arrived.
pub fn click(position: Point<Pixels>, button: MouseButton) -> [PlatformInput; 3] {
    [
        at(position, None),
        down(position, button),
        up(position, button),
    ]
}

/// The key that types a character.
pub fn typed(c: char) -> Keystroke {
    Keystroke {
        modifiers: Modifiers {
            shift: c.is_uppercase(),
            ..Default::default()
        },
        key: match c {
            ' ' => "space".to_owned(),
            c => c.to_lowercase().to_string(),
        },
        key_char: Some(c.to_string()),
    }
}
