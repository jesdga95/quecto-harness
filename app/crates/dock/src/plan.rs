//! The plan section: the draft of plan mode, drawn by section.

use std::{collections::HashSet, ops::Range};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, Hsla, SharedString, StyledText, Subscription, TextRun,
    Window, div, font, px,
};
use media::{Frame, PageView};
use state::{Store, client::plan::Plan};
use theme::{ActiveTheme as _, FontExt as _, SANS, u};
use ui::Icon;

use crate::parts::{section, text};

pub struct PlanPane {
    store: Store,
    /// Agents whose whole goal is open.
    open: HashSet<i64>,
    preview: Option<Entity<PageView>>,
    scroll: gpui::ScrollHandle,
    _watch: Subscription,
}

/// The text with its backticked names drawn as code, and where they are.
fn inline_parts(line: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::new();
    let mut code = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        let Some(length) = rest[start + 1..].find('`').filter(|n| *n > 0) else {
            break;
        };
        out.push_str(&rest[..start]);
        let at = out.len();
        out.push_str(&rest[start + 1..start + 1 + length]);
        code.push(at..out.len());
        rest = &rest[start + length + 2..];
    }
    out.push_str(rest);
    (out, code)
}

/// A code or test line names its file first, as "path: what changes".
fn split_path(line: &str) -> (&str, &str) {
    match line.find(": ") {
        Some(at) if at > 0 && at <= 120 && !line[..at].contains(char::is_whitespace) => {
            (&line[..at], &line[at + 2..])
        }
        _ => ("", line),
    }
}

fn inline(line: &str, color: Hsla, cx: &App) -> StyledText {
    let t = cx.theme();
    let (mono, ink, chip) = (t.mono(), t.text, t.surface_2);
    let (shown, code) = inline_parts(line);
    let run = |len: usize, is_code: bool| TextRun {
        len,
        font: font(if is_code {
            mono.clone()
        } else {
            SharedString::from(SANS)
        }),
        color: if is_code { ink } else { color },
        background_color: is_code.then_some(chip),
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut at = 0;
    for range in code {
        if range.start > at {
            runs.push(run(range.start - at, false));
        }
        runs.push(run(range.len(), true));
        at = range.end;
    }
    if shown.len() > at {
        runs.push(run(shown.len() - at, false));
    }
    StyledText::new(shown).with_runs(runs)
}

impl PlanPane {
    pub fn new(store: Store, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&store.session, |_, _, cx| cx.notify());
        Self {
            store,
            open: HashSet::new(),
            preview: None,
            scroll: gpui::ScrollHandle::new(),
            _watch: watch,
        }
    }

    /// How far the plan is scrolled, growing downward.
    pub fn scroll_offset(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    fn head(icon: Icon, label: &'static str, cx: &App) -> gpui::Div {
        let t = cx.theme();
        let muted = t.muted;
        text(12.5)
            .flex()
            .items_center()
            .gap(u(8.0))
            .mb(u(10.0))
            .line_height(u(20.0))
            .child(icon.size(14.0).color(muted))
            .child(div().medium().text_color(muted).child(label))
    }

    fn bullets(items: &[String], paths: bool, cx: &App) -> gpui::Div {
        let t = cx.theme();
        let (ink, ink_2, dot, mono) = (t.text, t.text_2, t.border_2, t.mono());
        div()
            .flex()
            .flex_col()
            .gap(u(8.0))
            .pl(u(22.0))
            .children(items.iter().map(|line| {
                let (path, rest) = if paths {
                    split_path(line)
                } else {
                    ("", line.as_str())
                };
                div()
                    .relative()
                    .pl(u(26.0))
                    .text_size(u(13.0))
                    .line_height(u(20.15))
                    .child(
                        div()
                            .absolute()
                            .left(u(5.0))
                            .top(u(8.0))
                            .size(u(4.0))
                            .rounded_full()
                            .bg(dot),
                    )
                    .when(!path.is_empty(), |d| {
                        d.child(
                            div()
                                .font_family(mono.clone())
                                .text_size(u(12.0))
                                .line_height(u(18.6))
                                .text_color(ink)
                                .child(path.to_owned()),
                        )
                    })
                    .child(inline(rest, ink_2, cx))
            }))
    }

    fn view(&mut self, plan: &Plan, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = cx.theme();
        let (ink, ink_2, muted, border, border_2, page, paper) = (
            t.text, t.text_2, t.muted, t.border, t.border_2, t.page, t.paper,
        );
        let radius = theme::zoomed(10.0, cx);
        let mut out: Vec<AnyElement> = Vec::new();
        if !plan.goal.is_empty() {
            out.push(
                text(13.5)
                    .line_height(u(21.6))
                    .child(inline(&plan.goal, ink, cx))
                    .into_any_element(),
            );
        }
        if !plan.preview.is_empty() {
            let view = self
                .preview
                .get_or_insert_with(|| cx.new(|cx| PageView::new(true, cx)))
                .clone();
            view.update(cx, |p, cx| {
                p.set_frame(Frame {
                    radii: gpui::Corners::all(radius),
                    behind: page,
                });
                p.set_source(plan.preview.clone(), true, cx);
            });
            let mut shape = div()
                .debug_selector(|| "plan.preview".into())
                .flex()
                .flex_col()
                .w_full()
                .overflow_hidden()
                .border_1()
                .border_color(border)
                .rounded(u(10.0))
                .bg(paper)
                .child(view);
            shape.style().aspect_ratio = Some(16.0 / 9.0);
            out.push(
                div()
                    .child(Self::head(Icon::Browser, "Preview", cx))
                    .child(shape)
                    .into_any_element(),
            );
        } else {
            self.preview = None;
        }
        if !plan.steps.is_empty() {
            let steps = plan.steps.iter().map(|step| {
                div()
                    .flex()
                    .gap(u(12.0))
                    .text_size(u(13.0))
                    .line_height(u(20.15))
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(u(14.0))
                            .mt(u(3.0))
                            .border_2()
                            .border_color(border_2)
                            .rounded(u(3.5)),
                    )
                    .child(div().flex_1().min_w_0().child(inline(step, ink, cx)))
            });
            out.push(
                div()
                    .child(Self::head(Icon::ListNumbers, "Steps", cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(14.0))
                            .pl(u(22.0))
                            .children(steps),
                    )
                    .into_any_element(),
            );
        }
        if !plan.execution.is_empty() {
            let agents: Vec<AnyElement> = plan
                .execution
                .iter()
                .map(|a| {
                    let agent = a.agent;
                    let open = self.open.contains(&agent);
                    let (icon, who) = if agent == 0 {
                        (Icon::TerminalWindow, "Main".to_owned())
                    } else {
                        (Icon::Robot, format!("Agent {agent}"))
                    };
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(("plan-agent", agent as u64))
                                .flex()
                                .items_center()
                                .gap(u(12.0))
                                .py(u(5.0))
                                .cursor_pointer()
                                .child(icon.size(14.0).color(muted))
                                .child(
                                    text(13.0)
                                        .flex_shrink_0()
                                        .line_height(u(20.8))
                                        .text_color(ink)
                                        .child(who),
                                )
                                .child(
                                    text(12.5)
                                        .medium()
                                        .line_height(u(20.0))
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_color(muted)
                                        .child(a.label.clone()),
                                )
                                .child(
                                    if open {
                                        Icon::CaretDown
                                    } else {
                                        Icon::CaretRight
                                    }
                                    .size(12.0)
                                    .color(border_2),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.open.remove(&agent) {
                                        this.open.insert(agent);
                                    }
                                    cx.notify();
                                })),
                        )
                        .when(open, |d| {
                            d.child(
                                div()
                                    .pl(u(26.0))
                                    .pb(u(10.0))
                                    .text_size(u(13.0))
                                    .line_height(u(20.15))
                                    .child(inline(&a.goal, ink_2, cx)),
                            )
                        })
                        .into_any_element()
                })
                .collect();
            out.push(
                div()
                    .child(Self::head(Icon::TreeStructure, "Agents", cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(2.0))
                            .pl(u(22.0))
                            .children(agents),
                    )
                    .into_any_element(),
            );
        }
        let migration = if plan.migration.is_empty() {
            Vec::new()
        } else {
            vec![plan.migration.clone()]
        };
        let lists: [(&[String], bool, Icon, &'static str); 6] = [
            (&plan.code, true, Icon::FileCode, "Code"),
            (&plan.tests, true, Icon::TestTube, "Tests"),
            (&plan.validation, false, Icon::SealCheck, "Validation"),
            (&migration, false, Icon::Database, "Migration"),
            (&plan.risks, false, Icon::Warning, "Risks"),
            (&plan.open, false, Icon::Question, "Open"),
        ];
        for (items, paths, icon, label) in lists {
            if !items.is_empty() {
                out.push(
                    div()
                        .child(Self::head(icon, label, cx))
                        .child(Self::bullets(items, paths, cx))
                        .into_any_element(),
                );
            }
        }
        out
    }
}

