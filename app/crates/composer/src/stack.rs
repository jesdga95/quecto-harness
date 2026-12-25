//! What sits on the composer: the queued messages in a card of their own, and
//! the model's todo list as the top of the box.

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, Context, Corners, Div, Gradient, Hsla, SharedString, canvas, div,
    fill, point, px, size,
};
use state::client::protocol::TodoStatus;
use state::client::{Steer, Todo, TurnStatus};
use theme::{ActiveTheme as _, FontExt as _, motion, u};
use ui::{Icon, Tooltip, transition};

use crate::{Composer, running};

/// The line a queued message is listed by.
fn summary(steer: &Steer) -> SharedString {
    let first = steer.text.split('\n').next().unwrap_or_default();
    match (first.is_empty(), steer.files.len()) {
        (false, _) => first.to_owned().into(),
        (true, 1) => "1 file".into(),
        (true, n) => format!("{n} files").into(),
    }
}

/// The 14px square with a 2px dotted edge.
fn dotted(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let unit = bounds.size.width / 14.0;
            let dot = size(unit * 2.0, unit * 2.0);
            // Half a pixel down, where the row's centring lands in a browser.
            let at = |x: f32, y: f32| bounds.origin + point(unit * x, unit * y + px(0.5));
            // Where a rounded dotted border puts them on a square this size.
            let dots = [
                (2.0, 0.0),
                (6.0, 0.0),
                (10.0, 0.0),
                (2.0, 12.0),
                (6.0, 12.0),
                (10.0, 12.0),
                (0.0, 5.0),
                (0.0, 9.0),
                (12.0, 4.5),
                (12.0, 8.5),
            ];
            for (x, y) in dots {
                let quad = fill(gpui::Bounds::new(at(x, y), dot), color);
                window.paint_quad(quad.corner_radii(unit * 0.5));
            }
        },
    )
    .size(u(14.0))
    .flex_none()
}

/// The todo list's spinner, a 2px ring with a segment running round it.
fn spinner(id: impl Into<gpui::ElementId>, run: Hsla, track: Hsla) -> impl IntoElement {
    div().size(u(14.0)).flex_none().with_animation(
        id,
        Animation::new(motion::SPINNER).repeat(),
        move |d, turn| {
            d.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let unit = bounds.size.width / 14.0;
                        let stops = [(0.0, run), (0.24, run), (0.24, track), (1.0, track)];
                        let ring =
                            Gradient::conic(point(0.5, 0.5), turn * 360.0, stops).ring(unit * 2.0);
                        window.paint_gradient(bounds, Corners::all(unit * 3.5), &ring);
                    },
                )
                .size(u(14.0)),
            )
        },
    )
}

