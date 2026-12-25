//! A drawing the model wrote, cleaned and drawn off the main thread. A source
//! still arriving is redrawn as it grows, one render at a time.

mod render;
mod sanitize;

use std::sync::Arc;

use anyhow::Result;
use gpui::{
    App, Bounds, ClipboardItem, Context, Hsla, Image, ImageFormat, ImageSource, IntoElement,
    ObjectFit, ParentElement, Pixels, Render, RenderImage, Rgba, SharedString, Styled,
    StyledImage as _, Task, Window, canvas, div, img,
};
use theme::{ActiveTheme, u};

use sanitize::Inherited;

/// The space around a drawing, in CSS pixels.
const INSET: f32 = 20.0;

fn channels(color: Hsla) -> [u8; 3] {
    let c = Rgba::from(color);
    [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)
}

fn hex(color: Hsla) -> String {
    let [r, g, b] = channels(color);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The drawing as PNG bytes on the theme background, for copying or saving.
/// The long side is at most 2048 pixels.
pub fn drawing_png(source: SharedString, cx: &App) -> Task<Result<Vec<u8>>> {
    let (page, ink) = (channels(cx.theme().page), hex(cx.theme().text));
    cx.background_executor().spawn(async move {
        let inherited = Inherited {
            color: &ink,
            font_family: theme::SANS,
        };
        render::png(&source, page, inherited)
    })
}

/// Copies the drawing to the clipboard as a PNG.
pub fn copy_drawing(source: SharedString, cx: &mut App) -> Task<Result<()>> {
    let png = drawing_png(source, cx);
    cx.spawn(async move |cx| {
        let bytes = png.await?;
        cx.update(|cx| {
            let image = Image::from_bytes(ImageFormat::Png, bytes);
            cx.write_to_clipboard(ClipboardItem::new_image(&image));
        });
        Ok(())
    })
}

/// What a render was made from.
#[derive(Clone, PartialEq)]
struct Key {
    source: SharedString,
    width: u32,
    height: u32,
    ink: String,
}

pub struct Drawing {
    source: SharedString,
    complete: bool,
    picture: Option<Arc<RenderImage>>,
    drawn: Option<Key>,
    busy: bool,
    task: Option<Task<()>>,
}

impl Drawing {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|this: &mut Self, cx| {
            if let Some(picture) = this.picture.take() {
                cx.drop_image(picture, None);
            }
        })
        .detach();
        Self {
            source: SharedString::default(),
            complete: false,
            picture: None,
            drawn: None,
            busy: false,
            task: None,
        }
    }

    pub fn set_source(
        &mut self,
        source: impl Into<SharedString>,
        complete: bool,
        cx: &mut Context<Self>,
    ) {
        let source = source.into();
        if source != self.source || complete != self.complete {
            (self.source, self.complete) = (source, complete);
            cx.notify();
        }
    }

    /// Whether a picture of the current source is on screen.
    pub fn settled(&self) -> bool {
        !self.busy && self.drawn.as_ref().is_some_and(|k| k.source == self.source)
    }

    fn request(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let device = |v: Pixels| (f32::from(v) * window.scale_factor()).round().max(0.0) as u32;
        let key = Key {
            source: self.source.clone(),
            width: device(bounds.size.width),
            height: device(bounds.size.height),
            ink: hex(cx.theme().text),
        };
        if self.busy || key.width == 0 || key.height == 0 || self.drawn.as_ref() == Some(&key) {
            return;
        }
        self.busy = true;
        let work = cx.background_executor().spawn({
            let key = key.clone();
            async move {
                let inherited = Inherited {
                    color: &key.ink,
                    font_family: theme::SANS,
                };
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    render::screen(&key.source, key.width.into(), key.height.into(), inherited)
                }))
                .ok()
                .and_then(Result::ok)
                .flatten()
            }
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.drawn = Some(key);
                let old = std::mem::replace(&mut this.picture, result.map(|(image, _, _)| image));
                if let Some(old) = old {
                    cx.drop_image(old, Some(window));
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

impl Render for Drawing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let t = cx.theme();
        let measure = canvas(
            move |bounds, window, cx| {
                this.update(cx, |this, cx| this.request(bounds, window, cx));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let mut inner = div()
            .absolute()
            .top(u(INSET))
            .left(u(INSET))
            .right(u(INSET))
            .bottom(u(INSET))
            .child(measure);
        let mut root = div().relative().size_full().bg(t.page);
        match &self.picture {
            Some(picture) => {
                inner = inner.child(
                    img(ImageSource::Render(picture.clone()))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                );
            }
            None => {
                // Until the first render reports, nothing is known to be wrong.
                if self.drawn.is_some() || !self.complete {
                    let message = if self.complete {
                        "This drawing has no size or viewBox, so there is nothing to scale."
                    } else {
                        "Writing the drawing"
                    };
                    root = root.child(
                        div()
                            .p(u(INSET))
                            .text_size(u(13.0))
                            .text_color(t.muted)
                            .child(message),
                    );
                }
            }
        }
        root.child(inner)
    }
}
