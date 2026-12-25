//! The control gallery's sections, and the scroll test on a long list in
//! `ui::Scroll`. `ROWS` sets the list's length.

#[allow(dead_code)]
#[path = "../src/bin/gallery.rs"]
mod gallery;

use std::sync::Arc;

use gpui::{
    AnyView, App, AppContext, AssetSource, Context, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, Styled, Window, div, point, px,
};
use parity::screen::{Fixture, Screen, Scrolling};
use theme::{ActiveTheme, u};
use ui::{Icon, Scroll};

struct List {
    handle: ScrollHandle,
    rows: usize,
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted;
        let rows = (0..self.rows).map(|i| {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(u(8.0))
                .px(u(12.0))
                .py(u(7.0))
                .child(Icon::File.size(15.0).color(muted))
                .child(SharedString::from(format!(
                    "Row {i}: the hub keeps one channel per session."
                )))
        });
        let list = Scroll::new("list").handle(&self.handle).children(rows);
        shell::frame(div().size_full().child(list), window, cx)
    }
}

struct ListScreen {
    handle: ScrollHandle,
    rows: usize,
}

impl Screen for ListScreen {
    fn fixtures(&self) -> Vec<String> {
        vec!["scroll.settings*".into()]
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        shell::init(cx).expect("the theme and fonts load");
    }

    fn open(&self, _: &Fixture, _: &mut Window, cx: &mut App) -> AnyView {
        self.handle.set_offset(point(px(0.0), px(-2000.0)));
        let (handle, rows) = (self.handle.clone(), self.rows);
        cx.new(|_| List { handle, rows }).into()
    }

    fn scrolling(&self, fixture: &Fixture, _: &Window) -> Option<Scrolling> {
        Some(Scrolling {
            over: point(px(fixture.width / 2.0), px(fixture.height / 2.0)),
            bar: Some((
                point(px(fixture.width - 5.0), px(40.0)),
                point(px(fixture.width - 5.0), px(fixture.height - 4.0)),
            )),
        })
    }

    fn scroll_offset(&self, _: &AnyView, _: &App) -> f32 {
        f32::from(self.handle.offset().y)
    }
}

struct SheetScreen;

impl Screen for SheetScreen {
    fn fixtures(&self) -> Vec<String> {
        vec!["sheet.*".into()]
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        shell::init(cx).expect("the theme and fonts load");
    }

    fn open(&self, fixture: &Fixture, window: &mut Window, cx: &mut App) -> AnyView {
        theme::set_pref(
            cx,
            if fixture.scheme == "dark" {
                theme::SchemePref::Dark
            } else {
                theme::SchemePref::Light
            },
        );
        gallery::section(&fixture.state, window, cx)
    }
}

fn main() -> anyhow::Result<()> {
    let rows = std::env::var("ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2000);
    parity::main(vec![
        Box::new(SheetScreen),
        Box::new(ListScreen {
            handle: ScrollHandle::new(),
            rows,
        }),
    ])
}
