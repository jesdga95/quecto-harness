//! The notes every conversation starts with. Only the rows in view are built.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement,
    Styled, Window, div, list, prelude::FluentBuilder, px,
};
use state::drafts;
use theme::{ActiveTheme, u};
use ui::{Button, EmptyState, Icon, IconButton, TextField, input::engine};

use super::{SettingsDialog, View as PaneView};
use crate::css;
use crate::fields::{Area, Line, Typed};

/// What a row of the pane shows.
#[derive(Clone, Copy)]
enum Row {
    Problem,
    Note(usize),
    Add,
    Count,
}

pub(super) struct View {
    list: ListState,
    /// The editor of a note, made when its row first comes into view.
    notes: Vec<Option<Area>>,
    add: Line,
}

impl View {
    pub(super) fn new(
        notes: Option<&[String]>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> View {
        let add = Line::new(
            "Add a note",
            "",
            window,
            cx,
            |this: &mut SettingsDialog, what, _, window, cx| {
                if what == Typed::Enter {
                    this.add_note(window, cx);
                }
                cx.notify();
            },
        );
        View {
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            notes: notes.unwrap_or_default().iter().map(|_| None).collect(),
            add,
        }
    }
}

impl SettingsDialog {
    /// How far the notes have scrolled, in pixels.
    pub(crate) fn notes_offset(&self) -> f32 {
        match &self.view {
            Some(PaneView::Memory(view)) => {
                -f32::from(view.list.scroll_px_offset_for_scrollbar().y)
            }
            _ => 0.0,
        }
    }

