//! The plan the model keeps: three states in the same 14px square.

use client::Todo;
use client::protocol::TodoStatus;
use gpui::prelude::*;
use gpui::{
    App, ElementId, Hsla, IntoElement, PathBuilder, RenderOnce, StrikethroughStyle, StyledText,
    TextRun, Window, canvas, div, point, px,
};
use theme::{ActiveTheme as _, u};
use ui::{Spinner, TodoMark, todo_box};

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

/// The dotted square of a step not started.
fn pending(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let unit = bounds.size.width / 14.0;
            let at = |x: f32, y: f32| bounds.origin + point(unit * x, unit * y);
            // A 2px stroke inside the square, its corners at 3.5px.
            let mut square = PathBuilder::stroke(unit * 2.0).dash_array(&[unit * 2.0, unit * 2.0]);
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
                    TodoStatus::Completed => (
                        todo_box(TodoMark::Done, border_2, muted).into_any_element(),
                        muted,
                    ),
                    TodoStatus::InProgress => (
                        todo_box(TodoMark::Doing, mark, mark).into_any_element(),
                        ink,
                    ),
                    _ => (pending(border_2).into_any_element(), ink_2),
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
