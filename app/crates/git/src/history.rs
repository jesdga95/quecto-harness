//! History: a dot per entry on one rail, and what each commit changed.

use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, ClipboardItem, Context, Div, Hsla, SharedString, Window, canvas, div, fill,
    list, point, px, relative, size,
};
use state::notices::ToastKind;
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{Icon, scrollbar};

use crate::actions::toast;
use crate::changes::{action, badge_box, counts, path_text};
use crate::model::{ago, changed_paths};
use crate::view::{Entry, GitView};

/// A vertical piece of the rail, dashed where the work is uncommitted.
fn segment(color: Hsla, dashed: bool, upper: bool) -> Div {
    let line = div().absolute().left(u(11.0)).w(u(2.0)).h(relative(0.5));
    let line = if upper { line.top_0() } else { line.bottom_0() };
    if !dashed {
        return line.bg(color);
    }
    line.child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let zoom = cx.theme().zoom();
                let (dash, step) = (px(3.0 * zoom), px(7.0 * zoom));
                let mut y = bounds.top();
                while y < bounds.bottom() {
                    let h = dash.min(bounds.bottom() - y);
                    let at = Bounds::new(point(bounds.left(), y), size(bounds.size.width, h));
                    window.paint_quad(fill(at, color));
                    y += step;
                }
            },
        )
        .size_full(),
    )
}

/// The dot of a row, centred on the rail.
fn dot(across: f32) -> Div {
    div()
        .absolute()
        .left(u(12.0 - across / 2.0))
        .top(relative(0.5))
        .mt(u(-across / 2.0))
        .size(u(across))
        .rounded_full()
}

fn texts(title: SharedString, sub: Div, cx: &gpui::App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .gap(u(1.0))
        .child(
            div()
                .truncate()
                .text_size(u(12.5))
                .line_height(u(18.75))
                .text_color(t.text)
                .child(title),
        )
        .child(
            sub.flex()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(u(11.5))
                .line_height(u(17.25))
                .text_color(t.muted),
        )
}

fn side(text: &'static str, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .text_size(u(11.5))
        .text_color(color)
        .child(text)
}

fn entry_row(id: SharedString, on: bool, cx: &gpui::App) -> gpui::Stateful<Div> {
    let fill = cx.theme().surface_2;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(u(10.0))
        .w_full()
        .min_h(u(48.0))
        .pl(u(6.0))
        .pr(u(6.0))
        .cursor_pointer()
        .when(on, |d| d.bg(fill))
        .hover(move |s| s.bg(fill))
}

fn rail() -> Div {
    div().relative().flex_shrink_0().self_stretch().w(u(24.0))
}

