//! Folds stream events into a transcript.

use crate::model::*;
use crate::{HarnessEvent as E, TranscriptItem as Item, clock};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// An id for a live row. Ids built from stored entries have no dash, which keeps
/// the two apart.
pub fn next_id(prefix: &str) -> String {
    format!("{prefix}-{}", SEQ.fetch_add(1, Ordering::Relaxed) + 1)
}

/// Starts the ids again, so a capture draws the same ones every run.
pub fn reset_ids() {
    SEQ.store(0, Ordering::Relaxed);
}

/// Ids from the model or the server can repeat, so a collision is renamed.
fn fresh_id(items: &[Item], id: String) -> String {
    let taken = |id: &str| items.iter().any(|i| i.id() == id);
    if !taken(&id) {
        return id;
    }
    let mut n = 2;
    while taken(&format!("{id}#{n}")) {
        n += 1;
    }
    format!("{id}#{n}")
}

/// Keeps every id in a list unique.
pub fn unique_ids(items: &mut [Item]) {
    let mut seen = std::collections::HashSet::new();
    for (i, item) in items.iter_mut().enumerate() {
        let mut id = if item.id().is_empty() {
            format!("i{i}")
        } else {
            item.id().to_owned()
        };
        if seen.contains(&id) {
            let mut n = 2;
            while seen.contains(&format!("{id}#{n}")) {
                n += 1;
            }
            id = format!("{id}#{n}");
        }
        seen.insert(id.clone());
        *item.id_mut() = id;
    }
}

/// Four UTF-16 code units to a token, rounded up.
pub fn thought_tokens(text: &str) -> i64 {
    (text.encode_utf16().count() as i64 + 3)
        .div_euclid(4)
        .max(1)
}

/// True for `id` and for the names a collision gave it.
fn is_or_renamed(have: &str, id: &str) -> bool {
    have == id
        || have
            .strip_prefix(id)
            .is_some_and(|rest| rest.starts_with('#'))
}

fn last_tool<'a>(items: &'a mut [Item], id: &str) -> Option<(usize, &'a mut ToolItem)> {
    items
        .iter_mut()
        .enumerate()
        .rev()
        .find_map(|(at, i)| match i {
            Item::Tool(t) if is_or_renamed(&t.id, id) => Some((at, t)),
            _ => None,
        })
}

fn or_new(id: &str, prefix: &str) -> String {
    if id.is_empty() {
        next_id(prefix)
    } else {
        id.to_owned()
    }
}

/// Whether the turn under way was stopped, as its last row says.
pub fn stopped(items: &[Item]) -> bool {
    matches!(items.last(), Some(Item::Status(s)) if s.text == "Stopped")
}

