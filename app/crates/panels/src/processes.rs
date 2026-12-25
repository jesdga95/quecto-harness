//! The commands the session started in the background: the list, and the chosen
//! one's output following its end.

use std::sync::Arc;
use std::time::Duration;

use code::{Doc, Kind, LogView, Row};
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, ScrollHandle, SharedString, Task, Window, div};
use state::Store;
use state::client::protocol::ProcessStatus;
use state::client::{Process, clock};
use state::format::{bytes, clock_label};
use theme::{ActiveTheme as _, FontExt as _, u, zoomed};
use ui::{CopyButton, Icon};

use crate::chrome::{self, Stand};

/// How near the end, in CSS px, the output still follows.
const FOLLOW: f32 = 24.0;

/// What the log was built from. Output only grows or is replaced by the whole
/// of it, so sizes stand for the text.
#[derive(PartialEq)]
struct Built {
    id: String,
    status: ProcessStatus,
    bytes: i64,
    lines: usize,
    whole: Option<usize>,
    cut: bool,
    error: String,
}

struct Log {
    built: Built,
    doc: Arc<Doc>,
    /// What the copy button takes.
    text: SharedString,
}

pub struct ProcessesPanel {
    store: Store,
    scroll: ScrollHandle,
    /// The command whose whole log was asked for.
    whole_for: String,
    log: Option<Log>,
    /// Redraws the ages while something runs.
    tick: Option<Task<()>>,
}