/// The caret of a head that folds, turned down while open.
fn caret(
    id: &'static str,
    open: bool,
    color: Hsla,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Div {
    let turn = transition::number(
        &id.into(),
        "turn",
        if open { 1.0 } else { 0.0 },
        motion::FIELD,
        window,
        cx,
    );
    div().flex_none().child(
        Icon::CaretRight
            .size(13.0)
            .color(color)
            .rotate(turn * std::f32::consts::FRAC_PI_2),
    )
}

/// A 14px square with a solid 2px edge around a mark.
fn mark_box(edge: Hsla, icon: Icon, size: f32) -> Div {
    div()
        .size(u(14.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(u(3.5))
        .border(u(2.0))
        .border_color(edge)
        .child(icon.size(size).color(edge))
}

impl Composer {
    pub(crate) fn queue(&self, window: &mut gpui::Window, cx: &mut Context<Self>) -> Option<Div> {
        let session = self.store.session.read(cx);
        let waiting: Vec<Steer> = session
            .steers
            .iter()
            .filter(|s| s.id != session.editing)
            .cloned()
            .collect();
        if waiting.is_empty() {
            return None;
        }
        let note = if session.status == TurnStatus::Compacting {
            "Sent after the compaction"
        } else {
            "Sent after the current step"
        };
        let asking = session.pending_question().is_some();
        let open = self.queue_open;
        let t = cx.theme();
        let (ink, ink_2, muted, border, border_2) =
            (t.text, t.text_2, t.muted, t.border, t.border_2);
        let (glass, blur) = (t.glass, theme::zoomed(22.0, cx));

        let head = div()
            .debug_selector(|| "queue.head".into())
            .id("queue-head")
            .flex()
            .items_center()
            .gap(u(8.0))
            .w_full()
            .pt(u(6.0))
            .pr(u(8.0))
            .pb(u(4.0))
            .cursor_pointer()
            .text_size(u(12.5))
            .line_height(u(18.75))
            .text_color(ink_2)
            .on_click(cx.listener(|this, _, _, cx| {
                this.queue_open = !this.queue_open;
                cx.notify();
            }))
            .child(div().medium().text_color(ink).child("Queued messages"))
            .child(div().text_color(muted).child(note))
            .child(div().flex_1())
            .child(caret("queue-caret", open, border_2, window, cx));

        let rows = waiting.into_iter().map(|steer| {
            let text = summary(&steer);
            let dim = steer.text.is_empty() || asking;
            let full: SharedString = steer.text.clone().into();
            div()
                .flex()
                .items_center()
                .gap(u(8.0))
                .min_h(u(30.0))
                .child(dotted(border_2))
                .child(
                    div()
                        .id(SharedString::from(format!("queue-text:{}", steer.id)))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .text_color(ink_2)
                        .when(!full.is_empty(), |d| d.tooltip(Tooltip::text(full)))
                        .child(text),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(u(2.0))
                        .child(self.queue_act(
                            "send_now",
                            &steer.id,
                            Icon::ArrowRight,
                            "Send now",
                            false,
                            false,
                            cx,
                            |s, id, cx| s.send_steer_now(id, cx),
                        ))
                        .child(self.queue_act(
                            "edit",
                            &steer.id,
                            Icon::PencilSimple,
                            "Edit",
                            dim,
                            false,
                            cx,
                            |s, id, cx| s.edit_steer(&id, cx),
                        ))
                        .child(self.queue_act(
                            "delete",
                            &steer.id,
                            Icon::Trash,
                            "Delete",
                            false,
                            true,
                            cx,
                            |s, id, cx| s.delete_steer(id, cx),
                        )),
                )
        });
        let rows: Vec<_> = if open { rows.collect() } else { Vec::new() };

        Some(
            div()
                .flex()
                .flex_col()
                .mb(u(10.0))
                .pt(u(4.0))
                .pr(u(8.0))
                .pb(u(6.0))
                .pl(u(16.0))
                .border(u(1.0))
                .border_color(border)
                .rounded(u(22.0))
                .bg(glass)
                .backdrop_blur(blur)
                .backdrop_saturate(1.4)
                .child(head)
                .children(rows),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_act(
        &self,
        verb: &'static str,
        steer: &str,
        icon: Icon,
        label: &'static str,
        disabled: bool,
        danger: bool,
        cx: &mut Context<Self>,
        run: impl Fn(&state::Store, String, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let t = cx.theme();
        let (muted, ink, hair, crit, crit_bg) = (t.muted, t.text, t.hair, t.crit, t.crit_bg);
        let (bg, fg) = if danger { (crit_bg, crit) } else { (hair, ink) };
        let id = steer.to_owned();
        let name = format!("queue.{verb}:{id}");
        let store = self.store.clone();
        let selector = name.clone();
        div()
            .debug_selector(move || selector.clone())
            .id(SharedString::from(name))
            .size(u(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(u(7.0))
            .text_color(muted)
            .child(icon.size(14.0))
            .tooltip(Tooltip::text(label))
            .when(disabled, |d| d.group_opacity(0.4))
            .when(!disabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(bg).text_color(fg))
                    .on_click(move |_, _, cx| run(&store, id.clone(), cx))
            })
    }

    pub(crate) fn todos(&self, window: &mut gpui::Window, cx: &mut Context<Self>) -> Option<Div> {
        let session = self.store.session.read(cx);
        if session.todos.is_empty() {
            return None;
        }
        let todos: Vec<Todo> = session.todos.clone();
        let live = running(session.status);
        let done = todos
            .iter()
            .filter(|t| t.status == TodoStatus::Completed)
            .count();
        let current = todos.iter().find(|t| t.status == TodoStatus::InProgress);
        let now: SharedString = current.map_or("Plan".into(), |t| t.content.clone().into());
        let spinning = live && current.is_some();
        let open = self.todos_open;
        let t = cx.theme();
        let (ink, ink_2, muted, hair, border_2) = (t.text, t.text_2, t.muted, t.hair, t.border_2);
        let (brace, mono) = (t.mode_brace, t.mono());

        let head = div()
            .debug_selector(|| "todos.head".into())
            .id("todos-head")
            .flex()
            .items_start()
            .gap(u(8.0))
            .w_full()
            .px(u(16.0))
            .py(u(11.0))
            .cursor_pointer()
            .text_size(u(13.0))
            .line_height(u(19.5))
            .text_color(ink)
            .on_click(cx.listener(|this, _, _, cx| {
                this.todos_open = !this.todos_open;
                cx.notify();
            }))
            .child(
                div()
                    .size(u(14.0))
                    .mt(u(2.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|d| {
                        if spinning {
                            d.child(spinner("todos-now", brace, border_2))
                        } else {
                            d.child(Icon::ListChecks.size(14.0).color(muted))
                        }
                    }),
            )
            .child(div().flex_1().min_w(px(0.0)).truncate().child(now))
            .child(
                div()
                    .self_center()
                    .font_family(mono)
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(muted)
                    .child(format!("{done}/{}", todos.len())),
            )
            .child(caret("todos-caret", open, border_2, window, cx).self_center());

        let list = open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(u(3.5))
                .px(u(17.5))
                .pb(u(10.5))
                .children(todos.iter().enumerate().map(|(i, todo)| {
                    let mark = match todo.status {
                        TodoStatus::Completed => mark_box(border_2, Icon::Check, 8.0)
                            .text_color(muted)
                            .into_any_element(),
                        TodoStatus::InProgress if live => {
                            spinner(("todo", i), brace, border_2).into_any_element()
                        }
                        TodoStatus::InProgress => {
                            mark_box(brace, Icon::CaretRight, 10.0).into_any_element()
                        }
                        _ => dotted(border_2).into_any_element(),
                    };
                    let finished = todo.status == TodoStatus::Completed;
                    let ink = match todo.status {
                        TodoStatus::Completed => muted,
                        TodoStatus::InProgress => ink,
                        _ => ink_2,
                    };
                    div()
                        .flex()
                        .items_start()
                        .gap(u(8.0))
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .text_color(ink)
                        .child(div().mt(u(2.0)).flex_none().child(mark))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .when(finished, |d| {
                                    d.line_through().text_decoration_color(border_2)
                                })
                                .child(SharedString::from(todo.content.clone())),
                        )
                }))
        });

        // Edge to edge across the box, past its padding.
        Some(
            div()
                .flex()
                .flex_col()
                .mt(u(-10.0))
                .mx(u(-10.0))
                .mb(u(8.0))
                .border_b(u(1.0))
                .border_color(hair)
                .child(head)
                .children(list),
        )
    }
}