impl Render for PlanPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.store.session.read(cx).draft.clone();
        let t = cx.theme();
        let (ink, ink_2, muted) = (t.text, t.text_2, t.muted);
        let content = match draft {
            None => div().child(
                text(13.0)
                    .text_color(muted)
                    .child("There is no plan yet. Switch to plan mode and describe a change."),
            ),
            Some(plan) => {
                let sections = self.view(&plan, cx);
                div()
                    .when(!plan.title.is_empty(), |d| {
                        d.child(
                            text(16.0)
                                .medium()
                                .line_height(u(22.4))
                                .mb(u(8.0))
                                .text_color(ink)
                                .child(plan.title.clone()),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(24.0))
                            .text_color(ink_2)
                            .children(sections),
                    )
            }
        };
        section(cx).child(
            div().flex().flex_col().flex_1().min_h(px(0.0)).child(
                ui::Scroll::new("plan-section")
                    .handle(&self.scroll)
                    .child(content.px(u(24.0)).pt(u(18.0)).pb(u(22.0))),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{inline_parts, split_path};

    #[test]
    fn backticks_mark_code_and_paths_lead_a_line() {
        let (shown, code) = inline_parts("Run `make test` and `x`.");
        assert_eq!(shown, "Run make test and x.");
        assert_eq!(code, [4..13, 18..19]);
        assert_eq!(inline_parts("a ` b").0, "a ` b");
        assert_eq!(split_path("src/a.rs: add it"), ("src/a.rs", "add it"));
        assert_eq!(split_path("Run this: now"), ("", "Run this: now"));
    }
}
