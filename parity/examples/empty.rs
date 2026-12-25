//! A window that draws nothing, scrolled by the test: what the display and the
//! machine cost with no screen at all.

use std::cell::Cell;

use gpui::{
    AnyView, App, AppContext as _, Context, IntoElement, Render, Styled, Window, div, point, px,
};
use parity::screen::{Fixture, Screen, Scrolling};

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

#[derive(Default)]
struct Empty(Cell<f32>);

impl Screen for Empty {
    fn fixtures(&self) -> Vec<String> {
        vec!["scroll.transcript*".into()]
    }

    fn init(&self, _: &mut App) {}

    fn open(&self, _: &Fixture, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|_| Blank).into()
    }

    fn scrolling(&self, fixture: &Fixture, _: &Window) -> Option<Scrolling> {
        Some(Scrolling {
            over: point(px(fixture.width / 2.0), px(fixture.height / 2.0)),
            bar: None,
        })
    }

    fn scroll_offset(&self, _: &AnyView, _: &App) -> f32 {
        self.0.set(self.0.get() + 1.0);
        self.0.get()
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(Empty::default())])
}
