//! A field that opens a list.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::{ActiveTheme, u};

use crate::base::{FocusNext, FocusPrevious, focus_for, focus_visible};
use crate::button::Force;
use crate::{Align, Icon, MenuRow, Placement, Popover};

/// What an inline field's list widens to.
const LIST: f32 = 300.0;

type Open = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// A field and its list. The trigger is a button showing `value` unless a field
/// of its own is given, such as a text field that can also be typed into.
#[derive(IntoElement)]
pub struct Picker {
    id: ElementId,
    label: SharedString,
    value: SharedString,
    field: Option<AnyElement>,
    inline: bool,
    open: bool,
    force: Force,
    header: Option<AnyElement>,
    on_open: Option<Open>,
    children: Vec<AnyElement>,
    /// The trigger's handle and the first row's, for Tab to pass between.
    keys: Option<(FocusHandle, FocusHandle)>,
}

impl Picker {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value: SharedString::default(),
            field: None,
            inline: false,
            open: false,
            force: Force::None,
            header: None,
            on_open: None,
            children: Vec::new(),
            keys: None,
        }
    }

    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = value.into();
        self
    }

    /// Replaces the button with a field of the caller's; the caret opens the
    /// list.
    pub fn field(mut self, field: impl IntoElement) -> Self {
        self.field = Some(field.into_any_element());
        self
    }

    /// Beside its heading: 168px wide, its list hanging from the right edge.
    pub fn inline(mut self) -> Self {
        self.inline = true;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn force(mut self, force: Force) -> Self {
        self.force = force;
        self
    }

    pub fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }

    /// Asked to open or close.
    pub fn on_open(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(f));
        self
    }
}

impl ParentElement for Picker {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (focus, first) = match self.keys {
            Some((trigger, first)) => (trigger, Some(first)),
            None => (focus_for(&self.id, window, cx), None),
        };
        let t = cx.theme();
        let (accent, hair, edge, page, ink, muted, ink_2) = (
            t.accent, t.hair, t.border_2, t.page, t.text, t.muted, t.text_2,
        );
        let ringed = self.open || self.force == Force::Focus || focus_visible(&focus, window);
        let hovered = self.force == Force::Hover;
        let (open, on_open) = (self.open, self.on_open);
        let toggle = {
            let on_open = on_open.clone();
            move |window: &mut Window, cx: &mut App| {
                if let Some(f) = &on_open {
                    f(!open, window, cx);
                }
            }
        };
        let custom = self.field.is_some();
        let caret = div()
            .id("caret")
            .absolute()
            .right(u(11.0))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .text_color(muted)
            .child(Icon::CaretDown.size(13.0))
            .when(custom, |d| {
                let toggle = toggle.clone();
                d.cursor_pointer()
                    .hover(move |s| s.text_color(ink_2))
                    .aria_label(self.label.clone())
                    .on_click(move |_, w, cx| toggle(w, cx))
            });
        let trigger = match self.field {
            Some(field) => div().relative().child(field).child(caret),
            None => div()
                .relative()
                .child(
                    div()
                        .id(self.id.clone())
                        .relative()
                        .flex()
                        .items_center()
                        .w_full()
                        .pl(u(11.0))
                        .pr(u(32.0))
                        .py(u(8.0))
                        .rounded(u(10.0))
                        .border(u(1.0))
                        .border_color(if hovered { edge } else { hair })
                        .bg(page)
                        .text_color(ink)
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .cursor_pointer()
                        .track_focus(&focus)
                        .aria_label(self.label.clone())
                        .hover(move |s| s.border_color(edge))
                        .child(div().flex_1().truncate().child(self.value))
                        .when(ringed, |d| d.child(crate::focus_outline(accent)))
                        .on_click({
                            let toggle = toggle.clone();
                            move |_, w, cx| toggle(w, cx)
                        }),
                )
                .child(caret),
        };
        // The list is painted last, so Tab would not reach it next by itself.
        let trigger = match first.filter(|_| open) {
            Some(first) => {
                let focus = focus.clone();
                trigger.on_action(move |_: &FocusNext, window, cx| {
                    if focus.is_focused(window) {
                        window.focus(&first, cx);
                    } else {
                        cx.propagate();
                    }
                })
            }
            None => trigger,
        };
        let trigger = if self.inline {
            trigger.w(u(168.0)).flex_shrink_0()
        } else {
            trigger.w_full()
        };
        let popover = Popover::new(
            ElementId::NamedChild(self.id.into(), "list".into()),
            trigger,
        )
        .open(open)
        .placement(Placement::FloatFill)
        .align(if self.inline {
            Align::Right
        } else {
            Align::Left
        })
        .width(if self.inline { LIST } else { 0.0 })
        .on_close(move |w, cx| {
            if let Some(f) = &on_open {
                f(false, w, cx);
            }
        });
        let mut popover = match self.header {
            Some(header) => popover.header(header),
            None => popover,
        };
        popover.extend(self.children);
        popover
    }
}

#[derive(Clone)]
pub struct Choose {
    pub label: SharedString,
    pub hint: Option<SharedString>,
}

