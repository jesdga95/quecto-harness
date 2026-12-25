//! The file view holding fifty thousand lines, for the scroll test. The two
//! elements the scenario clicks are stand-ins with no size to speak of.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyView, App, AssetSource, Context, ElementId, IntoElement, Render, ScrollHandle, Window, div,
    point, px,
};
use parity::screen::{Fixture, Screen, Scrolling};
use theme::{ActiveTheme as _, u};

struct File {
    doc: Arc<code::Doc>,
    handle: ScrollHandle,
}

impl Render for File {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stand_in = |name: &'static str, at: f32| {
            div()
                .absolute()
                .top_0()
                .left(u(at))
                .size(u(2.0))
                .debug_selector(move || name.into())
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().page)
            .child(code::SourceView::new("file", self.doc.clone()).handle(&self.handle))
            .child(stand_in("header.section:files", 0.0))
            .child(stand_in("dock.entry:hub.go", 4.0))
    }
}

fn select_all(window: &mut Window, cx: &mut App) {
    let pane = ElementId::NamedChild(ElementId::from("file").into(), "lines".into());
    window
        .spawn(cx, async move |cx| {
            let wait = Duration::from_millis(800);
            cx.background_executor().timer(wait).await;
            let _ = cx.update(|window, cx| {
                text::select_all(window, cx, code::scope_of(&pane));
                let held = text::selection(window, cx).map_or(0, |s| s.0.len());
                eprintln!("Selected {held} bytes");
            });
        })
        .detach();
}

#[derive(Default)]
struct Files {
    handle: ScrollHandle,
}

fn source() -> String {
    (1..=50_000)
        .map(|n| {
            format!("\tif sub := h.subs[\"session {n}\"]; sub != nil {{ return sub.send(event) }} // {n}\n")
        })
        .collect()
}

impl Screen for Files {
    fn fixtures(&self) -> Vec<String> {
        vec!["scroll.file*".into()]
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        theme::init(cx).expect("the fonts and theme load");
        ui::init(cx);
    }

    /// `PARITY_DARK` and `PARITY_SELECTED` run the same file dark, and with all
    /// of it selected.
    fn open(&self, _: &Fixture, window: &mut Window, cx: &mut App) -> AnyView {
        if std::env::var_os("PARITY_DARK").is_some() {
            theme::set_pref(cx, theme::SchemePref::Dark);
        }
        if std::env::var_os("PARITY_SELECTED").is_some() {
            select_all(window, cx);
        }
        let doc = Arc::new(code::Doc::source(
            &source(),
            code::language_of_path("hub.go"),
        ));
        // Coloured before the first frame, as it is once the reader scrolls.
        doc.colour_now();
        let handle = self.handle.clone();
        cx.new(|_| File { doc, handle }).into()
    }

    fn scrolling(&self, _: &Fixture, window: &Window) -> Option<Scrolling> {
        let size = window.viewport_size();
        let right = size.width - px(5.0);
        Some(Scrolling {
            over: point(size.width / 2.0, size.height / 2.0),
            bar: Some((point(right, px(8.0)), point(right, size.height - px(8.0)))),
        })
    }

    fn scroll_offset(&self, _: &AnyView, _: &App) -> f32 {
        -f32::from(self.handle.offset().y)
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(Files::default())])
}
