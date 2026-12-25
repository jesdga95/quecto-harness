//! Text fields that tell their owner what was typed, and the taller box of a
//! text area.

use gpui::{
    App, AppContext as _, Context, Div, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use theme::{ActiveTheme, FontExt, u};
use ui::input::{AreaState, InputEvent, LineState, area_state, engine, line_state};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed {
    Change,
    Enter,
    Blur,
}

fn typed(event: &InputEvent) -> Option<Typed> {
    match event {
        InputEvent::Change => Some(Typed::Change),
        InputEvent::PressEnter { .. } => Some(Typed::Enter),
        InputEvent::Blur => Some(Typed::Blur),
        _ => None,
    }
}

pub struct Line {
    pub state: Entity<LineState>,
    _typed: Subscription,
}

impl Line {
    /// `heard` runs for what the person does, never for [`Line::set`].
    pub fn new<T: 'static>(
        placeholder: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<T>,
        mut heard: impl FnMut(&mut T, Typed, String, &mut Window, &mut Context<T>) + 'static,
    ) -> Line {
        let state = line_state(placeholder.to_owned(), window, cx);
        state.update(cx, |s, cx| s.set_value(value.to_owned(), window, cx));
        let subscription =
            cx.subscribe_in(&state, window, move |owner, state, event, window, cx| {
                if let Some(what) = typed(event) {
                    let text = state.read(cx).value().to_string();
                    heard(owner, what, text, window, cx);
                }
            });
        Line {
            state,
            _typed: subscription,
        }
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn set(&self, value: &str, window: &mut Window, cx: &mut App) {
        if self.text(cx) != value {
            self.state
                .update(cx, |s, cx| s.set_value(value.to_owned(), window, cx));
        }
    }
}

pub struct Area {
    pub state: Entity<AreaState>,
    _typed: Subscription,
}

impl Area {
    /// `rows` lines at least and at most. `spell` underlines misspelt words.
    pub fn new<T: 'static>(
        placeholder: &str,
        value: &str,
        rows: (usize, usize),
        spell: bool,
        window: &mut Window,
        cx: &mut Context<T>,
        mut heard: impl FnMut(&mut T, Typed, String, &mut Window, &mut Context<T>) + 'static,
    ) -> Area {
        let state = if spell {
            area_state(placeholder.to_owned(), rows.0, rows.1, window, cx)
        } else {
            let placeholder = placeholder.to_owned();
            cx.new(|cx| {
                AreaState::new(window, cx)
                    .auto_grow(rows.0, rows.1)
                    .placeholder(placeholder)
            })
        };
        state.update(cx, |s, cx| s.set_value(value.to_owned(), window, cx));
        let subscription =
            cx.subscribe_in(&state, window, move |owner, state, event, window, cx| {
                if let Some(what) = typed(event) {
                    let text = state.read(cx).value().to_string();
                    heard(owner, what, text, window, cx);
                }
            });
        Area {
            state,
            _typed: subscription,
        }
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn set(&self, value: &str, window: &mut Window, cx: &mut App) {
        if self.text(cx) != value {
            self.state
                .update(cx, |s, cx| s.set_value(value.to_owned(), window, cx));
        }
    }

    /// The area in the input's box, `line` CSS pixels to a line.
    pub fn boxed(&self, mono: bool, line: f32, window: &Window, cx: &mut App) -> Div {
        ui::box_placeholder(&self.state, cx);
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let t = cx.theme();
        let (hair, page, ink, accent) = (t.hair, t.page, t.text, t.accent);
        div()
            .relative()
            .w_full()
            .px(u(11.0))
            .py(u(8.0))
            .rounded(u(10.0))
            .border(u(1.0))
            .border_color(hair)
            .bg(page)
            .text_color(ink)
            .text_size(u(13.0))
            .line_height(u(line))
            .when(mono, |d| d.mono(cx))
            // An Enter that sends goes on to the window, which would type it.
            .on_action(|_: &engine::Enter, _, _| {})
            .child(engine::Textarea::new(&self.state).into_any_element())
            .when(focused, |d| d.child(ui::focus_outline(accent)))
    }
}
