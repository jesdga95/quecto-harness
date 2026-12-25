//! Text fields over the input engine of `gpui-base`, which does the editing:
//! undo, IME composition, selection and the clipboard. The owner keeps the
//! state entity and subscribes to its events.

use std::{path::PathBuf, rc::Rc};

use gpui::{
    AnyElement, App, AppContext, ClipboardEntry, ClipboardItem, Entity, Focusable, Hsla,
    InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use gpui_base::input::{Enter, Input, InputState, Paste, Textarea, TextareaState};
use theme::{ActiveTheme, FontExt, u};

use crate::badge::Label;
use crate::spell::MacSpellChecker;

/// The engine's own items, such as its editing actions.
pub use gpui_base::input as engine;
pub use gpui_base::input::{InputEvent, InputState as LineState, TextareaState as AreaState};

/// A single-line state.
pub fn line_state(
    placeholder: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let placeholder = placeholder.into();
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

/// A multi-line state that grows from `min_rows` to `max_rows` lines and then
/// scrolls, with spelling checked.
pub fn area_state(
    placeholder: impl Into<SharedString>,
    min_rows: usize,
    max_rows: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextareaState> {
    let placeholder = placeholder.into();
    // AppKit's checker answers on the main thread only, which tests are not on.
    let check = !cx.is_test();
    cx.new(|cx| {
        let state = TextareaState::new(window, cx)
            .auto_grow(min_rows, max_rows)
            .placeholder(placeholder);
        if check {
            state.spell_checker(MacSpellChecker)
        } else {
            state
        }
    })
}

/// Draws the placeholder of a boxed field built outside `TextField` in half the
/// text colour, as a browser does. Call it on each render.
pub fn box_placeholder(state: impl Into<TextState>, cx: &mut App) {
    let color = theme::fade(cx.theme().text, 0.5);
    tone_placeholder(&state.into(), color, cx);
}

fn tone_placeholder(state: &TextState, color: Hsla, cx: &mut App) {
    let style = engine::InputEditorStyle {
        muted_foreground: color,
        ..Default::default()
    };
    match state {
        TextState::Line(s) => s.update(cx, |s, _| s.set_editor_style(style)),
        TextState::Area(s) => s.update(cx, |s, _| s.set_editor_style(style)),
    }
}

#[derive(Clone)]
pub enum TextState {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

impl From<&Entity<InputState>> for TextState {
    fn from(state: &Entity<InputState>) -> Self {
        Self::Line(state.clone())
    }
}

impl From<&Entity<TextareaState>> for TextState {
    fn from(state: &Entity<TextareaState>) -> Self {
        Self::Area(state.clone())
    }
}

/// What a paste carried.
#[derive(Debug)]
pub enum Pasted {
    Text(String),
    Image(gpui::Image),
    Files(Vec<PathBuf>),
}

/// Reads a clipboard item. Files win over the names that come with them, and
/// an image over any text beside it.
pub fn pasted(item: &ClipboardItem) -> Option<Pasted> {
    let files: Vec<PathBuf> = item
        .entries()
        .iter()
        .filter_map(|e| match e {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
            _ => None,
        })
        .flatten()
        .collect();
    if !files.is_empty() {
        return Some(Pasted::Files(files));
    }
    item.entries()
        .iter()
        .find_map(|e| match e {
            ClipboardEntry::Image(image) => Some(Pasted::Image(image.clone())),
            _ => None,
        })
        .or_else(|| item.text().filter(|t| !t.is_empty()).map(Pasted::Text))
}

/// Answers whether it took the paste; if not, the field inserts the text.
type OnPaste = Rc<dyn Fn(&Pasted, &mut Window, &mut App) -> bool>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldStyle {
    /// Bordered, with a ring while it is focused.
    #[default]
    Box,
    /// No box of its own, inside a panel that has one.
    Bare,
}

#[derive(IntoElement)]
pub struct TextField {
    state: TextState,
    style: FieldStyle,
    label: Option<SharedString>,
    hint: Option<SharedString>,
    disabled: bool,
    invalid: bool,
    forced_focus: bool,
    row: bool,
    mono: bool,
    height: Option<f32>,
    leading: f32,
    trailing: Vec<AnyElement>,
    on_paste: Option<OnPaste>,
    ink_placeholder: bool,
}

impl TextField {
    pub fn new(state: impl Into<TextState>) -> Self {
        Self {
            state: state.into(),
            style: FieldStyle::Box,
            label: None,
            hint: None,
            disabled: false,
            invalid: false,
            forced_focus: false,
            row: false,
            mono: false,
            height: None,
            leading: 19.5,
            trailing: Vec::new(),
            on_paste: None,
            ink_placeholder: false,
        }
    }

    /// Draws a bare field's placeholder in half the text colour, as a boxed
    /// one has it, in place of the muted tone.
    pub fn ink_placeholder(mut self) -> Self {
        self.ink_placeholder = true;
        self
    }

    pub fn bare(mut self) -> Self {
        self.style = FieldStyle::Bare;
        self
    }

    /// Shown over the field.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Shown under the field.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Dims the field. Set the state read-only as well: a disabled state
    /// halves its text again.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// 34px high, to line up with the buttons of a row.
    pub fn row(mut self) -> Self {
        self.row = true;
        self
    }

    /// Text in the mono face.
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// The box's height, for a text area of a fixed size.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// The line height, 19.5 unless given.
    pub fn leading(mut self, leading: f32) -> Self {
        self.leading = leading;
        self
    }

    /// Draws the focus ring, for the gallery.
    pub fn forced_focus(mut self, forced: bool) -> Self {
        self.forced_focus = forced;
        self
    }

    /// Placed inside the box after the text.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    pub fn on_paste(
        mut self,
        f: impl Fn(&Pasted, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_paste = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (focused, multi, editor) = match &self.state {
            TextState::Line(s) => (
                s.read(cx).focus_handle(cx).is_focused(window),
                false,
                Input::new(s).into_any_element(),
            ),
            TextState::Area(s) => (
                s.read(cx).focus_handle(cx).is_focused(window),
                true,
                Textarea::new(s).into_any_element(),
            ),
        };
        let focused = focused || self.forced_focus;
        let t = cx.theme();
        let (accent, crit, muted, hair, page, ink) =
            (t.accent, t.crit, t.muted, t.hair, t.page, t.text);
        let boxed = self.style == FieldStyle::Box;
        let edge = if self.invalid { crit } else { hair };
        let on_paste = self.on_paste;
        // A bare field has the muted tone unless it asks for the ink.
        let half = boxed || self.ink_placeholder;
        let tone = if half { theme::fade(ink, 0.5) } else { muted };
        tone_placeholder(&self.state, tone, cx);

        let field = div()
            .relative()
            .flex()
            .items_center()
            .gap(u(2.0))
            .w_full()
            .min_w(gpui::px(0.0))
            .text_color(ink)
            .when(self.disabled, |d| {
                d.group_opacity(0.55).cursor_not_allowed()
            })
            .when(boxed, |d| {
                d.px(u(11.0))
                    .py(u(if self.row && !multi { 6.0 } else { 8.0 }))
                    .when(self.row && !multi, |d| d.h(u(34.0)))
                    .rounded(u(10.0))
                    .border(u(1.0))
                    .border_color(edge)
                    .bg(page)
                    .text_size(u(13.0))
                    .line_height(u(self.leading))
                    .when_some(self.height, |d, h| d.h(u(h)).items_start())
                    .when(self.mono, |d| d.mono(cx))
                    .when(!self.trailing.is_empty(), |d| d.pr(u(4.0)).py(u(3.0)))
            })
            // An Enter that sends goes on to the window, which would type it.
            .when(multi, |d| d.on_action(|_: &Enter, _, _| {}))
            .when_some(on_paste, |d, f| {
                d.capture_action(move |_: &Paste, window, cx| {
                    let taken = cx
                        .read_from_clipboard()
                        .and_then(|item| pasted(&item))
                        .is_some_and(|p| f(&p, window, cx));
                    if taken {
                        cx.stop_propagation();
                    }
                })
            })
            .child(div().flex_1().min_w(gpui::px(0.0)).child(editor))
            .children(self.trailing)
            // The 2px outline sits 1px inside the box's edge.
            .when(boxed && focused, |d| {
                d.child(crate::focus_outline(if self.invalid {
                    crit
                } else {
                    accent
                }))
            });

        if self.label.is_none() && self.hint.is_none() {
            return field.into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .min_w(gpui::px(0.0))
            .gap(u(5.25))
            .when_some(self.label, |d, label| d.child(Label::new(label)))
            .child(field)
            .when_some(self.hint, |d, hint| {
                d.child(
                    div()
                        .text_size(u(11.5))
                        .line_height(u(17.25))
                        .text_color(muted)
                        .child(hint),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
