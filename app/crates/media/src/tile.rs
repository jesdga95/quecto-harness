//! What a file's 112px tile shows, for the composer and for a sent message.
//! Decoding is for a background thread; [`face`] draws what came of it.

use std::path::Path;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Div, Gradient, Image, ImageFormat, ImageSource, ObjectFit, RenderImage, SharedString,
    StyledImage, SvgRenderer, div, img,
};
use smallvec::smallvec;
use state::attachments::{PreviewKind, preview_kind, sheet_text};
use state::format::{file_kind, file_name};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::Icon;

#[derive(Clone)]
pub enum Preview {
    /// A tile naming the file.
    Plain,
    Image(Arc<Image>),
    /// An image already decoded and scaled down.
    Picture(Arc<RenderImage>),
    Video(Arc<RenderImage>),
    Pdf(Arc<RenderImage>),
    Text(SharedString),
    Markdown(Arc<[(Line, SharedString)]>),
}

/// What a line of the Markdown thumbnail is drawn as.
#[derive(Clone, Copy, PartialEq)]
pub enum Line {
    Heading,
    Item,
    Body,
}

fn image_format(path: &str) -> Option<ImageFormat> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

/// The box a tile is drawn in.
pub fn frame(cx: &App) -> Div {
    let t = cx.theme();
    div()
        .relative()
        .flex_none()
        .size(u(112.0))
        .border(u(1.0))
        .border_color(t.hair)
        .rounded(u(12.0))
        .overflow_hidden()
        .clip_rounded()
        .bg(t.surface_2)
}

/// A markdown file in miniature: its headings and lines, without code blocks.
fn outline(text: &str) -> Arc<[(Line, SharedString)]> {
    let mut fenced = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let trimmed = line.trim();
        if fenced || trimmed.is_empty() {
            continue;
        }
        let item = ["- ", "* ", "+ "]
            .iter()
            .find_map(|marker| trimmed.strip_prefix(marker));
        let (kind, rest) = if trimmed.starts_with('#') {
            (Line::Heading, trimmed.trim_start_matches('#').trim_start())
        } else if let Some(rest) = item {
            (Line::Item, rest)
        } else {
            (Line::Body, trimmed)
        };
        out.push((kind, rest.replace(['*', '`'], "").into()));
    }
    out.into()
}

/// What a tile draws for a file with these bytes.
pub fn decode(path: &str, bytes: Vec<u8>) -> Preview {
    match preview_kind(path, None) {
        PreviewKind::Image => match image_format(path) {
            Some(format) => Preview::Image(Arc::new(Image::from_bytes(format, bytes))),
            None => Preview::Plain,
        },
        PreviewKind::Pdf => crate::pdf_thumbnail(&bytes, 224).map_or(Preview::Plain, Preview::Pdf),
        kind @ (PreviewKind::Text | PreviewKind::Markdown) => match String::from_utf8(bytes) {
            Ok(text) if kind == PreviewKind::Markdown => {
                Preview::Markdown(outline(sheet_text(&text)))
            }
            Ok(text) => Preview::Text(sheet_text(&text).to_owned().into()),
            Err(_) => Preview::Plain,
        },
        PreviewKind::Video | PreviewKind::Other => Preview::Plain,
    }
}

/// The tile of a video, from the file at this path.
pub fn video_frame(path: &str) -> Preview {
    crate::video_thumbnail(Path::new(path), 224)
        .map_or(Preview::Plain, |(image, _)| Preview::Video(image))
}

/// The tile of an image, decoded and scaled to cover `side` pixels, so that a
/// large picture costs no more to hold than a small one.
pub fn picture(path: &str, bytes: Vec<u8>, side: u32, svg: SvgRenderer) -> Preview {
    let Some(format) = image_format(path) else {
        return Preview::Plain;
    };
    let Ok(full) = Image::from_bytes(format, bytes).to_image_data(svg) else {
        return Preview::Plain;
    };
    let size = full.size(0);
    let (w, h) = (size.width.0.max(1) as u32, size.height.0.max(1) as u32);
    let scale = (side as f32 / w as f32)
        .max(side as f32 / h as f32)
        .min(1.0);
    if scale >= 1.0 {
        return Preview::Picture(full);
    }
    let Some(pixels) = full
        .as_bytes(0)
        .and_then(|b| image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, b))
    else {
        return Preview::Picture(full);
    };
    let scaled = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    let small = image::imageops::thumbnail(&pixels, scaled(w), scaled(h));
    let frame = image::Frame::new(small);
    Preview::Picture(Arc::new(RenderImage::new(smallvec![frame])))
}

