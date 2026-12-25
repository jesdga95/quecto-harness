//! One step of a turn: an icon, a name, what it was about, and the body it
//! opens on.

use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;
use std::time::Duration;

use client::{ShellAction, ToolItem, TranscriptItem as Item, tools};
use code::{Doc, FileBlock, Memory, MonoBlock, TerminalCard, WriteDiff, cached};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, Entity, IntoElement, RenderOnce, SharedString, Task, Window,
    div, img,
};
use serde_json::Value;
use state::Store;
use state::format::{clock_label, status_label};
use state::question::asked;
use state::steps::{mcp_of, step_desc, step_failed, step_name, string_arg, todos_of};
use text::{Prose, ProseState, Variant};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{Icon, IconButton, IconStyle, Spinner, transition};

use crate::search::SearchResults;
use crate::shot::{open_outside, shot};
use crate::todo::TodoList;

type OnToggle = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct StepRow {
    item: Item,
    live: bool,
    opened: bool,
    on_toggle: Option<OnToggle>,
}

impl StepRow {
    pub fn new(item: Item) -> StepRow {
        StepRow {
            item,
            live: false,
            opened: false,
            on_toggle: None,
        }
    }

    /// Set on the row the model is still writing into.
    pub fn live(mut self, live: bool) -> StepRow {
        self.live = live;
        self
    }

    /// Holds the row open until the reader opens or closes it.
    pub fn opened(mut self, opened: bool) -> StepRow {
        self.opened = opened;
        self
    }

    /// Called when a click changes the row's height, so a list can measure it
    /// again.
    pub fn on_toggle(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> StepRow {
        self.on_toggle = Some(Rc::new(f));
        self
    }
}

fn child(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(id.clone().into(), name.into())
}

fn meta<'a>(t: &'a ToolItem, key: &str) -> Option<&'a Value> {
    t.meta.as_ref().and_then(|m| m.get(key))
}

fn icon_of(item: &Item, background: bool) -> Icon {
    match item {
        Item::Reasoning(_) => Icon::Brain,
        Item::Permission(_) => Icon::ShieldCheck,
        Item::Compaction(_) => Icon::ArrowsIn,
        Item::Error(_) => Icon::WarningCircle,
        Item::Report(_) => Icon::Ghost,
        Item::Tool(t) => match t.name.as_str() {
            tools::READ => Icon::FileText,
            tools::READ_IMAGE => Icon::ImageSquare,
            tools::GREP | tools::WEB_SEARCH => Icon::MagnifyingGlass,
            tools::WRITE | tools::EDIT => Icon::PencilSimple,
            tools::TODO_WRITE | tools::EXIT_PLAN_MODE | tools::WRITE_PLAN => Icon::ListChecks,
            tools::ASK_USER_QUESTION => Icon::Question,
            tools::SUBAGENT if background => Icon::Ghost,
            tools::SUBAGENT => Icon::Robot,
            tools::SCHEDULE => Icon::Clock,
            tools::REMEMBER => Icon::NotePencil,
            tools::SEND_MESSAGE => Icon::PaperPlaneTilt,
            name if name.starts_with("mcp__") => Icon::Plug,
            _ => Icon::Terminal,
        },
        _ => Icon::Terminal,
    }
}

/// One replacement of a write or edit, or the whole of it.
struct Part {
    removed: String,
    added: String,
    counts: (i64, i64),
}

fn count(text: &str) -> i64 {
    if text.is_empty() {
        0
    } else {
        text.strip_suffix('\n').unwrap_or(text).split('\n').count() as i64
    }
}

/// What a write or edit put in the file, as the text it wrote and the lines it
/// counted.
struct Edit {
    counts: (i64, i64),
    parts: Vec<Part>,
}

