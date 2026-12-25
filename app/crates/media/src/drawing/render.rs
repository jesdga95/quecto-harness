//! Rasterising a cleaned drawing with resvg. Everything here runs off the main
//! thread.

use std::sync::{Arc, OnceLock};

use anyhow::{Context as _, Result, bail};
use gpui::RenderImage;
use resvg::{tiny_skia, usvg};

use super::sanitize::{Clean, Inherited, clean};

/// The longest side of a drawing turned into a picture, and the most it is
/// enlarged to get there.
const PICTURE_SIDE: f64 = 2048.0;
const PICTURE_SCALE: f64 = 4.0;
/// The longest side drawn on screen.
const SCREEN_SIDE: f64 = 4096.0;

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            db.load_font_data(theme::FONT_REGULAR.to_vec());
            db.load_font_data(theme::FONT_MEDIUM.to_vec());
            db.set_sans_serif_family("Helvetica");
            db.set_serif_family("Times New Roman");
            db.set_monospace_family("Menlo");
            Arc::new(db)
        })
        .clone()
}

fn rasterise(
    drawing: &Clean,
    width: u32,
    height: u32,
    inherited: Inherited,
    background: Option<[u8; 3]>,
) -> Result<tiny_skia::Pixmap> {
    let options = usvg::Options {
        fontdb: fonts(),
        font_family: inherited.font_family.into(),
        font_size: theme::FONT_SIZE,
        // Images are not on the allowlist, and nothing is resolved regardless.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let markup = drawing.svg(width, height, inherited);
    let tree = usvg::Tree::from_str(&markup, &options).context("The drawing could not be read")?;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).context("The drawing has no size")?;
    if let Some([r, g, b]) = background {
        pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
    }
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}

fn scaled(drawing: &Clean, scale: f64) -> (u32, u32) {
    let side = |v: f64| (v * scale).round().max(1.0) as u32;
    (side(drawing.width), side(drawing.height))
}

/// Premultiplied RGBA to the straight BGRA GPUI draws.
fn image_from_rgba(width: u32, height: u32, mut data: Vec<u8>) -> Result<Arc<RenderImage>> {
    for p in data.as_chunks_mut::<4>().0 {
        let a = p[3];
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
            }
        }
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(width, height, data).context("Bad picture size")?;
    Ok(Arc::new(RenderImage::new(smallvec::SmallVec::from_elem(
        image::Frame::new(buffer),
        1,
    ))))
}

/// The drawing fitted into a box of `width` by `height` device pixels, or
/// `None` while there is nothing drawable.
pub(super) fn screen(
    source: &str,
    width: f64,
    height: f64,
    inherited: Inherited,
) -> Result<Option<(Arc<RenderImage>, u32, u32)>> {
    let Some(drawing) = clean(source) else {
        return Ok(None);
    };
    let scale =
        (width.min(SCREEN_SIDE) / drawing.width).min(height.min(SCREEN_SIDE) / drawing.height);
    let (w, h) = scaled(&drawing, scale);
    let pixmap = rasterise(&drawing, w, h, inherited, None)?;
    Ok(Some((image_from_rgba(w, h, pixmap.take())?, w, h)))
}

/// The drawing as a PNG on `background`, with its long side at most 2048.
pub(super) fn png(source: &str, background: [u8; 3], inherited: Inherited) -> Result<Vec<u8>> {
    let Some(drawing) = clean(source) else {
        bail!("Nothing drawable");
    };
    let scale = PICTURE_SCALE.min(PICTURE_SIDE / drawing.width.max(drawing.height));
    let (w, h) = scaled(&drawing, scale);
    let pixmap = rasterise(&drawing, w, h, inherited, Some(background))?;
    pixmap
        .encode_png()
        .context("The picture could not be encoded")
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Inherited = Inherited {
        color: "#ff0000",
        font_family: "Poppins",
    };

    #[test]
    fn a_picture_is_sized_by_the_view_box_on_the_page_colour() {
        let png = png(
            "<svg viewBox='0 0 100 50'><rect width='50' height='50' fill='currentColor'/></svg>",
            [0, 0, 255],
            INK,
        )
        .unwrap();
        let picture = tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert_eq!((picture.width(), picture.height()), (400, 200));
        let at = |x, y| {
            let p = picture.pixel(x, y).unwrap();
            (p.red(), p.green(), p.blue())
        };
        assert_eq!(at(10, 10), (255, 0, 0));
        assert_eq!(at(390, 10), (0, 0, 255));
    }

    #[test]
    fn text_is_drawn() {
        let source = "<svg viewBox='0 0 100 40'><text x='5' y='30' font-size='30'>Hi</text></svg>";
        let png = png(source, [255, 255, 255], INK).unwrap();
        let picture = tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert!(picture.pixels().iter().any(|p| p.red() < 100));
    }

    #[test]
    fn reference_bombs_end() {
        let mut source = String::from("<svg viewBox='0 0 1 1'><defs><g id='l0'><rect/></g>");
        for i in 1..12 {
            let uses = format!("<use href='#l{}'/>", i - 1).repeat(10);
            source += &format!("<g id='l{i}'>{uses}</g>");
        }
        source += "</defs><use href='#l11'/></svg>";
        let started = std::time::Instant::now();
        let _ = screen(&source, 100.0, 100.0, INK);
        assert!(started.elapsed().as_secs() < 30);
    }
}
