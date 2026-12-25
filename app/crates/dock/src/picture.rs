//! A raster picture fetched from the harness and decoded off the main thread.

use std::{path::Path, sync::Arc};

use gpui::{
    App, AppContext as _, ClipboardItem, Image, ImageFormat, RenderImage, SharedString, Task,
};
use state::{Store, client::transport::Response, notices::ToastKind};

fn format(path: &str) -> Option<ImageFormat> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "svg" => ImageFormat::Svg,
        _ => return None,
    })
}

/// Where a file's bytes are held by the harness.
pub(crate) enum Source {
    /// One in the session's project.
    Project { session: String, path: String },
    /// One stored for a message.
    Stored(String),
}

/// The file's bytes, or what to say when there are none.
pub(crate) fn fetch(store: &Store, source: Source, cx: &App) -> Task<Result<Vec<u8>, String>> {
    let client = store.client.clone();
    cx.spawn(async move |_| {
        let got = match source {
            Source::Project { session, path } => client.file_bytes(&session, &path).await,
            Source::Stored(file) => client.attachment_bytes(&file).await,
        };
        match got {
            Ok(Response {
                status: 200, body, ..
            }) => Ok(body),
            Ok(_) => Err("The file could not be read.".to_owned()),
            Err(e) => Err(e.message),
        }
    })
}

/// The picture in these bytes, its format taken from the file's name.
pub(crate) fn decode(
    name: &str,
    bytes: Vec<u8>,
    cx: &App,
) -> Task<Result<Arc<RenderImage>, String>> {
    let failed = || "This image could not be shown.".to_owned();
    let Some(format) = format(name) else {
        return Task::ready(Err(failed()));
    };
    let renderer = cx.svg_renderer();
    cx.background_spawn(async move {
        Image::from_bytes(format, bytes)
            .to_image_data(renderer)
            .map_err(|_| failed())
    })
}

/// Copies a picture the harness holds. PNG and JPEG are taken everywhere, so anything
/// else is copied as a PNG.
pub(crate) fn copy(store: &Store, source: Source, name: &str, cx: &mut App) {
    let got = fetch(store, source, cx);
    let (store, name) = (store.clone(), name.to_owned());
    cx.spawn(async move |cx| {
        let copied = match (got.await, format(&name)) {
            (Ok(body), Some(ImageFormat::Svg)) => match String::from_utf8(body) {
                Ok(source) => {
                    let copy = cx.update(|cx| media::copy_drawing(source.into(), cx));
                    copy.await.is_ok()
                }
                Err(_) => false,
            },
            (Ok(body), Some(format @ (ImageFormat::Png | ImageFormat::Jpeg))) => {
                cx.update(|cx| write(Image::from_bytes(format, body), cx));
                true
            }
            (Ok(body), Some(_)) => {
                let png = match cx.update(|cx| decode(&name, body, cx)).await {
                    Ok(picture) => {
                        cx.background_spawn(async move { media::png(&picture) })
                            .await
                    }
                    Err(_) => None,
                };
                let copied = png.is_some();
                if let Some(png) = png {
                    cx.update(|cx| write(Image::from_bytes(ImageFormat::Png, png), cx));
                }
                copied
            }
            _ => false,
        };
        cx.update(|cx| report(&store, copied, cx));
    })
    .detach();
}

/// Copies a drawing from its source.
pub(crate) fn copy_drawing(store: &Store, source: SharedString, cx: &mut App) {
    let copy = media::copy_drawing(source, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let copied = copy.await.is_ok();
        cx.update(|cx| report(&store, copied, cx));
    })
    .detach();
}

fn write(image: Image, cx: &App) {
    cx.write_to_clipboard(ClipboardItem::new_image(&image));
}

fn report(store: &Store, copied: bool, cx: &mut App) {
    let (message, kind) = if copied {
        ("Image copied", ToastKind::Ok)
    } else {
        ("The image could not be copied.", ToastKind::Info)
    };
    store.toast(message, kind, false, cx);
}
