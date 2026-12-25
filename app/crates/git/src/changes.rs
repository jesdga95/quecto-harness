//! The working tree: group heads, file rows, their diffs and the commit box.

use std::f32::consts::FRAC_PI_2;

use client::GitOp;
use client::protocol::GitFile;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, ElementId, HighlightStyle, SharedString, Stateful, StyledText,
    Window, div, list, px,
};
use gpui_base::input::Escape;
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::input::TextField;
use ui::{
    Align, Button, Icon, IconButton, IconStyle, MenuRow, Placement, Popover, Spinner, Variant,
    scrollbar,
};

use crate::model::{Side, Tone, badge, commit_count, note, split};
use crate::view::{ComposerOpen, Entry, GitView, Menu};

/// The letter that says what happened to a file.
pub(crate) fn badge_box(f_state: &client::protocol::GitState, cx: &App) -> Div {
    let t = cx.theme();
    let (letter, tone) = badge(f_state);
    let (bg, ink) = match tone {
        Tone::Changed => (t.accent_bg, t.accent),
        Tone::New => (t.ok_bg, t.ok),
        Tone::Deleted => (t.crit_bg, t.crit),
        Tone::Untracked => (t.surface_2, t.muted),
        Tone::Conflict => (t.warn_bg, t.warn),
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(u(18.0))
        .rounded(u(5.0))
        .bg(bg)
        .mono(cx)
        .text_size(u(10.5))
        .line_height(u(15.75))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(ink)
        .child(letter)
}

/// A path with its folder muted, cut at the front since the end names the file.
pub(crate) fn path_text(path: &str, cx: &App) -> Div {
    let (dir, _) = split(path);
    let muted = HighlightStyle {
        color: Some(cx.theme().muted),
        ..Default::default()
    };
    let runs = (!dir.is_empty()).then_some((0..dir.len(), muted));
    div()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_start()
        .child(StyledText::new(SharedString::from(path.to_owned())).with_highlights(runs))
}

/// The added and removed counts, or the word that stands for them.
pub(crate) fn counts(added: i64, removed: i64, word: Option<&'static str>, cx: &App) -> Div {
    let t = cx.theme();
    // The two numbers sit a margin and one mono space apart.
    let d = div()
        .flex()
        .flex_shrink_0()
        .gap(u(10.9))
        .mono(cx)
        .text_size(u(11.5));
    match word {
        Some(word) => d.text_color(t.muted).child(word),
        None => d
            .when(added != 0, |d| {
                d.child(div().text_color(t.ok).child(format!("+{added}")))
            })
            .when(removed != 0, |d| {
                d.child(div().text_color(t.crit).child(format!("\u{2212}{removed}")))
            }),
    }
}

/// A quiet text button of the panel.
pub(crate) fn action(
    id: impl Into<ElementId>,
    label: &'static str,
    icon: Option<Icon>,
    danger: bool,
    cx: &App,
) -> Stateful<Div> {
    action_over(id, label, icon, danger, cx.theme().surface_2, cx)
}

/// The same button with a fill of its own under the pointer.
fn action_over(
    id: impl Into<ElementId>,
    label: &'static str,
    icon: Option<Icon>,
    danger: bool,
    fill: gpui::Hsla,
    cx: &App,
) -> Stateful<Div> {
    let t = cx.theme();
    let (ink, text, crit, crit_bg, muted) = (t.text_2, t.text, t.crit, t.crit_bg, t.muted);
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(u(6.0))
        .h(u(26.0))
        .px(u(9.0))
        .rounded(u(7.0))
        .sans()
        .medium()
        .text_size(u(12.0))
        .line_height(u(18.0))
        .text_color(ink)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| {
            if danger {
                s.bg(crit_bg).text_color(crit)
            } else {
                s.bg(fill).text_color(text)
            }
        })
        .when_some(icon, |d, icon| d.child(icon.size(13.0).color(muted)))
        .child(label)
}