fn edit_of(t: &ToolItem) -> Option<Edit> {
    if t.name != tools::WRITE && t.name != tools::EDIT {
        return None;
    }
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or("").to_owned();
    // An edit carries a list of replacements; an older one names a single one
    // at the top level.
    let list = t.args.get("edits").and_then(Value::as_array);
    let side = |key: &str| match list {
        Some(list) => list
            .iter()
            .map(|e| text(e.get(key)))
            .collect::<Vec<_>>()
            .join("\n"),
        None => text(t.args.get(key)),
    };
    let (added, removed) = if t.name == tools::WRITE {
        (text(t.args.get("content")), String::new())
    } else {
        (side("new_string"), side("old_string"))
    };
    let number = |k: &str| meta(t, k).and_then(Value::as_i64);
    let counts = match (number("added"), number("removed")) {
        (Some(a), Some(r)) => (a, r),
        _ => (count(&added), count(&removed)),
    };
    // Each replacement is a diff of its own, counted from its own arguments,
    // since the harness counts only the call as a whole.
    let parts = match list {
        Some(list) if list.len() > 1 => list
            .iter()
            .map(|e| {
                let (added, removed) = (text(e.get("new_string")), text(e.get("old_string")));
                let counts = (count(&added), count(&removed));
                Part {
                    removed,
                    added,
                    counts,
                }
            })
            .collect(),
        _ => vec![Part {
            removed,
            added,
            counts,
        }],
    };
    Some(Edit { counts, parts })
}

/// The settings and state a row reads beside its item.
#[derive(Default)]
struct Context {
    plan_title: String,
    subagent_wait: bool,
    limit_bytes: i64,
}

fn context(cx: &App) -> Context {
    let Some(store) = cx.try_global::<Store>() else {
        return Context {
            limit_bytes: 16384,
            ..Context::default()
        };
    };
    let config = store.app.read(cx).config.as_ref();
    Context {
        plan_title: store
            .session
            .read(cx)
            .draft
            .as_ref()
            .map(|d| d.title.clone())
            .unwrap_or_default(),
        subagent_wait: config.is_some_and(|c| c.subagent_wait),
        limit_bytes: config.map_or(16384, |c| c.output_limit_bytes),
    }
}

/// Text a step shows: the model's own line breaks, at the size of a step. It
/// selects on its own.
fn step_text(id: ElementId, text: &str, live: bool, window: &mut Window, cx: &mut App) -> Div {
    let scope = code::scope_of(&id);
    let state: Entity<ProseState> = window.use_keyed_state(id, cx, |_, cx| {
        let mut state = ProseState::new(cx);
        state.set_plain();
        state.set_variant(Variant::Note);
        state.set_scope(scope);
        state
    });
    let changed = state.read(cx).source().as_ref() != text || state.read(cx).busy() != live;
    if changed {
        let text = text.to_owned();
        state.update(cx, |s, cx| s.set_text(text, live, cx));
    }
    div().child(code::selectable(scope, Prose::new(&state)))
}

/// Asks for another frame a second on, while a running call shows its clock.
fn tick(id: ElementId, window: &mut Window, cx: &mut App) {
    let state = window.use_keyed_state(child(&id, "tick"), cx, |_, _| None::<Task<()>>);
    if state.read(cx).is_some() {
        return;
    }
    let weak = state.downgrade();
    let task = window.spawn(cx, async move |cx| {
        cx.background_executor().timer(Duration::from_secs(1)).await;
        let _ = weak.update(cx, |task, cx| {
            *task = None;
            cx.notify();
        });
    });
    state.update(cx, |s, _| *s = Some(task));
}

