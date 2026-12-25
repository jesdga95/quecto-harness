//! Scroll test of a 2,000 row transcript of replies with markdown, code,
//! tables, math and images, in a real window.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyView, App, Context, Entity, ListAlignment, ListState, RenderImage, Window, div, img, list,
    point, px,
};
use parity::screen::{Fixture, Screen, Scrolling};
use text::{DocLayout, Params, Prose, ProseState, Variant};
use theme::ActiveTheme as _;

const ROWS: usize = 2000;
const COLUMN: f32 = 772.0;
const IMAGE_EVERY: usize = 8;

struct Transcript {
    list: ListState,
    rows: Arc<Vec<Entity<ProseState>>>,
    image: Arc<RenderImage>,
    tail: String,
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        let image = self.image.clone();
        let theme = cx.theme();
        div()
            .size_full()
            .bg(theme.page)
            .text_color(theme.text)
            .child(text::area(
                0,
                list(self.list.clone(), move |i, _, _| {
                    let picture = (i % IMAGE_EVERY == 3)
                        .then(|| img(image.clone()).w(px(480.0)).h(px(270.0)).mb(px(10.0)));
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .py(px(12.0))
                        .child(
                            div()
                                .w(px(COLUMN))
                                .flex()
                                .flex_col()
                                .children(picture)
                                .child(Prose::new(&rows[i])),
                        )
                        .into_any_element()
                })
                .size_full(),
            ))
    }
}

/// Twenty replies, each with a code block, a table and math.
fn sources() -> Vec<String> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/replies");
    (1..=20)
        .map(|n| {
            let reply = std::fs::read_to_string(format!("{folder}/{n:02}.md")).unwrap_or_default();
            format!(
                "{reply}\n\n| Run | Files | Time |\n|---|---|---|\n| {n} | {} | {} ms |\n\n\
                 The mean is $\\bar{{x}} = \\frac{{1}}{{n}}\\sum_{{i=1}}^{{n}} x_i$.\n\n\
                 $$\\int_0^\\infty e^{{-x^2}}\\,dx = \\frac{{\\sqrt{{\\pi}}}}{{2}}$$\n\n\
                 ```rust\nfn total(rows: &[u32]) -> u32 {{\n    rows.iter().sum()\n}}\n```\n",
                n * 3,
                n * 17
            )
        })
        .collect()
}

/// A picture made and decoded off the main thread.
fn picture() -> Arc<RenderImage> {
    let pixels = image::RgbaImage::from_fn(960, 540, |x, y| {
        image::Rgba([(x / 4) as u8, (y / 3) as u8, 160, 255])
    });
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}

struct TranscriptScreen;

impl Screen for TranscriptScreen {
    fn fixtures(&self) -> Vec<String> {
        vec!["scroll.transcript*".into()]
    }

    fn init(&self, cx: &mut App) {
        if let Err(error) = theme::init(cx).and_then(|()| text::init(cx)) {
            eprintln!("Could not load fonts: {error:#}");
        }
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
        let params = Params {
            width: COLUMN,
            zoom: cx.theme().zoom(),
            mono: cx.theme().mono(),
            variant: Variant::Reply,
        };
        let system = cx.text_system().clone();
        let sources = sources();
        let (layouts, image) = std::thread::scope(|scope| {
            let layouts = scope.spawn(|| {
                sources
                    .iter()
                    .map(|s| Arc::new(text::prepare(&system, s, true, params.clone(), None)))
                    .collect::<Vec<Arc<DocLayout>>>()
            });
            let image = scope.spawn(picture);
            (
                layouts.join().expect("layout"),
                image.join().expect("picture"),
            )
        });
        let rows: Vec<_> = (0..ROWS)
            .map(|i| {
                cx.new(|cx| {
                    let mut state = ProseState::new(cx);
                    state.set_order(i as u64);
                    state.set_text(sources[i % sources.len()].clone(), false, cx);
                    state.set_layout(layouts[i % layouts.len()].clone(), cx);
                    state
                })
            })
            .collect();
        // Every row selected, for the cost of scrolling with a selection held.
        if std::env::var_os("TEXT_SCROLL_SELECT").is_some() {
            text::select_all(window, cx, 0);
        }
        let tail = sources[(ROWS - 1) % sources.len()].clone();
        cx.new(|_| Transcript {
            list: ListState::new(ROWS, ListAlignment::Bottom, px(600.0)),
            rows: Arc::new(rows),
            image,
            tail,
        })
        .into()
    }

    fn scrolling(&self, fixture: &Fixture, _: &Window) -> Option<Scrolling> {
        Some(Scrolling {
            over: point(px(fixture.width / 2.0), px(fixture.height / 2.0)),
            bar: None,
        })
    }

    fn scroll_offset(&self, view: &AnyView, cx: &App) -> f32 {
        let Ok(view) = view.clone().downcast::<Transcript>() else {
            return 0.0;
        };
        let view = view.read(cx);
        let top = view.list.logical_scroll_top();
        top.item_ix as f32 * 10_000.0 + f32::from(top.offset_in_item)
    }

    fn stream(&self, view: &AnyView, text: &str, _: &mut Window, cx: &mut App) -> bool {
        let Ok(view) = view.clone().downcast::<Transcript>() else {
            return false;
        };
        view.update(cx, |view, cx| {
            view.tail.push_str(text);
            let tail = view.tail.clone();
            if let Some(row) = view.rows.last() {
                row.update(cx, |row, cx| row.set_text(tail, true, cx));
            }
        });
        true
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(TranscriptScreen)])
}
