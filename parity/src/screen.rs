//! The one trait a screen crate implements to be captured and scroll tested.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyView, App, AssetSource, Pixels, Point, Window};
use serde_json::Value;

/// One capture: a scenario with this fixture's size, scheme and mode applied.
#[derive(Clone, Debug, Default)]
pub struct Fixture {
    pub name: String,
    pub group: String,
    pub state: String,
    pub width: f32,
    pub height: f32,
    pub scheme: String,
    pub mode: String,
    pub animation_ms: Option<u64>,
    /// The scenario file, for a loader that reads it and its seeds.
    pub path: PathBuf,
    /// The scenario file's content with the fixture's values over it.
    pub scenario: Value,
}

/// Where the scroll test puts its pointer, in window coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Scrolling {
    /// A point over the content that scrolls.
    pub over: Point<Pixels>,
    /// The scrollbar thumb as it is at the start, and the bottom of its track.
    /// `None` when there is no bar to drag.
    pub bar: Option<(Point<Pixels>, Point<Pixels>)>,
}

pub trait Screen: 'static {
    /// The names this screen answers to: fixture names, or `prefix*`.
    fn fixtures(&self) -> Vec<String>;

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(())
    }

    /// Loads fonts, the theme and key bindings. Called once per application.
    fn init(&self, _cx: &mut App) {}

    /// Builds the view, on the scenario's seed, in the fixture's scheme and
    /// mode, with every clock it reads set to the scenario's instant.
    fn open(&self, fixture: &Fixture, window: &mut Window, cx: &mut App) -> AnyView;

    /// Gives keyboard focus, as from the keyboard, to the element of this name.
    fn focus(&self, _view: &AnyView, _name: &str, _window: &mut Window, _cx: &mut App) {}

    /// Scrolls the element of this name to `"top"`, `"end"` or a number of px.
    fn scroll_to(
        &self,
        _view: &AnyView,
        _name: &str,
        _to: &Value,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    /// Delivers one stream frame.
    fn emit(
        &self,
        _view: &AnyView,
        _session: &str,
        _frame: &Value,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    /// Moves the mock server's time on: after loading and after each action, and
    /// for a `wait`. Animation time is moved separately.
    fn advance(&self, _view: &AnyView, _by: Duration, _window: &mut Window, _cx: &mut App) {}

    /// The parts of the window this screen draws, as element names, `prefix*`
    /// or `x,y,w,h`. Empty for the whole window.
    fn only(&self, _fixture: &Fixture) -> Vec<String> {
        Vec::new()
    }

    /// Lines of text drawn glyph by glyph, which GPUI's record of painted text
    /// lacks: the text, its left edge, its baseline and its width.
    fn lines(&self, _view: &AnyView, _cx: &mut App) -> Vec<(String, f32, f32, f32)> {
        vec![]
    }

    /// For the scroll test: `None` when this fixture does not scroll.
    fn scrolling(&self, _fixture: &Fixture, _window: &Window) -> Option<Scrolling> {
        None
    }

    /// How far the content has scrolled. A run that does not move it is invalid.
    fn scroll_offset(&self, _view: &AnyView, _cx: &App) -> f32 {
        0.0
    }

    /// Appends to the streaming reply, once a frame. False when this screen
    /// has no reply to stream.
    fn stream(&self, _view: &AnyView, _text: &str, _window: &mut Window, _cx: &mut App) -> bool {
        false
    }
}
