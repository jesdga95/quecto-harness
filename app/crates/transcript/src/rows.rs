//! The conversation as a column of rows: what each turn shows, in order, with
//! the space above it.

use std::collections::{HashMap, HashSet};

use gpui::SharedString;
use state::client::{TranscriptItem as Item, tools};
use state::turns::{Entry, Turn, turns};
use state::{derived, session::SessionData};

/// The gap between the direct children of the column.
const GAP: f32 = 5.25;
/// The gap inside an opened fold.
pub(crate) const INNER: f32 = 6.0;
/// The space above the first row and under the last.
pub const EDGE: f32 = 21.0;

/// What the reader has opened.
#[derive(Default)]
pub struct Opened {
    pub turns: HashSet<String>,
    /// A run the reader opened or closed; one not here follows its turn.
    pub runs: HashMap<String, bool>,
    pub text: HashSet<String>,
    /// Turns showing every step rather than runs.
    pub flat: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A transcript item as it is drawn on its own.
    Item { item: usize },
    /// A step of an opened run, set in under it.
    Step { item: usize, indent: bool },
    /// The line a turn's work folds under.
    Fold { turn: usize },
    /// A note or a steered message inside an opened fold.
    Said { item: usize },
    /// The row of a run of steps.
    Run { turn: usize, steps: Vec<usize> },
    /// Shows every step, or groups them again.
    More { turn: usize },
    /// The opened fold of a running turn, which scrolls inside itself.
    Live { turn: usize },
    /// The wait for the model before a turn has a fold.
    Wait,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub key: SharedString,
    pub kind: Kind,
    /// The space above, in CSS px.
    pub gap: f32,
}

#[derive(Default)]
pub struct Model {
    pub turns: Vec<Turn>,
    pub rows: Vec<Row>,
    /// The turn whose fold line shows the wait.
    pub wait_turn: Option<String>,
}

fn row(key: String, kind: Kind, gap: f32) -> Row {
    Row {
        key: key.into(),
        kind,
        gap,
    }
}

/// Whether an item draws anything where it stands.
pub fn drawn(item: &Item) -> bool {
    match item {
        // An open card is docked above the composer.
        Item::Permission(p) => p.outcome.is_some(),
        // Only an approved plan draws a line.
        Item::Mode(m) => m.kickoff,
        _ => true,
    }
}

pub fn is_plan_card(item: &Item) -> bool {
    matches!(item, Item::Tool(t)
        if t.name == tools::EXIT_PLAN_MODE && t.running && t.ask_id.is_some())
}

/// Whether a turn's fold holds anything but runs, so that steps are grouped.
fn grouped(turn: &Turn) -> bool {
    turn.entries.iter().any(|e| !matches!(e, Entry::Run(_)))
}

pub fn run_open(turn: &Turn, run: &[usize], items: &[Item], opened: &Opened) -> bool {
    run.first()
        .and_then(|&i| opened.runs.get(items[i].id()).copied())
        .unwrap_or_else(|| derived::run_starts_open(turn, run))
}

/// The rows of an opened fold.
pub fn fold_rows(n: usize, turn: &Turn, items: &[Item], opened: &Opened) -> Vec<Row> {
    let flat = opened.flat.contains(&turn.key) || !grouped(turn);
    let mut out = Vec::new();
    let item_row = |i: usize, indent: bool| {
        row(
            format!("i:{}", items[i].id()),
            Kind::Step { item: i, indent },
            INNER,
        )
    };
    for entry in &turn.entries {
        match entry {
            Entry::Note(i) | Entry::Steer(i) => out.push(row(
                format!("said:{}", items[*i].id()),
                Kind::Said { item: *i },
                INNER,
            )),
            Entry::Run(steps) if flat || steps.len() == 1 => {
                out.extend(
                    steps
                        .iter()
                        .filter(|&&i| drawn(&items[i]))
                        .map(|&i| item_row(i, false)),
                );
            }
            Entry::Run(steps) => {
                let Some(&first) = steps.first() else {
                    continue;
                };
                out.push(row(
                    format!("run:{}", items[first].id()),
                    Kind::Run {
                        turn: n,
                        steps: steps.clone(),
                    },
                    INNER,
                ));
                if run_open(turn, steps, items, opened) {
                    out.extend(
                        steps
                            .iter()
                            .filter(|&&i| drawn(&items[i]))
                            .map(|&i| item_row(i, true)),
                    );
                }
            }
        }
    }
    if grouped(turn)
        && turn
            .entries
            .iter()
            .any(|e| matches!(e, Entry::Run(r) if r.len() > 1))
    {
        out.push(row(
            format!("more:{}", turn.key),
            Kind::More { turn: n },
            INNER + 2.0,
        ));
    }
    out
}

pub fn build(session: &SessionData, opened: &Opened) -> Model {
    let items = &session.items;
    let turns = turns(items, session.status);
    let wait_turn = derived::wait_turn(&turns, session).map(str::to_owned);
    let mut rows: Vec<Row> = Vec::new();
    // Space the last child of the column left under itself.
    let mut under = 0.0;
    let mut push = |rows: &mut Vec<Row>, key: String, kind: Kind, extra: f32, after: f32| {
        let gap = if rows.is_empty() { EDGE } else { GAP + under };
        rows.push(row(key, kind, gap + extra));
        under = after;
    };
    for (n, turn) in turns.iter().enumerate() {
        if let Some(head) = turn.head
            && drawn(&items[head])
        {
            push(
                &mut rows,
                format!("i:{}", items[head].id()),
                Kind::Item { item: head },
                0.0,
                0.0,
            );
        }
        if !turn.fold.is_empty() {
            // The fold has a margin of 6 above and 2 below.
            push(
                &mut rows,
                format!("fold:{}", turn.key),
                Kind::Fold { turn: n },
                6.0,
                2.0,
            );
            if opened.turns.contains(&turn.key) {
                if turn.live {
                    rows.push(row(
                        format!("live:{}", turn.key),
                        Kind::Live { turn: n },
                        INNER,
                    ));
                } else {
                    rows.extend(fold_rows(n, turn, items, opened));
                }
            }
        }
        for &i in turn.rest.iter().filter(|&&i| drawn(&items[i])) {
            push(
                &mut rows,
                format!("i:{}", items[i].id()),
                Kind::Item { item: i },
                0.0,
                0.0,
            );
        }
    }
    if session.awaiting_model && wait_turn.is_none() {
        push(&mut rows, "wait".into(), Kind::Wait, 6.0, 2.0);
    }
    Model {
        turns,
        rows,
        wait_turn,
    }
}
