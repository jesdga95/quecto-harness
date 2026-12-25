//! Draws an element in a headless Metal window and reads back what was painted.

#![allow(dead_code)]

use gpui::{
    AnyElement, AnyWindowHandle, AppContext as _, Context, HeadlessAppContext, IntoElement, Render,
    Window, div, prelude::*, px, rgb, size,
};
use image::RgbaImage;
use std::{rc::Rc, sync::Arc};

type Draw = Rc<dyn Fn(&mut Window) -> AnyElement>;

struct View(Draw);

impl Render for View {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        (self.0)(window)
    }
}

pub struct Shot {
    pub image: RgbaImage,
    pub bounds: Vec<(String, gpui::Bounds<gpui::Pixels>)>,
    pub text: Vec<(String, gpui::Point<gpui::Pixels>, gpui::Pixels)>,
}

impl Shot {
    /// The pixel at a logical position of the 2x render.
    pub fn at(&self, x: f32, y: f32) -> [u8; 4] {
        self.image.get_pixel((x * 2.) as u32, (y * 2.) as u32).0
    }

    pub fn bounds(&self, name: &str) -> gpui::Bounds<gpui::Pixels> {
        self.bounds
            .iter()
            .find(|(selector, _)| selector == name)
            .map(|(_, bounds)| *bounds)
            .expect("the element records its bounds")
    }
}

pub fn context() -> HeadlessAppContext {
    HeadlessAppContext::with_platform(
        Arc::new(gpui_platform_apple::AppleTextSystem::new()),
        Arc::new(()),
        || gpui_platform::current_headless_renderer(),
    )
}

pub fn open(
    cx: &mut HeadlessAppContext,
    draw: impl Fn(&mut Window) -> AnyElement + 'static,
) -> (Shot, AnyWindowHandle) {
    let window: AnyWindowHandle = cx
        .open_window(size(px(200.), px(200.)), |_, app| {
            app.new(|_| View(Rc::new(draw)))
        })
        .expect("a headless window opens")
        .into();
    cx.run_until_parked();
    let image = cx.capture_screenshot(window).expect("the scene renders");
    let (bounds, text) = cx
        .update_window(window, |_, window, _| {
            (window.debug_bounds_all(), window.painted_text())
        })
        .expect("the window is open");
    let shot = Shot {
        image,
        bounds,
        text,
    };
    (shot, window)
}

pub fn shot_in(
    cx: &mut HeadlessAppContext,
    draw: impl Fn(&mut Window) -> AnyElement + 'static,
) -> Shot {
    open(cx, draw).0
}

pub fn shot(draw: impl Fn(&mut Window) -> AnyElement + 'static) -> Shot {
    shot_in(&mut context(), draw)
}

pub fn page() -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_start()
        .bg(rgb(0xffffff))
        .text_color(rgb(0x000000))
        .font_family("Menlo")
}

pub fn ink(shot: &Shot) -> u64 {
    shot.image.pixels().map(|p| 255 - p.0[0] as u64).sum()
}
