//! A raster picture fetched from the harness and decoded off the main thread.

use std::{path::Path, sync::Arc};

use gpui::{App, AppContext as _, Image, ImageFormat, RenderImage, Task};
use state::{Store, client::transport::Response};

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

/// The bytes as a picture the clipboard takes.
pub(crate) fn clip(name: &str, bytes: Vec<u8>) -> Option<Image> {
    format(name).map(|format| Image::from_bytes(format, bytes))
}