impl RenderOnce for StepRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let item = &self.item;
        let id: ElementId = ElementId::Name(format!("step:{}", item.id()).into());
        let key: SharedString = format!("step:{}", item.id()).into();
        let context = context(cx);
        let tool = item.as_tool();

        let running = tool.is_some_and(|t| t.running);
        let command = string_arg(item, "command").to_owned();
        let path = string_arg(item, "path").to_owned();
        let failed = step_failed(item);
        let name = step_name(item);
        let desc = step_desc(item, self.live, &context.plan_title);
        let bash = tool.filter(|t| t.name == tools::BASH);
        // A background bash call has no output to show, only its process.
        let proc = bash
            .and_then(|t| meta(t, "process"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        // A foreground call the turn waits on can be moved or stopped.
        let waiting =
            bash.is_some_and(|t| t.running && t.args.get("background") != Some(&Value::Bool(true)));
        let expandable = match item {
            Item::Compaction(c) => !c.summary.is_empty(),
            Item::Proc(p) => !p.tail.is_empty(),
            Item::Report(r) => !r.text.is_empty(),
            _ => true,
        };
        let open = Memory::toggled(&key, cx).unwrap_or(self.opened) && expandable;
        // A run the launcher is not waiting on. Before the call answers, its
        // own wait decides, or the setting.
        let background = tool.is_some_and(|t| {
            if t.name != tools::SUBAGENT {
                return false;
            }
            if !t.running {
                return meta(t, "background") == Some(&Value::Bool(true));
            }
            match t.args.get("wait") {
                Some(wait) => wait == &Value::Bool(false),
                None => !context.subagent_wait,
            }
        });
        let edit = tool.and_then(edit_of);
        // A write that failed opens on its error instead.
        let wrote = tool.is_some_and(|t| {
            t.running
                || ["wrote ", "replaced ", "edited "]
                    .iter()
                    .any(|p| t.output.starts_with(p))
        });
        let clock = bash.map_or_else(String::new, |t| {
            if !t.running {
                return match t.ran_ms {
                    Some(ms) if ms >= 5000 => clock_label(ms as f64 / 1000.0),
                    _ => String::new(),
                };
            }
            let Some(started) = t.started_at else {
                return String::new();
            };
            tick(id.clone(), window, cx);
            let on = clock_label((client::clock::now_ms() - started) as f64 / 1000.0);
            match t.timeout_s {
                Some(limit) if limit > 0 => format!("{on} of {}", clock_label(limit as f64)),
                _ => on,
            }
        });
        let child_status = tool
            .and_then(|t| t.child.as_ref())
            .map(|c| c.status)
            .filter(|s| *s != client::TurnStatus::Idle);

        let t = cx.theme();
        let (ink, muted, border, border_2, crit, ok, surface_2) = (
            t.text,
            t.muted,
            t.border,
            t.border_2,
            t.crit,
            t.ok,
            t.surface_2,
        );
        let turned = transition::number(
            &id,
            "caret",
            if open { 1.0 } else { 0.0 },
            Duration::from_millis(120),
            window,
            cx,
        );
        // In the row the caret takes the icons' colour; beside the actions of a
        // waiting one it is fainter.
        let caret = |color| {
            div().flex().flex_shrink_0().items_center().child(
                Icon::CaretRight
                    .size(13.0)
                    .color(color)
                    .rotate(turned * FRAC_PI_2),
            )
        };
        let small = |text: String, color| {
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(u(12.0))
                .line_height(u(18.0))
                .text_color(color)
                .child(text)
        };
        let is_path = tool.is_some_and(|t| t.name != tools::GREP) && !path.is_empty();

        let toggle = self.on_toggle.clone();
        let toggle_key = key.clone();
        let selector = format!("transcript.step:{}", item.id());
        let row =
            div()
                .id(child(&id, "row"))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap(u(8.0))
                .mx(u(-8.0))
                .px(u(8.0))
                .py(u(5.0))
                .rounded(u(8.0))
                .text_size(u(13.0))
                .line_height(u(19.5))
                .text_color(ink)
                .when(waiting, |d| d.pr(u(100.0)))
                .when(expandable, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(surface_2))
                        .on_click(move |_, window, cx| {
                            Memory::set_open(toggle_key.clone(), !open, cx);
                            if let Some(toggle) = &toggle {
                                toggle(window, cx);
                            }
                            window.refresh();
                        })
                })
                .child(icon_of(item, background).size(15.0).color(
                    if matches!(item, Item::Error(_)) {
                        crit
                    } else {
                        muted
                    },
                ))
                .child(div().medium().whitespace_nowrap().child(name))
                .child(div().text_color(border_2).child("\u{b7}"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(if failed { crit } else { muted })
                        .when(is_path && !failed, |d| d.underline())
                        .child(desc.replace('\n', " ")),
                )
                .when(proc.is_some(), |d| {
                    d.child(small("Background".into(), muted))
                })
                .when_some(
                    edit.as_ref()
                        .filter(|e| wrote && (e.counts.0 > 0 || e.counts.1 > 0)),
                    |d, e| {
                        d.child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .gap(u(7.2))
                                .mono(cx)
                                .text_size(u(12.0))
                                .line_height(u(18.0))
                                .child(div().text_color(ok).child(format!("+{}", e.counts.0)))
                                .child(
                                    div()
                                        .text_color(crit)
                                        .child(format!("\u{2212}{}", e.counts.1)),
                                ),
                        )
                    },
                )
                .map(|d| match item {
                    Item::Permission(p) => match p.outcome.as_deref() {
                        Some(said) if !said.is_empty() => d.child(small(said.to_owned(), muted)),
                        _ => d,
                    },
                    Item::Tool(t) if t.name == tools::EXIT_PLAN_MODE && !t.running => {
                        let said = if t.output == "approved" {
                            "Approved"
                        } else if t.output.starts_with("not approved") {
                            "Revised"
                        } else {
                            ""
                        };
                        d.child(small(said.into(), muted))
                    }
                    _ => d,
                })
                .when_some(
                    tool.and_then(|t| t.exit_code).filter(|&c| c != 0),
                    |d, c| d.child(small(format!("Exit {c}"), crit)),
                )
                .when(!clock.is_empty(), |d| d.child(small(clock, muted)))
                .map(|d| match child_status {
                    Some(status) => d
                        .child(small(
                            status_label(&format!("{status:?}").to_ascii_lowercase()).into(),
                            muted,
                        ))
                        .child(Spinner::new(child(&id, "spinner"))),
                    None if running => d.child(Spinner::new(child(&id, "spinner"))),
                    None => d,
                })
                .when(expandable && !waiting, |d| d.child(caret(muted)));

        let call = item.id().to_owned();
        let action = |name: &'static str, icon, label: &'static str, action, style| {
            let call = call.clone();
            let selector = format!("transcript.{name}:{call}");
            div().debug_selector(move || selector.clone()).child(
                IconButton::new(child(&id, name), icon, label)
                    .style(style)
                    .icon_size(14.0)
                    .on_click(move |_, _, cx| {
                        if let Some(store) = cx.try_global::<Store>().cloned() {
                            store.shell_action(call.clone(), action, cx);
                        }
                    }),
            )
        };
        let line = div()
            .relative()
            .flex()
            .flex_col()
            .child(row)
            .when(waiting, |d| {
                // The actions sit over the end of the row rather than in it.
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .gap(u(8.0))
                        .child(div().w(u(1.0)).h(u(14.0)).bg(border))
                        .child(
                            div()
                                .flex()
                                .gap(u(2.0))
                                .child(action(
                                    "step_stop",
                                    Icon::Stop,
                                    "Stop",
                                    ShellAction::Stop,
                                    IconStyle::Danger,
                                ))
                                .child(action(
                                    "step_background",
                                    Icon::ArrowSquareOut,
                                    "Move to the background",
                                    ShellAction::Background,
                                    IconStyle::Plain,
                                )),
                        )
                        .child(caret(border_2)),
                )
            });

        div()
            .flex()
            .flex_col()
            .w_full()
            .child(line)
            .when(open, |d| {
                let parts = Body {
                    id: &id,
                    live: self.live,
                    failed,
                    command,
                    path,
                    proc,
                    edit: edit.filter(|_| wrote),
                    limit_bytes: context.limit_bytes,
                };
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(8.0))
                        .mt(u(4.0))
                        .mb(u(8.0))
                        .ml(u(23.0))
                        .children(parts.build(item, window, cx)),
                )
            })
    }
}