    /// A note typed and not yet added is part of what Save writes.
    pub(super) fn add_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PaneView::Memory(view)) = &mut self.view else {
            return;
        };
        let note = view.add.text(cx).trim().to_owned();
        let Some(notes) = &mut self.notes else {
            return;
        };
        if note.is_empty() {
            return;
        }
        view.add.set("", window, cx);
        notes.push(note);
        view.notes.push(None);
        cx.notify();
    }

    fn delete_note(&mut self, i: usize, cx: &mut Context<Self>) {
        let (Some(PaneView::Memory(view)), Some(notes)) = (&mut self.view, &mut self.notes) else {
            return;
        };
        if i >= notes.len() {
            return;
        }
        notes.remove(i);
        // Each editor hears for one index, so those after it are made again.
        view.notes.truncate(i);
        view.notes.resize_with(notes.len(), || None);
        cx.notify();
    }

    /// How many rows the list has, and which one is at `ix`.
    fn note_rows(&self) -> usize {
        let Some(notes) = &self.notes else {
            return usize::from(!self.problem.is_empty());
        };
        let counted = drafts::memory_bytes(notes) > drafts::MEMORY_LIMIT * 4 / 5;
        usize::from(!self.problem.is_empty()) + notes.len() + 1 + usize::from(counted)
    }

    fn note_row(&self, ix: usize) -> Option<Row> {
        let lead = usize::from(!self.problem.is_empty());
        if ix < lead {
            return Some(Row::Problem);
        }
        let n = self.notes.as_ref()?.len();
        Some(match ix - lead {
            i if i < n => Row::Note(i),
            i if i == n => Row::Add,
            _ => Row::Count,
        })
    }

    pub(super) fn memory_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.notes.as_ref().is_some_and(Vec::is_empty) && self.problem.is_empty();
        let count = self.note_rows();
        let Some(PaneView::Memory(view)) = &self.view else {
            return div().into_any_element();
        };
        if empty {
            return self.no_notes(&view.add, cx);
        }
        let have = view.list.item_count();
        if have != count {
            if have == 0 {
                view.list.reset(count);
            } else {
                view.list.splice(0..have, count);
            }
        }
        let state = view.list.clone();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(
                list(state.clone(), cx.processor(Self::memory_row))
                    .flex_1()
                    .size_full(),
            )
            .child(ui::scrollbar(&state, false, cx))
            .into_any_element()
    }

    fn no_notes(&self, add: &Line, cx: &mut Context<Self>) -> AnyElement {
        let typed = add.text(cx).trim().is_empty();
        let form = div()
            .flex()
            .items_center()
            .gap(u(7.0))
            .mt(u(10.5))
            .w_full()
            .max_w(u(380.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(css::named("memory.add", TextField::new(&add.state).row())),
            )
            .child(
                Button::new("note-add")
                    .label("Add")
                    .tall()
                    .disabled(typed)
                    .on_click(cx.listener(|d, _, w, cx| d.add_note(w, cx))),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .px(u(21.0))
            .pt(u(14.0))
            .pb(u(21.0))
            .child(
                EmptyState::new(
                    Icon::NotePencil,
                    "No notes yet",
                    "Notes here start every new conversation.",
                )
                .child(form),
            )
            .into_any_element()
    }

    fn memory_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.note_row(ix) else {
            return div().into_any_element();
        };
        let first = ix == 0;
        let last = ix + 1 == self.note_rows();
        let hair = cx.theme().hair;
        let muted = cx.theme().muted;
        let outer = div()
            .flex()
            .flex_col()
            .w_full()
            .px(u(21.0))
            .when(first, |d| d.pt(u(14.0)))
            .when(last, |d| d.pb(u(21.0)));
        match row {
            Row::Problem => outer
                .pb(u(12.25))
                .child(
                    css::text(
                        12.0,
                        format!("{}. Notes saved here replace the file.", self.problem),
                    )
                    .text_color(cx.theme().crit),
                )
                .into_any_element(),
            Row::Note(i) => {
                self.ensure_note(i, window, cx);
                let Some(PaneView::Memory(view)) = &self.view else {
                    return outer.into_any_element();
                };
                let Some(area) = view.notes.get(i).and_then(Option::as_ref) else {
                    return outer.into_any_element();
                };
                let top = i == 0;
                let group = gpui::SharedString::from(format!("note-{i}"));
                let delete = div()
                    .flex_shrink_0()
                    .opacity(0.0)
                    .group_hover(group.clone(), |s| s.opacity(1.0))
                    .child(
                        IconButton::new(("note-delete", i), Icon::Trash, "Delete note")
                            .size(34.0)
                            .icon_size(16.0)
                            .on_click(cx.listener(move |d, _, _, cx| d.delete_note(i, cx))),
                    );
                let state = area.state.clone();
                ui::box_placeholder(&state, cx);
                // One line of memory.md, so Enter ends the edit.
                let editor = div()
                    .debug_selector(move || format!("settings.note:{i}"))
                    .flex_1()
                    .min_w(px(0.0))
                    .py(u(6.0))
                    .text_size(u(13.0))
                    .line_height(u(22.0))
                    .capture_action(|_: &engine::Enter, window, cx| {
                        window.blur(cx);
                        cx.stop_propagation();
                    })
                    .child(engine::Textarea::new(&state));
                outer
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .px(u(16.0))
                            .border_l(u(1.0))
                            .border_r(u(1.0))
                            .border_color(hair)
                            .when(top, |d| d.pt(u(1.75)).border_t(u(1.0)).rounded_t(u(12.0)))
                            .child(
                                div()
                                    .group(group)
                                    .flex()
                                    .items_start()
                                    .gap(u(7.0))
                                    .py(u(5.25))
                                    .when(!top, |d| d.border_t(u(1.0)).border_color(hair))
                                    .child(editor)
                                    .child(delete),
                            ),
                    )
                    .into_any_element()
            }
            Row::Add => {
                let Some(PaneView::Memory(view)) = &self.view else {
                    return outer.into_any_element();
                };
                let alone = self.notes.as_ref().is_none_or(Vec::is_empty);
                outer
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .px(u(16.0))
                            .pb(u(1.75))
                            .border_l(u(1.0))
                            .border_r(u(1.0))
                            .border_b(u(1.0))
                            .border_color(hair)
                            .rounded_b(u(12.0))
                            .when(alone, |d| d.pt(u(1.75)).border_t(u(1.0)).rounded_t(u(12.0)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(u(7.0))
                                    .py(u(5.25))
                                    .text_color(muted)
                                    .when(!alone, |d| d.border_t(u(1.0)).border_color(hair))
                                    .child(Icon::Plus.size(16.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .h(u(34.0))
                                            .flex()
                                            .items_center()
                                            .text_size(u(13.0))
                                            .child(
                                                css::named(
                                                    "memory.add",
                                                    TextField::new(&view.add.state)
                                                        .bare()
                                                        .ink_placeholder(),
                                                )
                                                .w_full(),
                                            ),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            Row::Count => {
                let bytes = drafts::memory_bytes(self.notes.as_deref().unwrap_or_default());
                let color = if bytes > drafts::MEMORY_LIMIT {
                    cx.theme().crit
                } else {
                    muted
                };
                outer
                    .pt(u(12.25))
                    .child(
                        css::text(11.5, format!("{bytes} of {} bytes", drafts::MEMORY_LIMIT))
                            .text_color(color),
                    )
                    .into_any_element()
            }
        }
    }

    fn ensure_note(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.notes.as_ref().and_then(|n| n.get(i)).cloned() else {
            return;
        };
        let Some(PaneView::Memory(view)) = &self.view else {
            return;
        };
        if view.notes.get(i).is_some_and(Option::is_some) {
            return;
        }
        let area = Area::new(
            "",
            &text,
            (1, 200),
            true,
            window,
            cx,
            move |this: &mut Self, what, text, _, cx| {
                if what != Typed::Change {
                    return;
                }
                if let Some(note) = this.notes.as_mut().and_then(|n| n.get_mut(i)) {
                    *note = text;
                }
                if let Some(PaneView::Memory(view)) = &this.view {
                    let at = i + usize::from(!this.problem.is_empty());
                    view.list.remeasure_items(at..at + 1);
                }
                cx.notify();
            },
        );
        if let Some(PaneView::Memory(view)) = &mut self.view
            && let Some(slot) = view.notes.get_mut(i)
        {
            *slot = Some(area);
        }
    }
}
