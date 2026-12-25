//! The overlays open right now, outermost first. Escape reaches the top one.

use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

use gpui::{App, Bounds, Global, Pixels, Window, WindowId};

type Escape = Rc<dyn Fn(&mut Window, &mut App)>;

struct Entry {
    alive: Weak<Cell<Bounds<Pixels>>>,
    window: WindowId,
    escape: Escape,
}

#[derive(Default)]
struct Stack(Vec<Entry>);

impl Global for Stack {}

/// An overlay's place on the stack. Dropping it takes the overlay off.
#[derive(Clone)]
pub struct OverlayHandle {
    region: Rc<Cell<Bounds<Pixels>>>,
}

impl OverlayHandle {
    /// Records where the overlay is, so one under it does not count a click
    /// here as outside.
    pub fn set_region(&self, bounds: Bounds<Pixels>) {
        self.region.set(bounds);
    }
}

fn prune(cx: &mut App) -> &mut Vec<Entry> {
    let stack = &mut cx.default_global::<Stack>().0;
    stack.retain(|e| e.alive.strong_count() > 0);
    stack
}

/// Puts an overlay on top of the stack.
pub fn push(
    window: &Window,
    cx: &mut App,
    escape: impl Fn(&mut Window, &mut App) + 'static,
) -> OverlayHandle {
    let region = Rc::new(Cell::new(Bounds::default()));
    let window = window.window_handle().window_id();
    prune(cx).push(Entry {
        alive: Rc::downgrade(&region),
        window,
        escape: Rc::new(escape),
    });
    OverlayHandle { region }
}

/// Replaces what Escape does for an overlay already on the stack.
pub fn update(
    handle: &OverlayHandle,
    cx: &mut App,
    escape: impl Fn(&mut Window, &mut App) + 'static,
) {
    if let Some(entry) = prune(cx)
        .iter_mut()
        .find(|e| std::ptr::eq(e.alive.as_ptr(), Rc::as_ptr(&handle.region)))
    {
        entry.escape = Rc::new(escape);
    }
}

/// Whether this overlay is the one a key would reach.
pub fn is_top(handle: &OverlayHandle, window: &Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    prune(cx)
        .iter()
        .rev()
        .find(|e| e.window == id)
        .is_some_and(|e| std::ptr::eq(e.alive.as_ptr(), Rc::as_ptr(&handle.region)))
}

/// Whether any overlay is open, so a key meant for the page can stand aside.
pub fn any_open(window: &Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    prune(cx).iter().any(|e| e.window == id)
}

/// Whether `point` is inside this overlay or one opened above it.
pub(crate) fn covers(handle: &OverlayHandle, point: gpui::Point<Pixels>, cx: &mut App) -> bool {
    prune(cx)
        .iter()
        .skip_while(|e| !std::ptr::eq(e.alive.as_ptr(), Rc::as_ptr(&handle.region)))
        .any(|e| {
            e.alive
                .upgrade()
                .is_some_and(|region| region.get().contains(&point))
        })
}

fn escape_top(window: &mut Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    let top = prune(cx)
        .iter()
        .rev()
        .find(|e| e.window == id)
        .map(|e| e.escape.clone());
    match top {
        Some(escape) => {
            escape(window, cx);
            true
        }
        None => false,
    }
}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Stack::default());
    cx.intercept_keystrokes(|event, window, cx| {
        let key = &event.keystroke;
        if key.key == "escape" && !key.modifiers.modified() && escape_top(window, cx) {
            cx.stop_propagation();
        }
    })
    .detach();
}
