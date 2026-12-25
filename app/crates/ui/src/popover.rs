//! A popover against its trigger: down, up, beside, filling a field or placed
//! against the window.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, ElementId, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, RenderOnce, Size, StatefulInteractiveElement, Styled, Window,
    div, point, prelude::FluentBuilder, px,
};
use theme::{ActiveTheme, u, zoomed};

use crate::floating::{EDGE, Floated, Floating, clamp, layer};
use crate::overlay;

/// The gap between a floating popover and its anchor.
const GAP: f32 = 4.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    /// 38px below the anchor's top.
    #[default]
    Down,
    /// 42px above the anchor's bottom.
    Up,
    /// To the right, level with the anchor's bottom edge.
    Beside,
    /// The anchor's width, below it.
    Fill,
    /// Below the anchor, or above when there is no room.
    Float,
    /// As `Float`, preferring above.
    FloatUp,
    /// `Float` at the anchor's width, and no narrower than `width`.
    FloatFill,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Right,
}

#[derive(Clone, Copy)]
pub(crate) struct Geometry {
    pub placement: Placement,
    pub align: Align,
    pub width: f32,
}

impl Geometry {
    /// The popover's width, and the most height it may take.
    pub(crate) fn room(
        &self,
        anchor: Bounds<Pixels>,
        view: Size<Pixels>,
        zoom: f32,
    ) -> (Pixels, Pixels) {
        use Placement::*;
        let want = px(self.width * zoom);
        let edge = px(EDGE);
        let width = match self.placement {
            Fill => anchor.size.width,
            FloatFill => anchor.size.width.max(want),
            _ => want,
        };
        let height = match self.placement {
            Down | Fill => view.height - (anchor.top() + px(38.0 * zoom)) - edge,
            Up => anchor.bottom() - px(42.0 * zoom) - edge,
            Beside => anchor.bottom() - edge,
            Float | FloatUp | FloatFill => view.height - edge * 2.0,
        };
        (width, height.max(px(0.0)))
    }

    /// The top left corner of a popover of `content` size.
    pub(crate) fn origin(
        &self,
        anchor: Bounds<Pixels>,
        content: Size<Pixels>,
        view: Size<Pixels>,
        zoom: f32,
    ) -> Point<Pixels> {
        use Placement::*;
        let aligned = match self.align {
            Align::Left => anchor.left(),
            Align::Right => anchor.right() - content.width,
        };
        match self.placement {
            Down => point(aligned, anchor.top() + px(38.0 * zoom)),
            Fill => point(anchor.left(), anchor.top() + px(38.0 * zoom)),
            Up => point(aligned, anchor.bottom() - px(42.0 * zoom) - content.height),
            Beside => point(
                anchor.right() + px(5.25 * zoom),
                anchor.bottom() - content.height,
            ),
            Float | FloatUp | FloatFill => {
                let gap = px(GAP * zoom);
                let below = anchor.bottom() + gap;
                let above = self.placement == FloatUp
                    || (content.height > px(0.0)
                        && below + content.height > view.height - px(EDGE));
                let y = if above {
                    anchor.top() - content.height - gap
                } else {
                    below
                };
                point(clamp(aligned, content.width, view.width), y)
            }
        }
    }
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// The trigger, and while `open` the popover against it. The owner holds the
/// flag; `on_close` asks it to drop it.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    anchor: AnyElement,
    open: bool,
    geometry: Geometry,
    header: Option<AnyElement>,
    children: Vec<AnyElement>,
    on_close: Option<Close>,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>, anchor: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            anchor: anchor.into_any_element(),
            open: false,
            geometry: Geometry {
                placement: Placement::Down,
                align: Align::Left,
                width: 300.0,
            },
            header: None,
            children: Vec::new(),
            on_close: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.geometry.placement = placement;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.geometry.align = align;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.geometry.width = width;
        self
    }

    /// Stays put while the rest scrolls.
    pub fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

