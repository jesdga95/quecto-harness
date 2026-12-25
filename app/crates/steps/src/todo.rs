//! The plan the model keeps: three states in the same 14px square.

use client::Todo;
use client::protocol::TodoStatus;
use gpui::prelude::*;
use gpui::{
    App, ElementId, Hsla, IntoElement, PathBuilder, RenderOnce, StrikethroughStyle, StyledText,
    TextRun, Window, canvas, div, point, px,
};
use theme::{ActiveTheme as _, u};
use ui::Spinner;

#[derive(IntoElement)]
pub struct TodoList {
    id: ElementId,
    todos: Vec<Todo>,
    live: bool,
}

impl TodoList {
    pub fn new(id: impl Into<ElementId>, todos: Vec<Todo>) -> TodoList {
        TodoList {
            id: id.into(),
            todos,
            live: false,
        }
    }

    /// Set while the turn runs, so the step in hand spins only then.
    pub fn live(mut self, live: bool) -> TodoList {
        self.live = live;
        self
    }
}

#[derive(Clone, Copy)]
enum Box {
    Pending,
    Doing,
    Done,
}

/// The square: dotted while pending, with a chevron in hand, a tick when done.
fn marker(kind: Box, color: Hsla, ink: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let unit = bounds.size.width / 14.0;
            let at = |x: f32, y: f32| bounds.origin + point(unit * x, unit * y);
            // A 2px stroke inside the square, its corners at 3.5px.
            let mut square = PathBuilder::stroke(unit * 2.0);
            if let Box::Pending = kind {
                square = square.dash_array(&[unit * 2.0, unit * 2.0]);
            }
            square.move_to(at(3.5, 1.0));
            square.line_to(at(10.5, 1.0));
            square.curve_to(at(13.0, 3.5), at(13.0, 1.0));
            square.line_to(at(13.0, 10.5));
            square.curve_to(at(10.5, 13.0), at(13.0, 13.0));
            square.line_to(at(3.5, 13.0));
            square.curve_to(at(1.0, 10.5), at(1.0, 13.0));
            square.line_to(at(1.0, 3.5));
            square.curve_to(at(3.5, 1.0), at(1.0, 1.0));
            if let Ok(path) = square.build() {
                window.paint_path(path, color);
            }
            // The glyphs are drawn on a 24 unit grid at 8px and 10px.
            let (size, points): (f32, &[(f32, f32)]) = match kind {
                Box::Pending => return,
                Box::Done => (8.0, &[(20.0, 6.0), (9.0, 17.0), (4.0, 12.0)]),
                Box::Doing => (10.0, &[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]),
            };
            let scale = size / 24.0;
            let from = (14.0 - size) / 2.0;
            let mut glyph = PathBuilder::stroke(unit * (3.2 * scale));
            for (i, (x, y)) in points.iter().enumerate() {
                let p = at(from + x * scale, from + y * scale);
                if i == 0 {
                    glyph.move_to(p);
                } else {
                    glyph.line_to(p);
                }
            }
            if let Ok(path) = glyph.build() {
                window.paint_path(path, ink);
            }
        },
    )
    .size(u(14.0))
    .flex_shrink_0()
}

impl RenderOnce for TodoList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let (muted, ink, ink_2, border_2, mark) =
            (t.muted, t.text, t.text_2, t.border_2, t.mode_mark);
        let font = window.text_style().font();
        let zoom = t.zoom();
        let (id, live) = (self.id, self.live);
        div()
            .flex()
            .flex_col()
            .gap(u(4.0))
            .children(self.todos.into_iter().enumerate().map(|(i, todo)| {
                let (box_, color) = match todo.status {
                    TodoStatus::Completed => (marker(Box::Done, border_2, muted), muted),
                    TodoStatus::InProgress => (marker(Box::Doing, mark, mark), ink),
                    _ => (marker(Box::Pending, border_2, muted), ink_2),
                };
                let spins = live && todo.status == TodoStatus::InProgress;
                let done = todo.status == TodoStatus::Completed;
                let run = TextRun {
                    len: todo.content.len(),
                    font: font.clone(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: done.then_some(StrikethroughStyle {
                        thickness: px(zoom),
                        color: Some(border_2),
                    }),
                };
                let text = StyledText::new(todo.content).with_runs(vec![run]);
                div()
                    .flex()
                    .items_start()
                    .gap(u(8.0))
                    .text_size(u(13.0))
                    .line_height(u(19.5))
                    .child(div().mt(u(2.0)).flex_shrink_0().map(|d| {
                        if spins {
                            let spinner =
                                ElementId::NamedChild(id.clone().into(), format!("spin{i}").into());
                            d.child(Spinner::new(spinner).color(mark))
                        } else {
                            d.child(box_)
                        }
                    }))
                    .child(div().min_w_0().flex_1().child(text))
            }))
    }
}