impl GitView {
    pub(crate) fn history_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.log.state.clone();
        let rows = list(
            state.clone(),
            cx.processor(|this, ix, window, cx| this.history_row(ix, window, cx)),
        )
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows)
            .child(scrollbar(&state, false, cx))
            .into_any_element()
    }

    fn history_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let last_row = ix + 1 == self.log.entries.len();
        let row = match self.log.entries.get(ix).copied() {
            Some(Entry::Dirty) => self.dirty_row(cx),
            Some(Entry::Commit(i)) => self.commit_row(i, cx),
            Some(Entry::Body(i)) => {
                let text = self
                    .history
                    .get(i)
                    .map(|c| c.body.clone())
                    .unwrap_or_default();
                let ink = cx.theme().text_2;
                self.under(
                    i,
                    div()
                        .pt(u(4.0))
                        .pb(u(8.0))
                        .pl(u(38.0))
                        .pr(u(14.0))
                        .text_size(u(12.5))
                        .line_height(u(19.375))
                        .text_color(ink)
                        .child(text),
                    cx,
                )
            }
            Some(Entry::CommitFile(i, j)) => self.commit_file(i, j, cx),
            Some(Entry::Acts(i)) => self.commit_acts(i, cx),
            _ => div().into_any_element(),
        };
        if last_row {
            div().w_full().pb(u(20.0)).child(row).into_any_element()
        } else {
            row
        }
    }

    /// A row of an open commit, with the rail running past it.
    fn under(&self, i: usize, content: Div, cx: &mut Context<Self>) -> AnyElement {
        let line = cx.theme().border;
        let more = i + 1 < self.history.len();
        div()
            .relative()
            .w_full()
            .child(content)
            .when(more, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(u(17.0))
                        .w(u(2.0))
                        .bg(line),
                )
            })
            .into_any_element()
    }

    fn dirty_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = self.status.clone() else {
            return div().into_any_element();
        };
        let t = cx.theme();
        let (warn, page, ok, crit) = (t.warn, t.page, t.ok, t.crit);
        let all = status.staged.iter().chain(&status.unstaged);
        let (added, removed) = all.fold((0, 0), |n, f| (n.0 + f.added, n.1 + f.removed));
        let count = changed_paths(&status);
        let files = if count == 1 { "file" } else { "files" };
        let sub = div().child(format!("{count} {files} \u{b7}")).child(
            div()
                .flex()
                .ml(u(3.0))
                .gap(u(6.9))
                .mono(cx)
                .child(div().text_color(ok).child(format!("+{added}")))
                .child(div().text_color(crit).child(format!("\u{2212}{removed}"))),
        );
        entry_row("git-dirty".into(), false, cx)
            .child(
                rail()
                    .when(!self.history.is_empty(), |d| {
                        d.child(segment(warn, true, false))
                    })
                    .child(dot(12.0).bg(page).border(u(2.0)).border_color(warn)),
            )
            .child(texts("Uncommitted changes".into(), sub, cx))
            .child(side("Not committed", warn))
            .on_click(cx.listener(|this, _, _, cx| this.show_history(false, cx)))
            .into_any_element()
    }

    fn commit_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let (Some(status), Some(c)) = (self.status.clone(), self.history.get(i).cloned()) else {
            return div().into_any_element();
        };
        let t = cx.theme();
        let (line, grey, accent, warn, muted) = (t.border, t.border_2, t.accent, t.warn, t.muted);
        let dirty = !status.staged.is_empty() || !status.unstaged.is_empty();
        let on = self.open_commit == c.hash;
        let across = if i == 0 || on { 13.0 } else { 10.0 };
        let now = client::clock::now_ms() / 1000;
        let sub = div()
            .child(div().mono(cx).child(c.short.clone()))
            .child(format!(" \u{b7} {} \u{b7} {}", c.author, ago(c.when, now)));
        let hash = c.hash.clone();
        let selector = format!("git.commit_row:{}", c.short);
        entry_row(format!("git-commit:{}", c.hash).into(), on, cx)
            .debug_selector(move || selector)
            .child(
                rail()
                    .when(i > 0 || dirty, |d| {
                        let color = if i == 0 { warn } else { line };
                        d.child(segment(color, i == 0, true))
                    })
                    .when(i + 1 < self.history.len(), |d| {
                        d.child(segment(line, false, false))
                    })
                    .child(dot(across).bg(if c.pushed { grey } else { accent })),
            )
            .child(texts(c.subject.clone().into(), sub, cx))
            .when(status.remotes && !c.pushed, |d| {
                d.child(side("Not pushed", muted))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_commit(hash.clone(), cx)))
            .into_any_element()
    }

    fn commit_file(&mut self, i: usize, j: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = self
            .history
            .get(i)
            .and_then(|c| self.commit_files.get(&c.hash))
            .and_then(|files| files.get(j))
            .cloned()
        else {
            return div().into_any_element();
        };
        let ink = cx.theme().text_2;
        let row = div()
            .flex()
            .items_center()
            .gap(u(10.0))
            .w_full()
            .min_h(u(30.0))
            .pl(u(38.0))
            .pr(u(12.0))
            .text_size(u(12.5))
            .line_height(u(18.75))
            .text_color(ink)
            .child(badge_box(&f.state, cx))
            .child(path_text(&f.path, cx))
            .child(counts(f.added, f.removed, f.binary.then_some("Binary"), cx));
        self.under(i, row, cx)
    }

    fn commit_acts(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(c) = self.history.get(i).cloned() else {
            return div().into_any_element();
        };
        let hash = c.hash.clone();
        let (undo, branch) = (c.clone(), c.clone());
        let row = div()
            .flex()
            .flex_wrap()
            .gap(u(4.0))
            .pt(u(6.0))
            .pb(u(12.0))
            .pl(u(32.0))
            .pr(u(14.0))
            .child(
                action("copy-hash", "Copy hash", Some(Icon::Copy), false, cx).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()));
                        toast("Copied the hash", ToastKind::Ok, cx);
                    },
                ),
            )
            .when(i == 0 && !c.pushed, |d| {
                d.child(
                    action("undo", "Undo commit", Some(Icon::ArrowUUpLeft), false, cx).on_click(
                        cx.listener(move |this, _, window, cx| this.undo(undo.clone(), window, cx)),
                    ),
                )
            })
            .child(
                action(
                    "branch-here",
                    "Branch from here",
                    Some(Icon::GitBranch),
                    false,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_branches(Some(branch.clone()), window, cx)
                })),
            );
        self.under(i, row, cx)
    }
}