/// Everything inside a tile's box. `note` follows the kind, and a refused
/// file's name is struck through.
pub fn face(
    preview: &Preview,
    path: &str,
    note: Option<SharedString>,
    refused: bool,
    cx: &App,
) -> Div {
    let t = cx.theme();
    let (ink, ink_2, muted, sunk, page, paper) =
        (t.text, t.text_2, t.muted, t.surface_2, t.page, t.paper);
    let (scrim, on_dark) = (t.scrim_4, t.on_dark);
    let mono = t.mono();
    let name: SharedString = file_name(path).to_owned().into();
    let kind: SharedString = file_kind(path).into();

    let kind_line = |size: f32| {
        div()
            .font_family(mono.clone())
            .text_size(u(size))
            .line_height(u(size * 1.5))
            .letter_spacing(theme::zoomed(size * 0.06, cx))
            .text_color(ink_2)
            .flex()
            .items_baseline()
            .gap(u(5.0))
            .child(kind.clone())
            .children(note.clone().map(|n| div().text_color(muted).child(n)))
    };
    let name_line = |size: f32, lines: usize| {
        div()
            .text_size(u(size))
            .line_height(u(size * 1.35))
            .text_color(if refused { muted } else { ink })
            .when(refused, |d| d.line_through())
            .line_clamp(lines)
            .child(name.clone())
    };
    let sheet = || {
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .px(u(10.0))
            .py(u(9.0))
            .bg(page)
            .text_color(ink_2)
    };
    let plate = || {
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .gap(u(2.0))
            .pt(u(26.0))
            .px(u(8.0))
            .pb(u(7.0))
            .bg_gradient(Gradient::linear(
                180.,
                [(0.0, gpui::transparent_black()), (0.4, sunk), (1.0, sunk)],
            ))
            .child(kind_line(9.5))
            .child(name_line(11.5, 2))
    };
    let cover = |source: ImageSource| img(source).size_full().object_fit(ObjectFit::Cover);
    match preview {
        Preview::Image(image) => div().size_full().child(cover(image.clone().into())),
        Preview::Picture(image) => div().size_full().child(cover(image.clone().into())),
        Preview::Video(frame) => div().size_full().child(cover(frame.clone().into())).child(
            div()
                .absolute()
                .left(u(5.0))
                .bottom(u(5.0))
                .size(u(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(scrim)
                .child(Icon::Play.size(11.0).color(on_dark)),
        ),
        Preview::Pdf(page_image) => div()
            .size_full()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(paper)
                    // A height left to the image is not worked out from a relative width.
                    .child(
                        img(page_image.clone())
                            .w(u(110.0))
                            .h(u(110.0 * 580.0 / 448.0)),
                    ),
            )
            .child(plate()),
        Preview::Text(text) => div()
            .size_full()
            .child(
                sheet()
                    .font_family(mono.clone())
                    .text_size(u(6.2))
                    .line_height(u(8.99))
                    .whitespace_nowrap()
                    .children(text.lines().take(12).map(|l| {
                        let line = l.replace('\t', "        ");
                        div().h(u(8.99)).child(SharedString::from(line))
                    })),
            )
            .child(plate()),
        Preview::Markdown(lines) => div()
            .size_full()
            .child(sheet().children(lines.iter().take(12).map(|(kind, line)| {
                let row = div().child(line.clone());
                let body = |row: gpui::Div| row.text_size(u(6.6)).line_height(u(9.9));
                match kind {
                    Line::Heading => row
                        .mb(u(3.0))
                        .medium()
                        .text_size(u(8.5))
                        .line_height(u(10.2))
                        .text_color(ink),
                    Line::Item => body(row).pl(u(9.0)),
                    Line::Body => body(row).mb(u(3.0)),
                }
            })))
            .child(plate()),
        Preview::Plain => div()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .px(u(10.0))
            .py(u(9.0))
            .child(kind_line(10.5))
            .child(name_line(12.0, 3)),
    }
}
