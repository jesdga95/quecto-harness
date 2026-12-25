//! Pictures the harness stored, fetched once and kept while the app runs.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Global, Image, ImageFormat};
use media::TempMedia;
use state::{Store, notices::ToastKind};

#[derive(Default)]
struct Shots(HashMap<String, Option<Arc<Image>>>);

/// Copies handed to the system's viewer, which reads them after the click.
#[derive(Default)]
struct Handed(Vec<TempMedia>);

impl Global for Handed {}

/// Shows a picture at its full size in the system's viewer.
pub(crate) fn open_outside(image: &Image, cx: &mut App) {
    let kind = image.format.mime_type();
    let subtype = kind.split_once('/').map_or(kind, |k| k.1);
    let extension = subtype.split('+').next().unwrap_or(subtype);
    match TempMedia::new(&image.bytes, extension) {
        Ok(copy) => {
            cx.open_with_system(copy.path());
            cx.default_global::<Handed>().0.push(copy);
        }
        Err(e) => {
            let message = format!("The picture could not be opened: {e}");
            if let Some(store) = cx.try_global::<Store>().cloned() {
                store.toast(&message, ToastKind::Error, false, cx);
            }
        }
    }
}

impl Global for Shots {}

/// The picture of this file id, once it has arrived.
pub(crate) fn shot(file: &str, cx: &mut App) -> Option<Arc<Image>> {
    if let Some(held) = cx.default_global::<Shots>().0.get(file) {
        return held.clone();
    }
    let client = cx.try_global::<Store>()?.client.clone();
    let file = file.to_owned();
    cx.default_global::<Shots>().0.insert(file.clone(), None);
    cx.spawn(async move |cx| {
        let got = client.attachment_bytes(&file).await;
        cx.update(|cx| {
            // A picture that did not arrive leaves its place empty.
            let image = got.ok().and_then(|r| {
                let format = ImageFormat::from_mime_type(&r.content_type)?;
                Some(Arc::new(Image::from_bytes(format, r.body)))
            });
            cx.default_global::<Shots>().0.insert(file, image);
            cx.refresh_windows();
        });
    })
    .detach();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_picture_is_handed_over_as_a_file_of_its_kind(cx: &mut gpui::TestAppContext) {
        let image = Image::from_bytes(ImageFormat::Svg, b"<svg/>".to_vec());
        cx.update(|cx| {
            open_outside(&image, cx);
            let path = cx.global::<Handed>().0[0].path().to_owned();
            assert_eq!(path.extension().and_then(|e| e.to_str()), Some("svg"));
            assert_eq!(std::fs::read(path).expect("the copy"), b"<svg/>");
        });
    }
}
