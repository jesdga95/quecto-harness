//! What GPUI cannot draw: model-written HTML in `WKWebView`, PDF through
//! PDFKit, video through AVKit, and SVG drawings through resvg.

mod bitmap;
mod document;
mod drawing;
mod markup;
mod native;
mod page;
mod pdf;
mod temp;
pub mod tile;
mod video;

pub use bitmap::png;
pub use document::PAGE_LIMIT;
pub use drawing::{Drawing, copy_drawing, drawing_png};
pub use native::Frame;
pub use page::{PageView, Stopped};
pub use pdf::{PdfView, pdf_thumbnail};
pub use temp::TempMedia;
pub use video::{VideoFacts, VideoView, video_thumbnail};