impl ParentElement for Popover {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// The box every popover and menu is drawn in.
pub fn surface(cx: &App) -> gpui::Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .p(u(6.0))
        .rounded(u(14.0))
        .border(u(1.0))
        .border_color(t.hair)
        .bg(t.surface)
        .shadow(t.box_shadow(t.shadow_popover))
        .text_color(t.text)
        .text_size(u(14.0))
        .line_height(u(21.0))
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let anchor = div().child(self.anchor).into_any_element();
        let floating = Floating::new(anchor, layer::POPOVER);
        let state = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "popover".into()),
            cx,
            |_, _| RefCell::new(None::<overlay::OverlayHandle>),
        );
        if !self.open {
            state.read(cx).borrow_mut().take();
            return floating;
        }
        let close = self.on_close;
        let escape = {
            let close = close.clone();
            move |window: &mut Window, cx: &mut App| {
                if let Some(f) = &close {
                    f(window, cx);
                }
            }
        };
        let held = state.read(cx).borrow().clone();
        let handle = match held {
            Some(handle) => {
                overlay::update(&handle, cx, escape);
                handle
            }
            None => {
                let handle = overlay::push(window, cx, escape);
                *state.read(cx).borrow_mut() = Some(handle.clone());
                handle
            }
        };
        let (geometry, header, children, id) = (self.geometry, self.header, self.children, self.id);
        floating.content(move |anchor, window, cx| {
            let zoom = cx.theme().zoom();
            let view = window.viewport_size();
            let (width, max_height) = geometry.room(anchor, view, zoom);
            let outside = handle.clone();
            let scroll = div()
                .id("body")
                .flex()
                .flex_col()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .children(children);
            let name = format!("popover:{id}");
            let content = surface(cx)
                .debug_selector(move || name)
                .id(id)
                .occlude()
                .w(width)
                .max_h(max_height)
                .when_some(header, |d, h| d.child(div().flex_shrink_0().child(h)))
                .child(scroll)
                .on_mouse_down_out(move |e, window, cx| {
                    // A press on the trigger is left to the trigger.
                    if e.button == MouseButton::Left
                        && !anchor.contains(&e.position)
                        && !overlay::covers(&outside, e.position, cx)
                        && let Some(f) = &close
                    {
                        f(window, cx);
                    }
                })
                .into_any_element();
            let region = handle.clone();
            Floated {
                content,
                width: Some(width),
                place: Box::new(move |size, _| {
                    let origin = geometry.origin(anchor, size, view, zoom);
                    region.set_region(Bounds { origin, size });
                    origin
                }),
            }
        })
    }
}

/// The hairline between groups of rows.
pub fn separator(cx: &App) -> gpui::Div {
    div()
        .flex_shrink_0()
        .h(u(1.0))
        .mx(u(6.0))
        .my(u(4.0))
        .bg(cx.theme().hair)
}

/// The window's zoomed width below which dialogs show one pane.
pub(crate) fn narrow(window: &Window, cx: &App, below: f32) -> bool {
    window.viewport_size().width <= zoomed(below, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn anchor(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(100.0), px(34.0)))
    }

    fn at(placement: Placement, align: Align, a: Bounds<Pixels>) -> (f32, f32) {
        let g = Geometry {
            placement,
            align,
            width: 300.0,
        };
        let view = size(px(1000.0), px(800.0));
        let p = g.origin(a, size(px(300.0), px(200.0)), view, 1.0);
        (p.x.into(), p.y.into())
    }

    #[test]
    fn placements_match_the_stylesheet() {
        use Placement::*;
        let a = anchor(400.0, 300.0);
        assert_eq!(at(Down, Align::Left, a), (400.0, 338.0));
        assert_eq!(at(Down, Align::Right, a), (200.0, 338.0));
        assert_eq!(at(Up, Align::Left, a), (400.0, 92.0));
        assert_eq!(at(Beside, Align::Left, a), (505.25, 134.0));
        assert_eq!(at(Float, Align::Left, a), (400.0, 338.0));
        assert_eq!(at(FloatUp, Align::Left, a), (400.0, 96.0));
    }

    #[test]
    fn a_floating_popover_turns_upward_and_stays_in_the_window() {
        let low = anchor(950.0, 700.0);
        assert_eq!(at(Placement::Float, Align::Left, low), (692.0, 496.0));
    }

    #[test]
    fn a_filled_list_is_at_least_its_minimum() {
        let g = Geometry {
            placement: Placement::FloatFill,
            align: Align::Right,
            width: 300.0,
        };
        let view = size(px(1000.0), px(800.0));
        assert_eq!(g.room(anchor(0.0, 0.0), view, 1.0).0, px(300.0));
    }
}
