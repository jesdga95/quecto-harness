//! A PDF, shown by PDFKit, and the top of its first page for a tile.

use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result, anyhow};
use gpui::{
    Action, App, Context, FocusHandle, Focusable, IntoElement, NativeView, ParentElement, Render,
    RenderImage, Styled, Window, canvas, div, px,
};
use objc2::{
    AnyThread as _, MainThreadMarker, MainThreadOnly as _, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
};
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize};
use objc2_pdf_kit::{PDFDisplayBox, PDFDisplayMode, PDFDocument, PDFView};
use theme::{ActiveTheme, u};

use crate::native::{Frame, framed};

/// The tile's page in miniature is this wide and tall before scaling.
const SHEET: (f64, f64) = (448.0, 580.0);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = objc2::MainThreadOnly]
    #[name = "QuectoPdfGuard"]
    struct Guard;

    // A document's links open nothing.
    impl Guard {
        #[unsafe(method(PDFViewWillClickOnLink:withURL:))]
        fn link(&self, _: &AnyObject, _: &AnyObject) {}

        #[unsafe(method(PDFViewOpenPDF:forRemoteGoToAction:))]
        fn remote(&self, _: &AnyObject, _: &AnyObject) {}
    }
);

fn document(bytes: &[u8]) -> Result<Retained<PDFDocument>> {
    let data = NSData::with_bytes(bytes);
    // SAFETY: A new document from data it copies.
    unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) }
        .context("This file could not be read as a PDF.")
}

/// The top of the first page, fitted to `width` pixels.
pub fn pdf_thumbnail(bytes: &[u8], width: u32) -> Result<Arc<RenderImage>> {
    let width = width.clamp(16, 2048);
    let height = (width as f64 * SHEET.1 / SHEET.0).round() as u32;
    let document = document(bytes)?;
    // SAFETY: The page belongs to the document, which outlives the drawing.
    unsafe {
        let page = document.pageAtIndex(0).context("This PDF has no pages.")?;
        let bounds = page.boundsForBox(PDFDisplayBox::CropBox);
        let turned = page.rotation().rem_euclid(180) == 90;
        let (w, h) = if turned {
            (bounds.size.height, bounds.size.width)
        } else {
            (bounds.size.width, bounds.size.height)
        };
        let scale = width as f64 / w.max(1.0);
        crate::bitmap::picture(width, height, |context| {
            CGContext::translate_ctm(Some(context), 0.0, height as f64 - h * scale);
            CGContext::scale_ctm(Some(context), scale, scale);
            page.drawWithBox_toContext(PDFDisplayBox::CropBox, context);
        })
    }
}

struct Shown {
    view: NativeView,
    native: Retained<PDFView>,
    /// Whether the first page has been brought to the top.
    placed: bool,
    _guard: Retained<Guard>,
}

/// The whole document, scrolled a page under the next and fitted to the width.
pub struct PdfView {
    bytes: Arc<Vec<u8>>,
    shown: Option<Shown>,
    failed: Option<String>,
    frame: Frame,
    reserved: Vec<fn(&NativeView)>,
}

fn reserve<A: Action>(view: &NativeView) {
    view.reserve_action::<A>();
}

impl PdfView {
    pub fn new(bytes: Arc<Vec<u8>>) -> Self {
        Self {
            bytes,
            shown: None,
            failed: None,
            frame: Frame::default(),
            reserved: Vec::new(),
        }
    }

    pub fn set_frame(&mut self, frame: Frame) {
        self.frame = frame;
    }

    pub fn reserve_action<A: Action>(&mut self) {
        self.reserved.push(reserve::<A>);
        if let Some(shown) = &self.shown {
            reserve::<A>(&shown.view);
        }
    }

    pub fn pages(&self) -> usize {
        // SAFETY: A live view and its document on the main thread.
        self.shown.as_ref().map_or(0, |s| unsafe {
            s.native.document().map_or(0, |d| d.pageCount())
        })
    }

    fn create(&self, window: &mut Window, cx: &mut App) -> Result<Shown> {
        let mtm = MainThreadMarker::new().ok_or_else(|| anyhow!("Not on the main thread."))?;
        let document = document(&self.bytes)?;
        let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1., 1.));
        // SAFETY: New objects configured on the main thread. The view is in no
        // hierarchy, and only GPUI places it.
        unsafe {
            let native = PDFView::initWithFrame(PDFView::alloc(mtm), frame);
            native.setDisplayMode(PDFDisplayMode::SinglePageContinuous);
            native.setDocument(Some(&document));
            native.setAutoScales(true);
            let guard: Retained<Guard> = msg_send![Guard::alloc(mtm), init];
            let _: () = msg_send![&*native, setDelegate: &*guard];
            let view = NativeView::new(std::ptr::NonNull::from(&*native).cast(), window, cx)?;
            for reserve in &self.reserved {
                reserve(&view);
            }
            Ok(Shown {
                view,
                native,
                placed: false,
                _guard: guard,
            })
        }
    }
}

impl PdfView {
    /// A view given its document before it has a size opens at the end, and
    /// lays its pages out a moment after it gets one. Then it is scrolled up.
    fn place(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_mut().filter(|s| !s.placed) else {
            return;
        };
        shown.placed = shown.native.frame().size.height > 1.0;
        if shown.placed {
            let native = shown.native.clone();
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                // SAFETY: A live view on the main thread.
                if let Some(pages) = unsafe { native.documentView() } {
                    pages.scrollPoint(NSPoint::new(0.0, pages.frame().size.height));
                }
            })
            .detach();
        }
        cx.notify();
    }
}

impl Focusable for PdfView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.shown {
            Some(shown) => shown.view.focus_handle(cx),
            None => cx.focus_handle(),
        }
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shown.is_none() && self.failed.is_none() {
            match self.create(window, cx) {
                Ok(shown) => self.shown = Some(shown),
                Err(error) => self.failed = Some(error.to_string()),
            }
        }
        let t = cx.theme();
        match &self.shown {
            Some(shown) => {
                let unplaced = !shown.placed;
                let this = cx.entity().downgrade();
                let sized = canvas(
                    move |bounds, window, _| {
                        if unplaced && bounds.size.height > px(0.0) {
                            window.on_next_frame(move |_, cx| {
                                this.update(cx, |this, cx| this.place(cx)).ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full();
                div()
                    .relative()
                    .size_full()
                    .child(framed(&shown.view, self.frame))
                    .child(sized)
            }
            None => div()
                .p(u(20.0))
                .text_size(u(13.0))
                .text_color(t.muted)
                .child(self.failed.clone().unwrap_or_default()),
        }
    }
}