struct Body<'a> {
    id: &'a ElementId,
    live: bool,
    failed: bool,
    command: String,
    path: String,
    proc: Option<String>,
    edit: Option<Edit>,
    limit_bytes: i64,
}

/// A quiet line in a body.
fn note(text: impl Into<SharedString>, color: gpui::Hsla) -> Div {
    div()
        .text_size(u(11.5))
        .line_height(u(17.25))
        .text_color(color)
        .child(text.into())
}

/// A line of answer in a body, at the step's size.
fn said(text: String, cx: &App) -> Div {
    div()
        .text_size(u(13.0))
        .line_height(u(19.5))
        .text_color(cx.theme().text_2)
        .child(text)
}

/// The picture a call sent the model, whole rather than cropped.
fn picture(file: &str, cx: &mut App) -> Option<AnyElement> {
    let image = shot(file, cx)?;
    let open = image.clone();
    let t = cx.theme();
    Some(
        div()
            .flex()
            .child(
                div()
                    .id(SharedString::from(format!("shot:{file}")))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| open_outside(&open, cx))
                    .max_w_full()
                    .border(u(1.0))
                    .border_color(t.hair)
                    .rounded(u(8.0))
                    .bg(t.surface_2)
                    .child(img(image).rounded(u(7.0)).max_w_full().max_h(u(360.0))),
            )
            .into_any_element(),
    )
}

