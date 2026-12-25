//! A BGRA bitmap Core Graphics draws into, as GPUI takes its pictures.

use std::{ffi::c_void, sync::Arc};

use anyhow::{Context as _, Result};
use gpui::RenderImage;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
};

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
