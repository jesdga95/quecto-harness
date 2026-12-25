//! The path row: the branch and its picker, what is unpushed, and the menu.

use client::GitOp;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div, px};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::input::TextField;
use ui::{Align, Icon, IconButton, MenuRow, Popover, separator};

use crate::model::{branch_name, changed_paths};
use crate::view::{GitView, Menu};

fn named(name: &'static str, child: impl IntoElement) -> gpui::Div {
    div()
        .flex_shrink_0()
        .debug_selector(move || name.into())
        .child(child)
}

impl GitView {
    pub(crate) fn toolbar(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (muted, fill) = (t.muted, t.surface_2);
        let Some(status) = self.status.clone() else {
            return ui::path_row(cx)
                .child(div().text_size(u(12.5)).text_color(muted).child("Git"))
                .into_any_element();
        };
        let name = branch_name(&status);
        let open = self.menu == Menu::Branch;
        let branch = div()
            .id("git-branch")
            .debug_selector(|| "git.branch".into())
            .flex()
            .items_center()
            .gap(u(6.0))
            .h(u(28.0))
            .px(u(8.0))
            .min_w(px(0.0))
            .rounded(u(8.0))
            .cursor_pointer()
            .mono(cx)
            .text_size(u(12.5))
            .line_height(u(18.75))
            .when(open, |d| d.bg(fill))
            .hover(move |s| s.bg(fill))
            .child(Icon::GitBranch.size(15.0).color(muted))
            .child(div().min_w(px(0.0)).truncate().child(name.clone()))
            .child(Icon::CaretDown.size(11.0).color(muted))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.menu == Menu::Branch {
                    this.close_menu(cx);
                } else {
                    this.open_branches(None, window, cx);
                }
            }));
        let weak = cx.weak_entity();
        let picker = Popover::new("git-branches", branch)
            .open(open)
            .width(300.0)
            .on_close(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.start_from = None;
                    this.close_menu(cx);
                });
            });
        let picker = if open {
            picker.children(self.branch_list(&name, cx))
        } else {
            picker
        };

        let sync = div()
            .flex()
            .flex_shrink_0()
            .gap(u(8.0))
            .mono(cx)
            .text_size(u(11.5))
            .text_color(muted)
            .when(status.ahead > 0, |d| {
                d.child(format!("\u{2191}{}", status.ahead))
            })
            .when(status.behind > 0, |d| {
                d.child(format!("\u{2193}{}", status.behind))
            });

        let history = self.history_shown;
        let toggle = if history {
            IconButton::new("git-changes", Icon::GitDiff, "Show changes")
        } else {
            IconButton::new("git-history", Icon::ClockCounterClockwise, "Show history")
        }
        .on_click(cx.listener(move |this, _, _, cx| this.show_history(!history, cx)));

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(
                ui::path_row(cx)
                    .child(div().min_w(px(0.0)).child(picker))
                    .child(sync)
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(u(2.0))
                            .child(named(
                                if history {
                                    "git.changes"
                                } else {
                                    "git.history"
                                },
                                toggle,
                            ))
                            .child(
                                IconButton::new("git-refresh", Icon::ArrowsClockwise, "Refresh")
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            )
                            .child(self.more_menu(cx)),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = Menu::None;
        cx.notify();
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = if self.menu == menu { Menu::None } else { menu };
        cx.notify();
    }

    fn more_menu(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.menu == Menu::More;
        let button = named(
            "git.more",
            IconButton::new("git-more", Icon::DotsThree, "More git actions")
                .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::More, cx))),
        );
        let weak = cx.weak_entity();
        let popover = Popover::new("git-more-menu", button)
            .open(open)
            .align(Align::Right)
            .width(220.0)
            .on_close(move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.close_menu(cx));
            });
        let Some(status) = self.status.as_deref().filter(|_| open) else {
            return popover;
        };
        let clean = changed_paths(status) == 0;
        let ahead = status.ahead;
        let muted = cx.theme().muted;
        let item = |id: &'static str, label: &'static str, icon, selector: &'static str| {
            MenuRow::new(id, label).icon(icon).selector(selector)
        };
        popover
            .child(
                item("fetch", "Fetch", Icon::CloudArrowDown, "popover.item:fetch")
                    .on_click(cx.listener(|this, _, _, cx| this.run(GitOp::Fetch, cx))),
            )
            .child(
                item("pull", "Pull", Icon::ArrowDown, "popover.item:pull")
                    .on_click(cx.listener(|this, _, _, cx| this.run(GitOp::Pull, cx))),
            )
            .child(
                item("push", "Push", Icon::ArrowUp, "popover.item:push")
                    .when(ahead > 0, |r| {
                        r.meta(
                            div()
                                .mono(cx)
                                .text_size(u(11.5))
                                .text_color(muted)
                                .child(ahead.to_string()),
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.run(GitOp::Push, cx))),
            )
            .child(separator(cx))
            .child(
                item(
                    "stash",
                    "Stash changes",
                    Icon::Archive,
                    "popover.item:stash",
                )
                .disabled(clean)
                .on_click(cx.listener(|this, _, _, cx| this.run(GitOp::Stash, cx))),
            )
            .child(
                item("copy", "Copy diff", Icon::Copy, "popover.item:copy_diff")
                    .disabled(clean)
                    .on_click(cx.listener(|this, _, _, cx| this.copy_diff(cx))),
            )
    }

    fn branch_list(&mut self, current: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (q, local, remote, create) = self.matches(cx);
        let start = self.start_from.as_ref().map(|c| c.short.clone());
        let muted = cx.theme().muted;
        let mut out = vec![
            div()
                .mb(u(4.0))
                .child(TextField::new(&self.query))
                .into_any_element(),
        ];
        if create {
            let from = start.as_deref().unwrap_or(current);
            out.push(
                MenuRow::new("git-create", format!("Create {q} from {from}"))
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|this, _, _, cx| this.create_branch(cx)))
                    .into_any_element(),
            );
            if start.is_none() && (!local.is_empty() || !remote.is_empty()) {
                out.push(separator(cx).into_any_element());
            }
        }
        if start.is_some() {
            return out;
        }
        let none = self.branches.is_some() && local.is_empty() && remote.is_empty() && !create;
        let mut list = div()
            .id("git-branch-list")
            .flex()
            .flex_col()
            .max_h(u(320.0))
            .overflow_y_scroll();
        if !local.is_empty() {
            list = list.child(ui::Label::popover_head("Local"));
        }
        for b in local {
            let mut side = String::new();
            if b.ahead > 0 {
                side += &format!("\u{2191}{}", b.ahead);
            }
            if b.behind > 0 {
                side += &format!("\u{2193}{}", b.behind);
            }
            let name = b.name.clone();
            list = list.child(
                div().mono(cx).flex_shrink_0().child(
                    MenuRow::new(
                        gpui::SharedString::from(format!("local:{}", b.name)),
                        b.name.clone(),
                    )
                    .label_size(12.5)
                    .icon(Icon::GitBranch)
                    .checked(b.current)
                    .meta(
                        div()
                            .mono(cx)
                            .text_size(u(11.5))
                            .text_color(muted)
                            .child(side),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch_to(name.clone(), window, cx)
                    })),
                ),
            );
        }
        if !remote.is_empty() {
            list = list.child(ui::Label::popover_head("Remote"));
        }
        for b in remote {
            let name = b.clone();
            list = list.child(
                div().mono(cx).flex_shrink_0().child(
                    MenuRow::new(gpui::SharedString::from(format!("remote:{b}")), b)
                        .label_size(12.5)
                        .icon(Icon::Cloud)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switch_to(name.clone(), window, cx)
                        })),
                ),
            );
        }
        if none {
            list = list.child(
                div()
                    .px(u(9.0))
                    .py(u(6.0))
                    .text_size(u(12.0))
                    .text_color(muted)
                    .child("No branches match"),
            );
        }
        out.push(list.into_any_element());
        out
    }
}
