//! A BGRA bitmap Core Graphics draws into, as GPUI takes its pictures.

use std::{ffi::c_void, sync::Arc};

use anyhow::{Context as _, Result};
use gpui::RenderImage;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use resvg::tiny_skia;

/// Draws into a white bitmap of `width` by `height` pixels, origin at the
/// bottom left.
pub(crate) fn picture(
    width: u32,
    height: u32,
    draw: impl FnOnce(&CGContext),
) -> Result<Arc<RenderImage>> {
    let mut data = vec![255u8; width as usize * height as usize * 4];
    let space = CGColorSpace::new_device_rgb().context("No colour space")?;
    let layout = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
    // SAFETY: The buffer holds `height` rows of `width * 4` bytes and outlives
    // the context, which is dropped before the buffer is read.
    let context = unsafe {
        CGBitmapContextCreate(
            data.as_mut_ptr().cast::<c_void>(),
            width as usize,
            height as usize,
            8,
            width as usize * 4,
            Some(&space),
            layout,
        )
    }
    .context("The picture could not be made")?;
    draw(&context);
    drop(context);
    let buffer = image::RgbaImage::from_raw(width, height, data).context("Bad picture size")?;
    Ok(Arc::new(RenderImage::new(smallvec::SmallVec::from_elem(
        image::Frame::new(buffer),
        1,
    ))))
}

/// The first frame of a decoded picture as a PNG. Its pixels are BGRA, with alpha apart.
pub fn png(picture: &RenderImage) -> Option<Vec<u8>> {
    let size = picture.size(0);
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    let mut out = tiny_skia::Pixmap::new(width, height)?;
    let pixels = picture.as_bytes(0)?.chunks_exact(4);
    for (to, from) in out.pixels_mut().iter_mut().zip(pixels) {
        *to = tiny_skia::ColorU8::from_rgba(from[2], from[1], from[0], from[3]).premultiply();
    }
    out.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_picture_keeps_its_colours_and_its_holes() {
        let bgra = vec![10, 20, 200, 255, 0, 0, 0, 0];
        let buffer = image::RgbaImage::from_raw(2, 1, bgra).expect("two pixels");
        let frame = smallvec::SmallVec::from_elem(image::Frame::new(buffer), 1);
        let png = png(&RenderImage::new(frame)).expect("a picture");
        let back = tiny_skia::Pixmap::decode_png(&png).expect("a PNG");
        let seen = back.pixels().iter().map(|p| p.demultiply());
        let seen: Vec<_> = seen
            .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
            .collect();
        assert_eq!(seen, [(200, 20, 10, 255), (0, 0, 0, 0)]);
    }
}
