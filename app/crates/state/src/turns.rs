//! The transcript grouped into turns, and what of each folds away.

use crate::question::asked;
use crate::steps::step_name;
use client::tools;
use client::{TranscriptItem as Item, TurnStatus};

/// A row inside an opened fold. A run is consecutive steps, by item index.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Note(usize),
    Steer(usize),
    Run(Vec<usize>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// The id of the turn's first item.
    pub key: String,
    /// The message, divider or compaction that opened it.
    pub head: Option<usize>,
    pub body: Vec<usize>,
    pub fold: Vec<usize>,
    pub entries: Vec<Entry>,
    /// Drawn below the fold.
    pub rest: Vec<usize>,
    pub live: bool,
}

/// A card or question waiting on a person.
pub fn pending(item: &Item) -> bool {
    match item {
        Item::Permission(p) => p.outcome.is_none(),
        Item::Tool(t) => {
            t.running
                && ((t.name == tools::ASK_USER_QUESTION && asked(&t.args).len() > 1)
                    || t.ask_id.is_some())
        }
        _ => false,
    }
}

fn is_process(item: &Item) -> bool {
    matches!(
        item,
        Item::Tool(_) | Item::Reasoning(_) | Item::Permission(_) | Item::Proc(_) | Item::Report(_)
    )
}

fn entries(items: &[Item], fold: &[usize]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for &i in fold {
        match &items[i] {
            Item::Assistant(a) => {
                if !client::js::trim(&a.text).is_empty() {
                    out.push(Entry::Note(i));
                }
            }
            Item::User(_) => out.push(Entry::Steer(i)),
            _ => match out.last_mut() {
                Some(Entry::Run(run)) => run.push(i),
                _ => out.push(Entry::Run(vec![i])),
            },
        }
    }
    out
}

pub fn turns(items: &[Item], status: TurnStatus) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let starts = matches!(item, Item::User(u) if !u.steer)
            || matches!(item, Item::Mode(_) | Item::Compaction(_));
        if starts || out.is_empty() {
            out.push(Turn {
                key: item.id().to_owned(),
                head: starts.then_some(i),
                body: Vec::new(),
                fold: Vec::new(),
                entries: Vec::new(),
                rest: Vec::new(),
                live: false,
            });
            if starts {
                continue;
            }
        }
        if let Some(turn) = out.last_mut() {
            turn.body.push(i);
        }
    }
    let kickoff_next: Vec<bool> = (0..out.len())
        .map(|n| {
            out.get(n + 1)
                .and_then(|t| t.head)
                .is_some_and(|h| matches!(&items[h], Item::Mode(m) if m.kickoff))
        })
        .collect();
    let count = out.len();
    for (n, turn) in out.iter_mut().enumerate() {
        let body = &turn.body;
        turn.live = (n + 1 == count && status != TurnStatus::Idle)
            || body.iter().any(|&i| pending(&items[i]));
        let last_process = body
            .iter()
            .rposition(|&i| is_process(&items[i]) && !pending(&items[i]));
        let mut cut = last_process.map_or(0, |p| p + 1);
        if !turn.live {
            let answer = body
                .iter()
                .rposition(|&i| matches!(items[i], Item::Assistant(_)));
            if answer > last_process {
                cut = answer.unwrap_or(cut);
            }
            if let Some(p) = last_process
                && answer < last_process
                && matches!(items[body[p]], Item::Proc(_) | Item::Report(_))
            {
                cut = p;
            }
            if kickoff_next[n] {
                cut = body.len();
            }
        }
        let (folded, after) = body.split_at(cut);
        turn.fold = folded
            .iter()
            .copied()
            .filter(|&i| !pending(&items[i]))
            .collect();
        turn.entries = entries(items, &turn.fold);
        turn.rest = folded
            .iter()
            .copied()
            .filter(|&i| pending(&items[i]))
            .chain(after.iter().copied())
            .collect();
    }
    out
}

fn counted(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub fn fold_label(items: &[Item], fold: &[usize]) -> String {
    let count = |test: fn(&Item) -> bool| fold.iter().filter(|&&i| test(&items[i])).count();
    let said = count(|i| matches!(i, Item::User(_)));
    let tail = if said > 0 {
        format!(" \u{b7} {}", counted(said, "message"))
    } else {
        String::new()
    };
    let tools = count(|i| matches!(i, Item::Tool(_)));
    if tools > 0 {
        return format!("Used {}{tail}", counted(tools, "tool"));
    }
    let thoughts = count(|i| matches!(i, Item::Reasoning(_)));
    if thoughts > 0 {
        return format!("{}{tail}", counted(thoughts, "thought"));
    }
    let steps = count(|i| !matches!(i, Item::Assistant(_) | Item::User(_)));
    if steps == 0 && said > 0 {
        return counted(said, "message");
    }
    format!("{}{tail}", counted(steps, "step"))
}

pub fn run_label(items: &[Item], run: &[usize]) -> String {
    let count = |test: fn(&Item) -> bool| run.iter().filter(|&&i| test(&items[i])).count();
    let mut parts = Vec::new();
    let tools = count(|i| matches!(i, Item::Tool(_)));
    if tools > 0 {
        parts.push(counted(tools, "tool"));
    }
    let thoughts = count(|i| matches!(i, Item::Reasoning(_)));
    if thoughts > 0 {
        parts.push(counted(thoughts, "thought"));
    }
    if parts.is_empty() {
        parts.push(format!("{} steps", run.len()));
    }
    parts.join(", ")
}

pub fn run_names(items: &[Item], run: &[usize]) -> String {
    let mut names: Vec<String> = Vec::new();
    for &i in run {
        let item = &items[i];
        if !matches!(item, Item::Reasoning(_)) {
            let name = step_name(item);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        "Think".into()
    } else {
        names.join(", ")
    }
}

/// Whether a note or message is long enough to open like a thought.
pub fn is_long(text: &str) -> bool {
    let t = client::js::trim(text);
    t.contains('\n') || t.encode_utf16().count() > 160
}