/// Applies one event to the rows. Returns the positions of the rows already
/// there that changed; new rows are the ones past the old length.
pub fn apply_event(items: &mut Vec<Item>, event: &E) -> Vec<usize> {
    let mut changed = Vec::new();
    let len = items.len();
    // Anything landing under streamed text ends the block above it.
    if matches!(
        event,
        E::StatusEntry { .. }
            | E::Reasoning { .. }
            | E::ToolCall { .. }
            | E::Permission { .. }
            | E::Compacted { .. }
            | E::Error { .. }
    ) && let Some(Item::Assistant(last)) = items.last_mut()
        && last.streaming
    {
        last.streaming = false;
        changed.push(len - 1);
    }
    match event {
        E::Delta { text } => match items.last_mut() {
            Some(Item::Assistant(last)) if last.streaming => {
                last.text.push_str(text);
                changed.push(len - 1);
            }
            _ => items.push(Item::Assistant(AssistantItem {
                id: next_id("a"),
                text: text.clone(),
                streaming: true,
                at: Some(clock::now_ms()),
                cost: None,
            })),
        },
        E::StatusEntry { text } => items.push(Item::Status(StatusItem {
            id: next_id("s"),
            text: text.clone(),
        })),
        E::Reasoning { text } => match items.last_mut() {
            Some(Item::Reasoning(last)) => {
                last.text.push_str(text);
                last.tokens = thought_tokens(&last.text);
                changed.push(len - 1);
            }
            _ => items.push(Item::Reasoning(ReasoningItem {
                id: next_id("r"),
                text: text.clone(),
                tokens: thought_tokens(text),
                open: false,
            })),
        },
        E::ToolCall { id, name, args } => {
            let id = fresh_id(items, or_new(id, "tool"));
            items.push(Item::Tool(ToolItem {
                id,
                name: name.clone(),
                args: args.clone(),
                running: true,
                ..Default::default()
            }));
        }
        E::Child {
            session,
            status,
            call_id,
            agent,
            ..
        } => {
            let row = items
                .iter_mut()
                .enumerate()
                .rev()
                .find_map(|(at, i)| match i {
                    Item::Tool(t)
                        if t.child.as_ref().is_some_and(|c| c.session == *session)
                            || call_id.as_deref().is_some_and(|c| is_or_renamed(&t.id, c)) =>
                    {
                        Some((at, t))
                    }
                    _ => None,
                });
            if let Some((at, row)) = row {
                changed.push(at);
                let agent = agent
                    .clone()
                    .filter(|a| !a.is_empty())
                    .or_else(|| row.child.as_ref().map(|c| c.agent.clone()))
                    .unwrap_or_default();
                row.child = Some(ChildRef {
                    session: session.clone(),
                    agent,
                    status: *status,
                });
            }
        }
        E::ToolArgs {
            id,
            name,
            args,
            partial,
        } => {
            if let Some((at, t)) = last_tool(items, id) {
                changed.push(at);
                t.args = args.clone();
                t.name = name.clone();
                t.writing = Some(*partial);
            }
        }
        E::ToolStart { id, timeout_s, .. } => {
            if let Some((at, t)) = last_tool(items, id) {
                changed.push(at);
                t.started_at = Some(clock::now_ms());
                t.timeout_s = *timeout_s;
            }
        }
        E::ToolOutput {
            id,
            output,
            exit_code,
            truncated,
            meta,
        } => {
            if let Some((at, t)) = last_tool(items, id) {
                changed.push(at);
                t.output = output.clone();
                t.exit_code = *exit_code;
                t.truncated = *truncated;
                t.running = false;
                if let Some(started) = t.started_at {
                    t.ran_ms = Some(clock::now_ms() - started);
                }
                if meta.is_some() {
                    t.meta = meta.clone();
                }
            }
        }
        E::Question { id, ask, index } => {
            if let Some((at, t)) = last_tool(items, id) {
                changed.push(at);
                t.ask_id = Some(ask.clone());
                t.ask_index = Some(*index);
            }
        }
        E::Permission {
            id,
            tool,
            command,
            prefix,
            description,
            agent,
        } => {
            let id = fresh_id(items, or_new(id, "perm"));
            items.push(Item::Permission(PermissionItem {
                id,
                tool: tool.clone(),
                command: command.clone(),
                prefix: prefix.clone(),
                description: description.clone(),
                outcome: None,
                agent: agent.clone(),
            }));
        }
        E::PermissionDone { id, outcome } => {
            let card = items
                .iter_mut()
                .enumerate()
                .rev()
                .find_map(|(at, i)| match i {
                    Item::Permission(p) if is_or_renamed(&p.id, id) => Some((at, p)),
                    _ => None,
                });
            if let Some((at, card)) = card {
                changed.push(at);
                card.outcome = Some(outcome.clone());
            }
        }
        E::Compacted {
            before,
            after,
            summary,
            seq,
        } => items.push(Item::Compaction(CompactionItem {
            id: next_id("c"),
            before: *before,
            after: *after,
            summary: summary.clone(),
            seq: *seq,
        })),
        E::Error { message } => items.push(Item::Error(ErrorItem {
            id: next_id("e"),
            message: message.clone(),
        })),
        E::Done { cost } => {
            if let Some(Item::Assistant(last)) = items.last_mut() {
                changed.push(len - 1);
                last.streaming = false;
                last.at = Some(clock::now_ms());
                if cost.is_some() {
                    last.cost = cost.clone();
                }
            } else if cost.is_some() && !stopped(items) {
                // A turn that ended with no text still ended, and says so.
                items.push(Item::Assistant(AssistantItem {
                    id: next_id("a"),
                    text: String::new(),
                    streaming: false,
                    cost: cost.clone(),
                    at: Some(clock::now_ms()),
                }));
            }
        }
        _ => {}
    }
    changed.dedup();
    changed
}

/// What a card says once it has been answered.
pub fn outcome_label(decision: &PermissionDecision) -> String {
    match decision {
        PermissionDecision::Once => "Allowed once".into(),
        PermissionDecision::Always { prefix } => format!("Always allowed: {prefix}"),
        PermissionDecision::Deny { reason } if reason.is_empty() => "Denied".into(),
        PermissionDecision::Deny { reason } => format!("Denied: {reason}"),
    }
}

/// Adds a typed message. seq stays 0 until the harness answers for it.
pub fn push_user(
    items: &mut Vec<Item>,
    text: String,
    files: Vec<Attached>,
    seq: i64,
    from: String,
    steer: bool,
) {
    items.push(Item::User(UserItem {
        id: next_id("u"),
        seq,
        text,
        files,
        edited: false,
        from,
        at: Some(clock::now_ms()),
        steer,
    }));
}

/// Adds the rows of a notice, unless its entry is already drawn.
pub fn push_notices(
    items: &mut Vec<Item>,
    procs: &[ProcNotice],
    reports: &[ReportNotice],
    seq: i64,
) {
    if items.iter().any(|i| match i {
        Item::Proc(p) => p.seq == seq,
        Item::Report(r) => r.seq == seq,
        _ => false,
    }) {
        return;
    }
    let at = Some(clock::now_ms());
    for p in procs {
        items.push(Item::Proc(ProcItem {
            id: next_id("p"),
            seq,
            proc: p.id.clone(),
            status: p.status.clone(),
            exit_code: p.exit_code,
            tail: p.tail.clone(),
            at,
        }));
    }
    for r in reports {
        items.push(Item::Report(ReportItem {
            id: next_id("r"),
            seq,
            session: r.session.clone(),
            agent: r.agent.clone(),
            title: r.title.clone(),
            text: r.text.clone(),
            at,
        }));
    }
}