impl Choose {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            hint: None,
        }
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A dropdown of a fixed list. It keeps its own open state.
#[derive(IntoElement)]
pub struct OptionPicker {
    id: ElementId,
    label: SharedString,
    options: Vec<Choose>,
    selected: usize,
    inline: bool,
    on_pick: Option<Pick>,
}

impl OptionPicker {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        options: Vec<Choose>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options,
            selected,
            inline: false,
            on_pick: None,
        }
    }

    pub fn inline(mut self) -> Self {
        self.inline = true;
        self
    }

    /// Hears a choice other than the one in force.
    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for OptionPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "open".into()),
            cx,
            |_, _| false,
        );
        let selected = self.selected.min(self.options.len().saturating_sub(1));
        let value = self
            .options
            .get(selected)
            .map(|o| o.label.clone())
            .unwrap_or_default();
        let mut handle = |name: String| {
            window
                .use_keyed_state(
                    ElementId::NamedChild(self.id.clone().into(), name.into()),
                    cx,
                    |_, cx| cx.focus_handle().tab_stop(true),
                )
                .read(cx)
                .clone()
        };
        let trigger = handle("trigger".into());
        let rows: Vec<FocusHandle> = (0..self.options.len())
            .map(|i| handle(format!("row:{i}")))
            .collect();
        let set = open.clone();
        let mut picker = Picker::new(self.id, self.label)
            .value(value)
            .open(*open.read(cx))
            .on_open({
                let (trigger, rows) = (trigger.clone(), rows.clone());
                move |to, window, cx| {
                    if !to && rows.iter().any(|r| r.is_focused(window)) {
                        window.focus(&trigger, cx);
                    }
                    set.update(cx, |v, cx| {
                        *v = to;
                        cx.notify();
                    })
                }
            });
        picker.keys = rows.first().map(|first| (trigger.clone(), first.clone()));
        if self.inline {
            picker = picker.inline();
        }
        let on_pick = self.on_pick;
        picker.extend(self.options.into_iter().enumerate().map(|(i, option)| {
            let (open, on_pick, trigger) = (open.clone(), on_pick.clone(), trigger.clone());
            let row = MenuRow::new(("option", i), option.label)
                .checked(i == selected)
                .handle(rows[i].clone());
            let row = match option.hint {
                Some(hint) => row.hint(hint),
                None => row,
            }
            .on_click({
                let (open, trigger) = (open.clone(), trigger.clone());
                move |_, window, cx| {
                    window.focus(&trigger, cx);
                    open.update(cx, |v, cx| {
                        *v = false;
                        cx.notify();
                    });
                    if i != selected
                        && let Some(f) = &on_pick
                    {
                        f(i, window, cx);
                    }
                }
            });
            // Shift and Tab from the first row goes back to the field, and Tab
            // from the last one goes on to whatever follows the field.
            let (first, last) = (i == 0, i + 1 == rows.len());
            let (back, on) = (trigger.clone(), trigger);
            div()
                .flex_shrink_0()
                .child(row)
                .on_action(move |_: &FocusPrevious, window, cx| {
                    if first {
                        window.focus(&back, cx);
                    } else {
                        cx.propagate();
                    }
                })
                .on_action(move |_: &FocusNext, window, cx| {
                    if !last {
                        return cx.propagate();
                    }
                    window.focus(&on, cx);
                    open.update(cx, |v, cx| {
                        *v = false;
                        cx.notify();
                    });
                    window.focus_next(cx);
                })
                .into_any_element()
        }));
        picker
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, KeyUpEvent, Keystroke, Render, TestAppContext, VisualTestContext};

    use super::*;

    struct Form(Rc<Cell<usize>>);

    impl Render for Form {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picked = self.0.clone();
            let options = ["One", "Two", "Three"].map(Choose::new).to_vec();
            div()
                .child(
                    OptionPicker::new("select", "Select", options, picked.get())
                        .on_pick(move |i, _, _| picked.set(i)),
                )
                .child(crate::Button::new("after").label("After"))
        }
    }

    fn keys(cx: &mut VisualTestContext, keys: &'static str) {
        for key in keys.split(' ') {
            cx.simulate_keystrokes(key);
            // A keyboard click is made when the key comes back up.
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse(key).expect("a key"),
            });
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_list_is_picked_from_by_keyboard(cx: &mut TestAppContext) {
        cx.update(|cx| {
            theme::init(cx).expect("the theme loads");
            crate::init(cx);
        });
        let picked = Rc::new(Cell::new(0));
        let held = picked.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Form(held));
        cx.update(|window, cx| {
            // The bound actions act on the active window.
            window.activate_window();
            window.focus_next(cx);
        });
        cx.run_until_parked();
        keys(cx, "enter tab tab enter");
        assert_eq!(picked.get(), 1, "the second row");
        keys(cx, "enter tab tab tab enter");
        assert_eq!(picked.get(), 2, "focus was back on the field");
        // Back out to the field, which closes the list and opens it again.
        keys(cx, "enter tab shift-tab enter enter tab enter");
        assert_eq!(picked.get(), 0, "the first row");
    }
}