impl Body<'_> {
    fn build(self, item: &Item, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let id = self.id;
        let t = cx.theme();
        let (muted, crit) = (t.muted, t.crit);
        let mut out: Vec<AnyElement> = Vec::new();
        let mono = |name: String, text: &str| -> AnyElement {
            MonoBlock::new(child(id, name), text.to_owned()).into_any_element()
        };
        let mut text = |name: &str, value: &str, live: bool, out: &mut Vec<AnyElement>| {
            let id = child(id, name.to_owned());
            out.push(step_text(id, value, live, window, cx).into_any_element());
        };
        let tool = match item {
            Item::Reasoning(r) => {
                text("text", &r.text, self.live, &mut out);
                return out;
            }
            Item::Compaction(c) => {
                text("text", &c.summary, false, &mut out);
                return out;
            }
            Item::Error(e) => {
                text("text", &e.message, false, &mut out);
                return out;
            }
            Item::Report(r) => {
                text("text", &r.text, false, &mut out);
                return out;
            }
            Item::Proc(p) => {
                out.push(mono("tail".into(), &p.tail.join("\n")));
                return out;
            }
            Item::Permission(p) => {
                out.push(mono("command".into(), &p.command));
                return out;
            }
            Item::Tool(t) => t,
            _ => return out,
        };

        if mcp_of(&tool.name, tool.meta.as_ref()).is_some() {
            for (i, (key, value)) in tool.args.iter().enumerate() {
                let shown = match value {
                    Value::String(s) => s.clone(),
                    other => serde_json::to_string_pretty(other).unwrap_or_default(),
                };
                out.push(note(key.clone(), muted).into_any_element());
                out.push(mono(format!("arg{i}"), &shown));
            }
            let images = meta(tool, "images").and_then(Value::as_array);
            for file in images.into_iter().flatten().filter_map(Value::as_str) {
                out.extend(picture(file, cx));
            }
            if !tool.output.is_empty() {
                let (word, color) = if self.failed {
                    ("Failed", crit)
                } else {
                    ("Result", muted)
                };
                out.push(note(word, color).into_any_element());
                out.push(mono("output".into(), &tool.output));
            }
            if tool.truncated {
                out.push(note("Truncated, head and tail kept", muted).into_any_element());
            }
            return out;
        }
        if self.failed {
            out.push(mono("output".into(), &tool.output));
            return out;
        }
        let image = meta(tool, "image").and_then(Value::as_str);
        match tool.name.as_str() {
            tools::TODO_WRITE => {
                out.push(TodoList::new(child(id, "todos"), todos_of(item)).into_any_element());
            }
            tools::ASK_USER_QUESTION => {
                let questions = asked(&tool.args);
                if questions.len() > 1 {
                    if !tool.output.is_empty() {
                        out.push(said(tool.output.clone(), cx).into_any_element());
                    }
                } else {
                    // A typed answer matches no label and marks nothing.
                    let chosen: Vec<&str> = tool.output.split(", ").collect();
                    let (ink, ink_2) = (cx.theme().text, cx.theme().text_2);
                    let options = questions
                        .first()
                        .map(|q| &q.options[..])
                        .unwrap_or_default();
                    out.push(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(4.0))
                            .text_size(u(13.0))
                            .line_height(u(19.5))
                            .children(options.iter().map(|o| {
                                let on = chosen.contains(&o.label.as_str());
                                div()
                                    .text_color(if on { ink } else { ink_2 })
                                    .child(o.label.clone())
                            }))
                            .into_any_element(),
                    );
                    if !tool.output.is_empty() {
                        out.push(said(format!("Answered {}", tool.output), cx).into_any_element());
                    }
                }
            }
            tools::EXIT_PLAN_MODE => {
                if let Some(asked) = tool.output.strip_prefix("not approved: ") {
                    out.push(said(format!("Asked for: {asked}"), cx).into_any_element());
                } else if !tool.output.is_empty() {
                    text("text", &tool.output, false, &mut out);
                }
            }
            tools::BASH => match self.proc {
                Some(proc) => {
                    let (ink, ink_2) = (cx.theme().text, cx.theme().text_2);
                    out.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(8.0))
                            .child(said("Running in the background.".into(), cx))
                            .child(
                                div()
                                    .id(child(id, "tail"))
                                    .text_size(u(12.0))
                                    .line_height(u(18.0))
                                    .text_color(ink_2)
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(ink))
                                    .child("Open its tail")
                                    .on_click(move |_, _, cx| {
                                        if let Some(store) = cx.try_global::<Store>().cloned() {
                                            store.show_processes(Some(proc.clone()), cx);
                                        }
                                    }),
                            )
                            .into_any_element(),
                    );
                }
                None => out.push(
                    TerminalCard::new(
                        child(id, "term"),
                        self.command,
                        tool.output.clone(),
                        tool.exit_code,
                    )
                    .truncated(tool.truncated, self.limit_bytes)
                    .into_any_element(),
                ),
            },
            tools::SUBAGENT => {
                let task = string_arg(item, "task");
                if !task.is_empty() {
                    text("task", task, false, &mut out);
                }
                if !tool.output.is_empty() {
                    text("text", &tool.output, false, &mut out);
                }
            }
            tools::SEND_MESSAGE => {
                let message = string_arg(item, "text");
                if !message.is_empty() {
                    text("text", message, false, &mut out);
                }
                if !tool.output.is_empty() {
                    out.push(note(tool.output.clone(), muted).into_any_element());
                }
            }
            tools::READ_IMAGE if image.is_some() => {
                out.extend(image.and_then(|file| picture(file, cx)));
            }
            tools::READ if !tool.output.is_empty() => {
                let key = format!("{id}-read");
                let print = tool.output.len() as u64;
                let doc = cached(key, print, cx, || Doc::read(&tool.output, &self.path));
                out.push(FileBlock::new(child(id, "file"), doc).into_any_element());
            }
            tools::WEB_SEARCH => {
                out.push(SearchResults::new(child(id, "hits"), tool.clone()).into_any_element());
            }
            _ => match self.edit.filter(|_| !self.path.is_empty()) {
                Some(edit) => {
                    for (i, part) in edit.parts.into_iter().enumerate() {
                        let open = self.path.clone();
                        out.push(
                            WriteDiff::new(
                                child(id, format!("write{i}")),
                                self.path.clone(),
                                part.removed,
                                part.added,
                                part.counts,
                            )
                            .on_open(move |_, cx| {
                                if let Some(store) = cx.try_global::<Store>().cloned() {
                                    store.open_file(&open, 0, cx);
                                }
                            })
                            .into_any_element(),
                        );
                    }
                }
                None => {
                    if !tool.output.is_empty() {
                        out.push(mono("output".into(), &tool.output));
                    }
                    if tool.truncated {
                        out.push(
                            note("Truncated to 16 kb, head and tail kept", muted)
                                .into_any_element(),
                        );
                    }
                }
            },
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> ToolItem {
        ToolItem {
            id: "t1".into(),
            name: name.into(),
            args: args.as_object().expect("an object").clone(),
            ..Default::default()
        }
    }

    #[test]
    fn several_replacements_are_counted_apart() {
        let t = call(
            tools::EDIT,
            serde_json::json!({"path": "a", "edits": [
                {"old_string": "x\ny\n", "new_string": "z"},
                {"old_string": "q"},
            ]}),
        );
        let edit = edit_of(&t).expect("an edit");
        assert_eq!(edit.counts, (1, 4));
        let parts: Vec<_> = edit.parts.iter().map(|p| p.counts).collect();
        assert_eq!(parts, [(1, 2), (0, 1)]);
    }

    #[test]
    fn malformed_arguments_count_nothing() {
        let t = call(tools::WRITE, serde_json::json!({"content": 3}));
        assert_eq!(edit_of(&t).expect("a write").counts, (0, 0));
    }
}