fn small(
    id: SharedString,
    icon: Icon,
    label: SharedString,
    name: SharedString,
) -> (Div, IconButton) {
    let holder = div().debug_selector(move || name.to_string());
    (holder, IconButton::new(id, icon, label).size(22.0))
}

impl GitView {
    pub(crate) fn changes_list(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.changes.state.clone();
        let rows = list(
            state.clone(),
            cx.processor(|this, ix, window, cx| this.changes_row(ix, window, cx)),
        )
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows)
            .children(self.stuck_head(cx))
            .child(scrollbar(&state, false, cx))
            .into_any_element()
    }

    /// The head of the group at the top, held there until the next covers it.
    fn stuck_head(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = &self.changes.state;
        let top = state.logical_scroll_top();
        let heads = || {
            self.changes
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| match e {
                    Entry::Head(side) => Some((i, *side)),
                    _ => None,
                })
        };
        let (at, side) = heads()
            .take_while(|(i, _)| {
                *i < top.item_ix || (*i == top.item_ix && top.offset_in_item > px(0.0))
            })
            .last()?;
        let zoom = cx.theme().zoom();
        let full = px(32.0 * zoom);
        let room = heads()
            .find(|(i, _)| *i > at)
            .and_then(|(i, _)| state.bounds_for_item(i))
            .map_or(full, |b| {
                (b.top() - state.viewport_bounds().top()).clamp(px(0.0), full)
            });
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(room)
                .overflow_hidden()
                .occlude()
                .child(self.group_head(side, "stuck", cx))
                .into_any_element(),
        )
    }

    fn changes_row(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.changes.entries.get(ix).copied() {
            Some(Entry::Head(side)) => self.group_head(side, "row", cx),
            Some(Entry::File(side, i)) => self.file_row(side, i, window, cx),
            Some(Entry::Diff(side, i)) => self.diff_row(side, i, cx),
            Some(Entry::Hidden) => {
                let t = cx.theme();
                let hidden = self.status.as_deref().map_or(0, |s| s.hidden);
                div()
                    .py(u(7.0))
                    .pl(u(14.0))
                    .pr(u(10.0))
                    .border_b(u(1.0))
                    .border_color(t.hair)
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(t.muted)
                    .child(format!("{hidden} more files are not listed"))
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    fn group_head(
        &mut self,
        side: Side,
        place: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(status) = self.status.clone() else {
            return div().into_any_element();
        };
        let t = cx.theme();
        let (hair, head, ink, muted) = (t.hair, t.head, t.text_2, t.muted);
        let files = side.files(&status);
        let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        let id = |what: &str| SharedString::from(format!("{what}:{place}"));
        let bar = div()
            .flex()
            .items_center()
            .gap(u(8.0))
            .w_full()
            .h(u(32.0))
            .pl(u(14.0))
            .pr(u(10.0))
            .border_b(u(1.0))
            .border_color(hair)
            .bg(head)
            .medium()
            .text_size(u(11.5))
            .line_height(u(17.25))
            .text_color(ink)
            .child(match side {
                Side::Staged => "Staged",
                Side::Unstaged => "Changes",
            })
            .child(
                div()
                    .mono(cx)
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_color(muted)
                    .child(paths.len().to_string()),
            )
            .child(div().flex_1());
        let h = 24.0;
        match side {
            Side::Staged => bar
                .child(
                    action(id("unstage-all"), "Unstage all", None, false, cx)
                        .h(u(h))
                        .px(u(8.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.paths(GitOp::Unstage, paths.clone(), cx)
                        })),
                )
                .into_any_element(),
            Side::Unstaged => {
                let untracked = files
                    .iter()
                    .any(|f| f.state == client::protocol::GitState::Untracked);
                let n = paths.len();
                let changes = if n == 1 { "change" } else { "changes" };
                let title = format!("Discard {n} unstaged {changes}?");
                let all = paths.clone();
                bar.child(
                    action(id("discard-all"), "Discard all", None, true, cx)
                        .h(u(h))
                        .px(u(8.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.discard(all.clone(), untracked, title.clone(), window, cx)
                        })),
                )
                .child(
                    action(id("stage-all"), "Stage all", None, false, cx)
                        .h(u(h))
                        .px(u(8.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.paths(GitOp::Stage, paths.clone(), cx)
                        })),
                )
                .into_any_element()
            }
        }
    }

    fn file_row(
        &mut self,
        side: Side,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(f) = self.file(side, i).map(|f| GitFile {
            hunks: None,
            path: f.path.clone(),
            state: f.state.clone(),
            ..*f
        }) else {
            return div().into_any_element();
        };
        let has_patch = self.file(side, i).is_some_and(crate::model::drawable);
        let word = self.file(side, i).and_then(note);
        let t = cx.theme();
        let (hair, fill, ink, text) = (t.hair, t.surface_2, t.text_2, t.text);
        let open = has_patch && self.opened.contains(&(side, f.path.clone()));
        let name = SharedString::from(format!("git.file:{}/{}", side.name(), f.path));
        let over = self.hovered.as_ref() == Some(&name);
        // A clicked row keeps its actions while it or one of them has the focus.
        let focus = self
            .rows
            .entry(name.clone())
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let acting = over || focus.contains_focused(window, cx);
        let selector = name.clone();
        let entered = name.clone();
        let toggle = (side, f.path.clone());
        let row = div()
            .id(name.clone())
            .track_focus(&focus)
            .debug_selector(move || selector.to_string())
            .flex()
            .items_center()
            .gap(u(10.0))
            .w_full()
            .h(u(34.0))
            .pl(u(14.0))
            .pr(u(10.0))
            .border_b(u(1.0))
            .border_color(hair)
            .text_size(u(12.5))
            .line_height(u(18.75))
            .text_color(if open { text } else { ink })
            .when(has_patch, |d| d.cursor_pointer())
            .when(over, |d| d.bg(fill))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hovered = Some(entered.clone());
                } else if this.hovered.as_ref() == Some(&entered) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !has_patch {
                    return;
                }
                if !this.opened.remove(&toggle) {
                    this.opened.insert(toggle.clone());
                }
                this.rebuild();
                cx.notify();
            }))
            .child(badge_box(&f.state, cx))
            .child(path_text(&f.path, cx));
        let row = if acting {
            row.child(self.row_actions(side, &f, cx))
        } else {
            row.child(counts(f.added, f.removed, word, cx))
        };
        row.when(has_patch, |d| {
            d.child(
                Icon::CaretRight
                    .size(12.0)
                    .color(cx.theme().muted)
                    .rotate(if open { FRAC_PI_2 } else { 0.0 }),
            )
        })
        .into_any_element()
    }

    fn row_actions(&mut self, side: Side, f: &GitFile, cx: &mut Context<Self>) -> Div {
        let path = f.path.clone();
        let (_, name) = split(&path);
        let id = |what: &str| SharedString::from(format!("{what}:{}/{path}", side.name()));
        let mut acts = div().flex().flex_shrink_0().gap(u(1.0));
        if f.state != client::protocol::GitState::Deleted {
            let (holder, button) = small(
                id("open"),
                Icon::ArrowSquareOut,
                format!("Open {path}").into(),
                format!("git.open:{path}").into(),
            );
            let p = path.clone();
            acts = acts.child(holder.child(button.on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.global::<state::Store>().clone().open_file(&p, 0, cx);
            })));
        }
        if side == Side::Unstaged {
            let (holder, button) = small(
                id("discard"),
                Icon::ArrowCounterClockwise,
                format!("Discard changes to {path}").into(),
                format!("git.discard:{path}").into(),
            );
            let p = path.clone();
            let title = format!("Discard changes to {name}?");
            let untracked = f.state == client::protocol::GitState::Untracked;
            acts = acts.child(
                holder.child(button.style(IconStyle::Danger).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.discard(vec![p.clone()], untracked, title.clone(), window, cx);
                    },
                ))),
            );
        }
        let (what, icon, op, verb) = match side {
            Side::Unstaged => ("stage", Icon::Plus, GitOp::Stage, "Stage"),
            Side::Staged => ("unstage", Icon::Minus, GitOp::Unstage, "Unstage"),
        };
        let (holder, button) = small(
            id(what),
            icon,
            format!("{verb} {path}").into(),
            format!("git.{what}:{path}").into(),
        );
        let p = path.clone();
        acts.child(
            holder.child(button.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.paths(op, vec![p.clone()], cx);
            }))),
        )
    }

    fn diff_row(&mut self, side: Side, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = self.status.clone() else {
            return div().into_any_element();
        };
        let Some(f) = side.files(&status).get(i) else {
            return div().into_any_element();
        };
        let Some(doc) = self.docs.get(&(side, f.path.clone())).cloned() else {
            return div().into_any_element();
        };
        let weak = cx.weak_entity();
        let held = status.clone();
        let id = SharedString::from(format!("git-diff:{}/{}", side.name(), f.path));
        let block = code::DiffBlock::new(id, doc)
            .flat()
            .actions(move |h, _, cx| {
                let button =
                    |label: &'static str, verb: &'static str, danger: bool, cx: &mut App| {
                        let (weak, held) = (weak.clone(), held.clone());
                        let page = cx.theme().page;
                        action_over(label, label, None, danger, page, cx)
                            .h(u(20.0))
                            .text_size(u(11.5))
                            .bg(cx.theme().surface_2)
                            .on_click(move |_, window, cx| {
                                let Some(f) = side.files(&held).get(i) else {
                                    return;
                                };
                                let Some(hunk) = f.hunks.as_ref().and_then(|all| all.get(h)) else {
                                    return;
                                };
                                let _ = weak.update(cx, |this, cx| {
                                    this.hunk(&f.path, side, hunk, verb, window, cx)
                                });
                            })
                    };
                let row = div().flex().gap(u(2.0));
                match side {
                    Side::Unstaged => row
                        .child(button("Discard", "discard", true, cx))
                        .child(button("Stage hunk", "stage", false, cx)),
                    Side::Staged => row.child(button("Unstage hunk", "unstage", false, cx)),
                }
                .into_any_element()
            });
        div()
            .w_full()
            .border_b(u(1.0))
            .border_color(cx.theme().hair)
            .child(block)
            .into_any_element()
    }

    pub(crate) fn commit_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = self.status.clone() else {
            return div().into_any_element();
        };
        let t = cx.theme();
        let (hair, page, border, border_2, muted, ink) =
            (t.hair, t.page, t.border, t.border_2, t.muted, t.text_2);
        let outer = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(u(8.0))
            .p(u(12.0))
            .border_t(u(1.0))
            .border_color(hair)
            .bg(page);
        let session = !cx.global::<state::Store>().session.read(cx).id.is_empty();
        let draft = session.then(|| {
            let button = if self.drafting {
                div()
                    .size(u(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Spinner::new("git-drafting"))
                    .into_any_element()
            } else {
                IconButton::new(
                    "git-draft",
                    Icon::Sparkle,
                    "Draft a commit message from the diff",
                )
                .on_click(cx.listener(|this, _, window, cx| this.draft(window, cx)))
                .into_any_element()
            };
            div()
                .debug_selector(|| "git.draft".into())
                .absolute()
                .right(u(5.0))
                .top(u(5.0))
                .child(button)
        });
        if !Self::composing(cx) {
            let closed = div()
                .id("git-message")
                .debug_selector(|| "git.message".into())
                .flex()
                .items_center()
                .gap(u(8.0))
                .w_full()
                .h(u(38.0))
                .pl(u(11.0))
                .pr(u(38.0))
                .border(u(1.0))
                .border_color(border)
                .rounded(u(10.0))
                .text_size(u(13.0))
                .text_color(muted)
                .cursor(gpui::CursorStyle::IBeam)
                .hover(move |s| s.border_color(border_2).text_color(ink))
                .child(Icon::PencilSimpleLine.size(15.0).color(muted))
                .child("Write a commit message")
                .on_click(cx.listener(|this, _, window, cx| this.compose(window, cx)));
            return outer
                .child(div().relative().child(closed).children(draft))
                .into_any_element();
        }
        let lit = {
            use gpui::Focusable as _;
            self.summary.read(cx).focus_handle(cx).is_focused(window)
                || self.body.read(cx).focus_handle(cx).is_focused(window)
        };
        let accent = cx.theme().accent;
        let count = commit_count(&status);
        let files = if count == 1 { "file" } else { "files" };
        let label = if status.staged.is_empty() {
            format!("Commit all {count} {files}")
        } else {
            format!("Commit {count} {files}")
        };
        let ready = self.can_commit(cx);
        let field = div()
            .border(u(1.0))
            .border_color(if lit { accent } else { border })
            .rounded(u(10.0))
            .child(
                div()
                    .relative()
                    .pl(u(11.0))
                    .pr(u(38.0))
                    .py(u(9.0))
                    .text_size(u(13.0))
                    .line_height(u(19.5))
                    .child(TextField::new(&self.summary).bare())
                    .children(draft),
            )
            .child(div().mx(u(11.0)).h(u(1.0)).bg(hair))
            .child(
                div()
                    .min_h(u(76.0))
                    .px(u(11.0))
                    .pt(u(8.0))
                    .pb(u(10.0))
                    .text_size(u(12.5))
                    .line_height(u(18.75))
                    .child(TextField::new(&self.body).bare()),
            )
            .when(lit, |d| d.relative().child(ui::focus_outline(accent)));
        let options = self.commit_options(ready, !status.head.is_empty(), cx);
        outer
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.menu == Menu::None {
                    cx.set_global(ComposerOpen(false));
                    window.blur(cx);
                    cx.notify();
                }
            }))
            .child(field)
            .when(status.staged.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(u(11.5))
                        .line_height(u(17.25))
                        .text_color(muted)
                        .child("Nothing staged, so every change is committed"),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(6.0))
                    .child(
                        Button::new("git-cancel")
                            .variant(Variant::Ghost)
                            .label("Cancel")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.set_global(ComposerOpen(false));
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .debug_selector(|| "git.commit".into())
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(
                                Button::new("git-commit")
                                    .variant(Variant::Primary)
                                    .icon(Icon::Check)
                                    .label(label)
                                    .disabled(!ready)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.commit(false, false, window, cx)
                                    })),
                            ),
                    )
                    .child(options),
            )
            .into_any_element()
    }

    fn commit_options(&mut self, ready: bool, has_head: bool, cx: &mut Context<Self>) -> Popover {
        let open = self.menu == Menu::Commit;
        let button = div().debug_selector(|| "git.commit_options".into()).child(
            IconButton::new("git-commit-options", Icon::CaretUp, "Commit options").on_click(
                cx.listener(|this, _, _, cx| {
                    this.menu = if this.menu == Menu::Commit {
                        Menu::None
                    } else {
                        Menu::Commit
                    };
                    cx.notify();
                }),
            ),
        );
        let weak = cx.weak_entity();
        let popover = Popover::new("git-commit-menu", button)
            .open(open)
            .placement(Placement::Up)
            .align(Align::Right)
            .width(220.0)
            .on_close(move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.close_menu(cx));
            });
        if !open {
            return popover;
        }
        popover
            .child(
                MenuRow::new("git-commit-push", "Commit and push")
                    .icon(Icon::ArrowUp)
                    .disabled(!ready)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.commit(true, false, window, cx)),
                    ),
            )
            .child(
                MenuRow::new("git-commit-amend", "Amend last commit")
                    .icon(Icon::PencilSimple)
                    .disabled(!has_head)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.commit(false, true, window, cx)),
                    ),
            )
    }
}
