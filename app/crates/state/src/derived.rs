//! What the screens work out from the entities without keeping it: session
//! markers, the lines of a fold, reply copy text and the attachment list.

use crate::app::AppData;
use crate::proc::ProcData;
use crate::session::SessionData;
use crate::steps::{step_desc, step_name};
use crate::turns::Turn;
use client::protocol::ProcessStatus;
use client::{Attached, TranscriptItem as Item, TurnStatus};
use std::collections::BTreeSet;

/// Held on a person. The open session reads its own cards, the rest the feed.
pub fn needs_you(id: &str, app: &AppData, session: &SessionData) -> bool {
    if id == session.id {
        return session.open_permissions().next().is_some() || session.pending_question().is_some();
    }
    app.states.get(id) == Some(&TurnStatus::Waiting)
}

pub fn is_working(id: &str, app: &AppData, session: &SessionData) -> bool {
    if id == session.id {
        return session.status != TurnStatus::Idle;
    }
    app.states.get(id).is_some_and(|s| *s != TurnStatus::Idle)
}

/// A command is running in the background.
pub fn has_background(id: &str, app: &AppData, session: &SessionData, procs: &ProcData) -> bool {
    if id == session.id {
        return procs
            .procs
            .iter()
            .any(|p| p.status == ProcessStatus::Running);
    }
    app.running.get(id).is_some_and(|n| *n > 0)
}

/// The whole reply a turn ends with: every block since the message before it,
/// which tool calls split apart.
pub fn reply_text(items: &[Item], last: usize) -> String {
    let mut parts: Vec<&str> = items[..=last]
        .iter()
        .rev()
        .take_while(|i| !matches!(i, Item::User(_)))
        .filter_map(|i| match i {
            Item::Assistant(a) => Some(a.text.as_str()),
            _ => None,
        })
        .collect();
    parts.reverse();
    parts.join("\n\n")
}

/// Notices the model has not answered yet, which sit open.
pub fn unanswered(items: &[Item]) -> BTreeSet<String> {
    items
        .iter()
        .rev()
        .take_while(|i| !matches!(i, Item::Assistant(_)))
        .filter(|i| matches!(i, Item::Proc(_) | Item::Report(_)))
        .map(|i| i.id().to_owned())
        .collect()
}

/// The name and description a live fold shows: the newest call still running,
/// or else its newest step. Empty when it holds none.
pub fn now_step(items: &[Item], fold: &[usize], plan_title: &str) -> (String, String) {
    let rows = || fold.iter().rev().map(|&i| &items[i]);
    let running = rows().find(|i| matches!(i, Item::Tool(t) if t.running));
    let step = running.or_else(|| {
        rows().find(|i| !matches!(i, Item::User(_) | Item::Assistant(_)) && is_step(i))
    });
    step.map_or_else(Default::default, |step| {
        (step_name(step), step_desc(step, true, plan_title))
    })
}

fn is_step(item: &Item) -> bool {
    matches!(
        item,
        Item::Tool(_) | Item::Reasoning(_) | Item::Permission(_) | Item::Proc(_) | Item::Report(_)
    )
}

/// The turn whose fold shows the wait for the model. When none does and the
/// model is awaited, the wait is a row of its own at the end.
pub fn wait_turn<'a>(turns: &'a [Turn], session: &SessionData) -> Option<&'a str> {
    if !session.awaiting_model || session.status == TurnStatus::Compacting {
        return None;
    }
    turns
        .last()
        .filter(|t| !t.fold.is_empty())
        .map(|t| t.key.as_str())
}

/// The seconds a wait has taken before its clock is drawn.
pub const WAIT_CLOCK_FROM: i64 = 2;

pub fn waited_seconds(session: &SessionData, now: i64) -> i64 {
    if !session.awaiting_model {
        return 0;
    }
    (now - session.wait_since).div_euclid(1000).max(0)
}

pub fn wait_clock(seconds: i64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    format!("{}m {}s", seconds / 60, seconds % 60)
}

/// Whether a run of steps starts open: the newest one of a live turn.
pub fn run_starts_open(turn: &Turn, run: &[usize]) -> bool {
    let newest = match turn.entries.last() {
        Some(crate::turns::Entry::Run(last)) => last.first() == run.first(),
        _ => false,
    };
    turn.live && newest
}

/// The files one message attached.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentGroup {
    pub id: String,
    pub at: Option<i64>,
    /// Each with the key the dock selects it by.
    pub files: Vec<(String, Attached)>,
}

/// The files attached in this session, newest message first.
pub fn session_attachments(items: &[Item]) -> Vec<AttachmentGroup> {
    let users = items.iter().rev().filter_map(|i| match i {
        Item::User(u) if !u.files.is_empty() => Some(u),
        _ => None,
    });
    users
        .map(|u| AttachmentGroup {
            id: u.id.clone(),
            at: u.at,
            files: u
                .files
                .iter()
                .enumerate()
                .map(|(i, f)| (format!("{}:{i}", u.id), f.clone()))
                .collect(),
        })
        .collect()
}

/// The steps of a sampling slider. None is the first: the field is left out of
/// the request and the model server's value stands.
pub fn fraction_steps(max: f64) -> Vec<Option<f64>> {
    let steps = (0..)
        .take_while(|i| f64::from(*i) * 0.05 <= max + 1e-9)
        .map(|i| Some(f64::from(i * 5) / 100.0));
    std::iter::once(None).chain(steps).collect()
}

fn whole_steps(max: i64, by: usize) -> Vec<Option<f64>> {
    let steps = (0..=max).step_by(by).map(|v| Some(v as f64));
    std::iter::once(None).chain(steps).collect()
}

pub fn temperature_steps() -> Vec<Option<f64>> {
    fraction_steps(2.0)
}

pub fn top_p_steps() -> Vec<Option<f64>> {
    fraction_steps(1.0)
}

pub fn top_k_steps() -> Vec<Option<f64>> {
    whole_steps(200, 5)
}

pub fn repeat_penalty_steps() -> Vec<Option<f64>> {
    fraction_steps(2.0)
}

/// The step nearest a value, so a hand-edited number still lands on the bar.
pub fn step_index(steps: &[Option<f64>], value: Option<f64>) -> usize {
    let Some(value) = value else { return 0 };
    let far = |i: usize| (steps[i].unwrap_or(0.0) - value).abs();
    (2..steps.len()).fold(1, |best, i| if far(i) < far(best) { i } else { best })
}
