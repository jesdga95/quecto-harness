//! A screen of plain rows: the smallest implementation of the trait, and the
//! scene that proves the scroll test fails on a slow one.
//! `PARITY_STALL_MS=12` makes every frame sleep that long.

use std::time::Duration;

use gpui::{
    AnyView, App, AppContext as _, Context, IntoElement, ListHorizontalSizingBehavior,
    ParentElement, Render, Styled, UniformListScrollHandle, Window, div, point, px, rgb,
    uniform_list,
};
use parity::screen::{Fixture, Screen, Scrolling};

const ROWS: usize = 2000;
const ROW: f32 = 24.0;

struct Demo {
    handle: UniformListScrollHandle,
    tail: String,
    stall: Duration,
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        std::thread::sleep(self.stall);
        let tail = self.tail.clone();
        div()
            .size_full()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x111111))
            .text_size(px(14.0))
            .child(
                uniform_list("rows", ROWS, move |range, _, _| {
                    range
                        .map(|i| {
                            let text = if i + 1 == ROWS {
                                tail.clone()
                            } else {
                                format!("Row {i}: the hub keeps one channel per session.")
                            };
                            div().h(px(ROW)).px_4().child(text)
                        })
                        .collect()
                })
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::FitList)
                .track_scroll(&self.handle)
                .size_full(),
            )
    }
}

struct DemoScreen {
    handle: UniformListScrollHandle,
}

impl Screen for DemoScreen {
    fn fixtures(&self) -> Vec<String> {
        vec!["scroll.transcript*".into()]
    }

    fn open(&self, _: &Fixture, _: &mut Window, cx: &mut App) -> AnyView {
        let stall = std::env::var("PARITY_STALL_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        self.handle
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), px(-ROW * 1000.0)));
        let handle = self.handle.clone();
        cx.new(|_| Demo {
            handle,
            tail: "Row 1999:".into(),
            stall: Duration::from_millis(stall),
        })
        .into()
    }

    fn scrolling(&self, fixture: &Fixture, _: &Window) -> Option<Scrolling> {
        Some(Scrolling {
            over: point(px(fixture.width / 2.0), px(fixture.height / 2.0)),
            bar: None,
        })
    }

    fn scroll_offset(&self, _: &AnyView, _: &App) -> f32 {
        f32::from(self.handle.0.borrow().base_handle.offset().y)
    }

    fn stream(&self, view: &AnyView, text: &str, _: &mut Window, cx: &mut App) -> bool {
        let Ok(demo) = view.clone().downcast::<Demo>() else {
            return false;
        };
        demo.update(cx, |demo, cx| {
            demo.tail.push_str(text);
            cx.notify();
        });
        true
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(DemoScreen {
        handle: UniformListScrollHandle::new(),
    })])
}