impl ProcessesPanel {
    pub fn new(store: Store, _: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store.procs, |_, _, cx| cx.notify()).detach();
        ProcessesPanel {
            store,
            scroll: ScrollHandle::new(),
            whole_for: String::new(),
            log: None,
            tick: None,
        }
    }

    /// How far down the log is scrolled, in window px.
    pub fn scroll_offset(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    fn keep_time(&mut self, running: bool, cx: &mut Context<Self>) {
        if !running {
            self.tick = None;
        } else if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    /// Builds the chosen command's lines when they have changed. True on the
    /// render that did.
    fn build(&mut self, proc: &Process, cx: &App) -> bool {
        let data = self.store.procs.read(cx);
        let wanted = self.whole_for == proc.id;
        let whole = data.output.get(&proc.id).filter(|_| wanted);
        let error = if wanted {
            data.errors.get(&proc.id).cloned().unwrap_or_default()
        } else {
            String::new()
        };
        let built = Built {
            id: proc.id.clone(),
            status: proc.status.clone(),
            bytes: proc.bytes,
            lines: proc.tail.len(),
            whole: whole.map(|(text, cut)| text.len() * 2 + usize::from(*cut)),
            cut: proc.tail_cut && !proc.spill.is_empty() && whole.is_none(),
            error,
        };
        if self.log.as_ref().is_some_and(|l| l.built == built) {
            return false;
        }
        let text: String = match whole {
            Some((out, _)) => out.strip_suffix('\n').unwrap_or(out).to_owned(),
            None => proc.tail.join("\n"),
        };
        let row = |kind, text: &str| Row {
            kind,
            number: None,
            text: text.to_owned(),
        };
        let mut rows = Vec::new();
        if built.cut {
            rows.push(row(
                Kind::Fold,
                "More output is available in the log. Show log",
            ));
        }
        rows.extend(
            format!("$ {}", proc.command)
                .split('\n')
                .map(|l| row(Kind::Prompt, l)),
        );
        if !built.error.is_empty() {
            rows.push(row(Kind::Bad, &built.error));
        }
        if !text.is_empty() {
            rows.extend(
                text.split('\n')
                    .map(|l| row(Kind::Line, l.strip_suffix('\r').unwrap_or(l))),
            );
        } else if proc.status == ProcessStatus::Running {
            rows.push(row(Kind::Muted, "Nothing printed yet"));
        }
        if whole.is_some_and(|(_, cut)| *cut) {
            rows.push(row(Kind::Muted, "The log is longer than the panel holds."));
        }
        if proc.status != ProcessStatus::Running {
            let bad = proc.status == ProcessStatus::Done && proc.exit_code != Some(0);
            let kind = if bad { Kind::Bad } else { Kind::Muted };
            rows.push(row(kind, &ending(proc, clock::now_ms())));
        }
        self.log = Some(Log {
            built,
            doc: Arc::new(Doc::from_rows(rows)),
            text: text.into(),
        });
        true
    }

    /// Reads the whole saved log of a command in place of its last lines.
    pub fn show_whole(&mut self, id: String, cx: &mut Context<Self>) {
        self.whole_for.clone_from(&id);
        self.store.load_process_output(id, cx);
        cx.notify();
    }

    fn detail(&mut self, proc: &Process, cx: &mut Context<Self>) -> AnyElement {
        // Judged before the new lines are laid out, so output that arrives
        // while the reader is at the end keeps them there.
        let end = f32::from(self.scroll.max_offset().y + self.scroll.offset().y);
        let at_end = end < f32::from(zoomed(FOLLOW, cx));
        let changed = self.build(proc, cx);
        let Some(log) = &self.log else {
            return div().into_any_element();
        };
        let (doc, text) = (log.doc.clone(), log.text.clone());
        let id = proc.id.clone();

        let mut head = chrome::detail_head(cx).child(
            chrome::detail_meta()
                .child(
                    div()
                        .flex_shrink_0()
                        .mono(cx)
                        .child(format!("pid {}", proc.pid)),
                )
                .child(div().flex_shrink_0().mono(cx).child(bytes(proc.bytes))),
        );
        if !proc.spill.is_empty() {
            let id = id.clone();
            head = head.child(
                chrome::action("processes.full", Icon::FileText, "Full log", false, cx)
                    .debug_selector(|| "processes.full".into())
                    .on_click(cx.listener(move |this, _, _, cx| this.show_whole(id.clone(), cx))),
            );
        }
        head = head.child(CopyButton::new("processes.copy", text, "Copy the output"));
        if proc.status == ProcessStatus::Running {
            let (id, name) = (id.clone(), format!("processes.stop:{id}"));
            head = head.child(
                chrome::action("processes.stop", Icon::Stop, "Stop", true, cx)
                    .debug_selector(move || name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.stop_process(id.clone(), cx);
                    })),
            );
        }

        let view = cx.entity().downgrade();
        let shown = id;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .mx(u(10.0))
                    .mb(u(10.0))
                    .rounded(u(10.0))
                    .clip_rounded()
                    .overflow_hidden()
                    .bg(cx.theme().term_bg)
                    .child(
                        LogView::new("processes.log", doc)
                            .handle(&self.scroll)
                            .follow(changed && at_end)
                            .on_fold(move |_, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.show_whole(shown.clone(), cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// How long a command ran, or has been running.
fn age(proc: &Process, now: i64) -> String {
    clock_label((proc.ended_at.unwrap_or(now) - proc.started_at) as f64 / 1000.0)
}

fn ago(at: i64, now: i64) -> String {
    let min = crate::measure::round((now - at) as f64 / 60000.0);
    if min < 1 {
        "just now".into()
    } else if min < 60 {
        format!("{min} min ago")
    } else {
        format!("{} h ago", crate::measure::round(min as f64 / 60.0))
    }
}

/// The line under a command that has ended.
fn ending(proc: &Process, now: i64) -> String {
    let age = age(proc, now);
    match (&proc.status, proc.exit_code) {
        (ProcessStatus::Stopped, _) => format!("Stopped after {age}"),
        (_, None) => format!("Ended after {age}"),
        (_, Some(code)) => format!("Exited with {code} after {age}"),
    }
}

fn stand(proc: &Process) -> Stand {
    match proc.status {
        ProcessStatus::Running => Stand::Background,
        ProcessStatus::Stopped => Stand::Stopped,
        _ if proc.exit_code == Some(0) => Stand::Ok,
        _ => Stand::Crit,
    }
}

/// The word or clock at the end of a row.
fn side(proc: &Process, now: i64, cx: &App) -> Option<AnyElement> {
    let t = cx.theme();
    let pill = |text: String, bg, fg| {
        chrome::text(11.0)
            .px(u(6.0))
            .line_height(u(18.0))
            .rounded(u(5.0))
            .bg(bg)
            .text_color(fg)
            .child(text)
            .into_any_element()
    };
    match proc.status {
        ProcessStatus::Running => Some(div().mono(cx).child(age(proc, now)).into_any_element()),
        ProcessStatus::Stopped => Some(pill("Stopped".into(), t.surface_2, t.muted)),
        _ => proc.exit_code.map(|code| {
            let (bg, fg) = if code == 0 {
                (t.ok_bg, t.ok)
            } else {
                (t.crit_bg, t.crit)
            };
            pill(format!("Exit {code}"), bg, fg)
        }),
    }
}

impl Render for ProcessesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.store.procs.read(cx);
        let running = data
            .procs
            .iter()
            .filter(|p| p.status == ProcessStatus::Running)
            .count();
        let ended = data.procs.len() - running;
        // The newest command is what a reader opening the section came for.
        let shown = data
            .procs
            .iter()
            .find(|p| p.id == data.open)
            .or(data.procs.last())
            .cloned();
        self.keep_time(running > 0, cx);
        let Some(shown) = shown else {
            return chrome::empty(
                "No processes",
                Icon::Terminal,
                "Nothing in the background",
                "Servers, watchers and long builds the agent starts keep running here, with their output.",
                cx,
            );
        };

        let now = clock::now_ms();
        let mut rows = Vec::new();
        for proc in self.store.procs.read(cx).procs.iter().rev() {
            let id = proc.id.clone();
            let name = format!("processes.row:{id}");
            let note = if proc.status == ProcessStatus::Running {
                format!("Started {}", ago(proc.started_at, now))
            } else {
                format!(
                    "Ran {}, ended {}",
                    age(proc, now),
                    ago(proc.ended_at.unwrap_or(now), now)
                )
            };
            let title = chrome::text(12.0)
                .mono(cx)
                .child(proc.command.replace('\n', " "));
            let command: SharedString = proc.command.clone().into();
            rows.push(
                chrome::row(
                    name,
                    proc.id == shown.id,
                    chrome::mark(stand(proc), cx),
                    title,
                    note.into(),
                    side(proc, now, cx),
                    cx,
                )
                .tooltip(ui::Tooltip::text(command))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store.show_processes(Some(id.clone()), cx);
                }))
                .into_any_element(),
            );
        }

        let mut label = if running > 0 {
            format!("{running} running")
        } else {
            "None running".into()
        };
        if ended > 0 {
            label.push_str(&format!(", {ended} ended"));
        }
        let mut top = chrome::path_row(label, running > 0, cx);
        if running > 1 {
            top = top.child(
                chrome::action("processes.stop_all", Icon::Stop, "Stop all", true, cx).on_click(
                    cx.listener(|this, _, _, cx| {
                        let ids: Vec<String> = this
                            .store
                            .procs
                            .read(cx)
                            .procs
                            .iter()
                            .filter(|p| p.status == ProcessStatus::Running)
                            .map(|p| p.id.clone())
                            .collect();
                        for id in ids {
                            this.store.stop_process(id, cx);
                        }
                    }),
                ),
            );
        }
        let list = chrome::list_box("processes.list", rows, cx);
        let detail = self.detail(&shown, cx);
        chrome::section(cx).child(top).child(list).child(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings_say_how_it_stopped() {
        let mut p = Process {
            status: ProcessStatus::Done,
            exit_code: Some(2),
            ended_at: Some(65_000),
            ..Default::default()
        };
        assert_eq!(ending(&p, 0), "Exited with 2 after 1m 5s");
        p.exit_code = None;
        assert_eq!(ending(&p, 0), "Ended after 1m 5s");
        p.status = ProcessStatus::Stopped;
        assert_eq!(ending(&p, 0), "Stopped after 1m 5s");
    }
}
