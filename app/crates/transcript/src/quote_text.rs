//! A quoted passage as wrapped lines that take part in the selection.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AvailableSpace, Bounds, CursorStyle, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, IndentAdjustment, InspectorElementId, LayoutId, LineFragment, Pixels,
    ShapedLine, SharedString, Style, TextAlign, TextRun, Window, point, px, size,
};
use text::TextId;
use theme::zoomed;

/// One part of a quote row's text, starting `offset` bytes into it.
pub struct QuoteText {
    pub row: TextId,
    pub offset: usize,
    pub text: SharedString,
    /// Font size and line height in CSS px.
    pub size: f32,
    pub line: f32,
    pub color: Hsla,
    /// The most lines drawn; the last then ends in an ellipsis.
    pub clamp: Option<usize>,
}

type Lines = Rc<RefCell<Vec<(usize, ShapedLine)>>>;

fn shape(text: &str, font_size: Pixels, color: Hsla, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: gpui::font(theme::SANS),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), font_size, &[run], None)
}

/// Where each drawn line starts in `text`, shaped, wrapped to `width`.
fn wrap(
    text: &str,
    width: Option<Pixels>,
    font_size: Pixels,
    color: Hsla,
    clamp: Option<usize>,
    window: &Window,
) -> Vec<(usize, ShapedLine)> {
    let mut spans = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let mut start = 0;
        if let Some(width) = width {
            let mut wrapper = window
                .text_system()
                .line_wrapper(gpui::font(theme::SANS), font_size);
            let fragments = [LineFragment::text(line)];
            for boundary in wrapper.wrap_line(&fragments, width, IndentAdjustment::NoIndent) {
                spans.push((at + start, &line[start..boundary.ix]));
                start = boundary.ix;
            }
        }
        spans.push((at + start, &line[start..]));
        at += line.len() + 1;
    }
    let cut = clamp.filter(|&most| spans.len() > most);
    spans.truncate(cut.unwrap_or(spans.len()));
    let last = spans.len().saturating_sub(1);
    spans
        .into_iter()
        .enumerate()
        .map(|(i, (start, line))| {
            if cut.is_none() || i != last {
                return (start, shape(line, font_size, color, window));
            }
            let mut kept = line.trim_end();
            loop {
                let shaped = shape(&format!("{kept}\u{2026}"), font_size, color, window);
                if width.is_none_or(|w| shaped.width <= w) || kept.is_empty() {
                    return (start, shaped);
                }
                let mut chars = kept.chars();
                chars.next_back();
                kept = chars.as_str();
            }
        })
        .collect()
}

impl Element for QuoteText {
    type RequestLayoutState = Lines;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Lines) {
        let lines = Lines::default();
        let held = lines.clone();
        let (text, color, clamp) = (self.text.clone(), self.color, self.clamp);
        let (font_size, height) = (zoomed(self.size, cx), zoomed(self.line, cx));
        let id =
            window.request_measured_layout(Style::default(), move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let wrapped = wrap(&text, width, font_size, color, clamp, window);
                let widest = wrapped.iter().map(|l| l.1.width).fold(px(0.0), Pixels::max);
                let tall = height * wrapped.len() as f32;
                *held.borrow_mut() = wrapped;
                size(width.unwrap_or(widest), tall)
            });
        (id, lines)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Lines,
        window: &mut Window,
        _: &mut App,
    ) -> Hitbox {
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        lines: &mut Lines,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
        let height = zoomed(self.line, cx);
        for (i, (start, line)) in lines.borrow().iter().enumerate() {
            let origin = point(bounds.left(), bounds.top() + height * i as f32);
            text::paint_line(
                self.row,
                self.offset + start,
                line,
                origin,
                height,
                window,
                cx,
            );
            if let Err(e) = line.paint(origin, height, TextAlign::Left, None, window, cx) {
                eprintln!("A quoted line could not be drawn: {e:#}");
            }
        }
    }
}

#[cfg(all(test, feature = "headless"))]
mod tests {
    use gpui::{Context, IntoElement, Modifiers, MouseButton, ParentElement, Render};
    use gpui::{Styled, TestAppContext, div};
    use text::{Place, Row};
    use theme::ActiveTheme as _;

    use super::*;

    const ROW: TextId = TextId(7);
    const PASSAGE: &str = "first line of it\nsecond line of it";

    struct Quoted;

    impl Render for Quoted {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            text::area(
                0,
                div().w(px(400.0)).child(QuoteText {
                    row: ROW,
                    offset: 0,
                    text: PASSAGE.into(),
                    size: 12.0,
                    line: 20.0,
                    color: cx.theme().text,
                    clamp: Some(3),
                }),
            )
        }
    }

    #[gpui::test]
    fn a_drag_starting_in_a_quote_selects_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            theme::init(cx).expect("theme");
            text::init(cx).expect("fonts");
            let place = Place {
                scope: 0,
                order: 0,
                quotable: false,
            };
            text::set_row(cx, ROW, place, Row::Text(PASSAGE.into()));
            text::set_document(cx, 0, vec![ROW]);
        });
        let (_, cx) = cx.add_window_view(|_, _| Quoted);
        cx.run_until_parked();
        let (from, to) = (point(px(0.0), px(10.0)), point(px(399.0), px(30.0)));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        let copied = cx.update(|window, cx| text::selection(window, cx).map(|s| s.0));
        assert_eq!(copied.as_deref(), Some(PASSAGE));
    }
}
