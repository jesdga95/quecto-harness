//! What the context section works out from the transcript: the figures under
//! "This session", the subagent windows and the two charts' series.

pub(crate) use state::client::js::round;
use state::client::{Child, RequestCost, TranscriptItem as Item, TurnCost};

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Sums {
    pub output: i64,
    pub input: i64,
    pub cached: Option<i64>,
    pub requests: i64,
    pub ms: i64,
    pub timed: bool,
    pub llm: i64,
    pub gen_ms: i64,
    pub tool: i64,
    pub first: i64,
    pub first_n: i64,
}

impl Sums {
    pub fn of(turns: &[&TurnCost]) -> Sums {
        let mut s = Sums::default();
        for c in turns {
            s.output += c.tokens;
            s.requests += c.requests;
            s.ms += c.ms;
            s.input += c.input.unwrap_or(0);
            if let Some(cached) = c.cached {
                *s.cached.get_or_insert(0) += cached;
            }
            if let Some(llm) = c.llm_ms {
                s.timed = true;
                s.llm += llm;
                s.gen_ms += c.gen_ms.unwrap_or(0);
                s.tool += c.tool_ms.unwrap_or(0);
            }
            if let Some(first) = c.first_ms
                && c.requests > 0
            {
                s.first += first;
                s.first_n += c.requests;
            }
        }
        s
    }

    /// The share of input read from the cache, where the server said.
    pub fn hit(&self) -> Option<i64> {
        let cached = self.cached?;
        (self.input > 0).then(|| round(cached as f64 / self.input as f64 * 100.0))
    }

    pub fn tps(&self) -> i64 {
        if self.gen_ms > 0 {
            round(self.output as f64 / (self.gen_ms as f64 / 1000.0))
        } else {
            0
        }
    }
}

/// Every finished turn, oldest first, with what it recorded.
pub(crate) fn costs(items: &[Item]) -> Vec<&TurnCost> {
    items
        .iter()
        .filter_map(|i| match i {
            Item::Assistant(a) => a.cost.as_ref(),
            _ => None,
        })
        .collect()
}

pub(crate) fn requests<'a>(turns: &[&'a TurnCost]) -> Vec<&'a RequestCost> {
    turns
        .iter()
        .flat_map(|c| c.per_request.iter().flatten())
        .collect()
}

/// One subagent window, or the rest of them together.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Window {
    pub label: String,
    pub n: i64,
}

/// The runs that hold a window, oldest first. Those past the third share one
/// part.
pub(crate) fn windows(runs: &[Child]) -> Vec<Window> {
    let measured: Vec<&Child> = runs
        .iter()
        .rev()
        .filter(|r| r.fill.unwrap_or(0) > 0)
        .collect();
    let mut named: Vec<Window> = measured
        .iter()
        .take(3)
        .map(|r| Window {
            label: [r.title.as_str(), r.agent.as_str()]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or("Subagent")
                .to_owned(),
            n: r.fill.unwrap_or(0),
        })
        .collect();
    let rest = measured.get(3..).unwrap_or_default();
    if !rest.is_empty() {
        named.push(Window {
            label: format!("{} more", rest.len()),
            n: rest.iter().map(|r| r.fill.unwrap_or(0)).sum(),
        });
    }
    named
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Point {
    pub turn: i64,
    /// The request's number within its turn. Zero on a compaction's fall.
    pub req: i64,
    pub v: i64,
    /// The context before a compaction, on the point it fell to.
    pub before: Option<i64>,
    pub slot: i64,
}

impl Point {
    /// The top of a compaction's fall is a vertex, not a reading.
    pub fn readable(&self) -> bool {
        self.req != 0 || self.before.is_some()
    }
}

/// The context after every request, turn by turn. A compaction is a fall at the
/// request before it, or where its turn lists it among its requests, and one in
/// the turn still running waits for that turn.
pub(crate) fn growth(items: &[Item], running: bool) -> Vec<Point> {
    fn fall(points: &mut Vec<Point>, turn: i64, slot: i64, before: i64, after: i64) {
        if slot < 0 {
            return;
        }
        if points.last().map(|p| p.v) != Some(before) {
            points.push(Point {
                turn,
                req: 0,
                v: before,
                before: None,
                slot,
            });
        }
        points.push(Point {
            turn,
            req: 0,
            v: after,
            before: Some(before),
            slot,
        });
    }
    let named: Vec<i64> = requests(&costs(items))
        .iter()
        .filter_map(|r| r.compacted.as_ref()?.seq)
        .collect();
    // The running turn began at the last message that was not steered into it.
    let start = items
        .iter()
        .rposition(|i| matches!(i, Item::User(u) if !u.steer));
    let open = match start {
        Some(start) if running => start,
        _ => items.len(),
    };
    let mut points = Vec::new();
    let (mut turn, mut slot) = (0, -1);
    for (i, item) in items.iter().enumerate() {
        match item {
            Item::Compaction(c) if i < open && !named.contains(&c.seq.unwrap_or(-1)) => {
                fall(&mut points, turn, slot, c.before, c.after);
            }
            Item::Assistant(a) => {
                let Some(c) = &a.cost else { continue };
                turn += 1;
                let mut req = 0;
                for r in c.per_request.iter().flatten() {
                    if let Some(k) = &r.compacted {
                        fall(&mut points, turn, slot, k.before, k.after);
                    } else if let Some(v) = r.window {
                        req += 1;
                        slot += 1;
                        points.push(Point {
                            turn,
                            req,
                            v,
                            before: None,
                            slot,
                        });
                    }
                }
                if req == 0
                    && let Some(v) = c.window
                {
                    slot += 1;
                    points.push(Point {
                        turn,
                        req: 1,
                        v,
                        before: None,
                        slot,
                    });
                }
            }
            _ => {}
        }
    }
    points
}

/// Rounds up to a 1, 2, 2.5, 5 or 10 of a power of ten, for a clean axis.
pub(crate) fn nice_ceil(v: f64) -> f64 {
    let mag = 10f64.powf(v.max(1.0).log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|m| m * mag)
        .find(|m| *m >= v)
        .unwrap_or(10.0 * mag)
}

/// The points worth drawing of a line whose `x` never falls: of those in one
/// bucket of width `bucket`, the first, lowest, highest and last, in order.
pub(crate) fn thin(points: &[(f32, f32)], bucket: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for run in points.chunk_by(|a, b| (a.0 / bucket).floor() == (b.0 / bucket).floor()) {
        let (mut low, mut high) = (0, 0);
        for (i, p) in run.iter().enumerate() {
            if p.1 < run[low].1 {
                low = i;
            }
            if p.1 > run[high].1 {
                high = i;
            }
        }
        let mut keep = [0, low, high, run.len() - 1];
        keep.sort_unstable();
        let mut last = None;
        for i in keep {
            if last != Some(i) {
                out.push(run[i]);
                last = Some(i);
            }
        }
    }
    out
}

/// The points of a line through a series in a 100 by 28 box.
pub(crate) fn spark(values: &[f64]) -> Vec<(f32, f32)> {
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = if hi > lo { hi - lo } else { 1.0 };
    let points: Vec<(f32, f32)> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = i as f64 * 100.0 / (values.len() - 1) as f64;
            (x as f32, (26.0 - (v - lo) / span * 24.0) as f32)
        })
        .collect();
    // Finer than a device pixel of the card that shows it.
    thin(&points, 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use state::client::{AssistantItem, Compacted, CompactionItem, UserItem};

    fn reply(cost: TurnCost) -> Item {
        Item::Assistant(AssistantItem {
            cost: Some(cost),
            ..Default::default()
        })
    }

    fn request(window: i64) -> RequestCost {
        RequestCost {
            window: Some(window),
            ..Default::default()
        }
    }

    fn fell(before: i64, after: i64, seq: Option<i64>) -> Item {
        Item::Compaction(CompactionItem {
            before,
            after,
            seq,
            ..Default::default()
        })
    }

    #[test]
    fn a_compaction_falls_at_the_request_before_it() {
        let items = vec![
            reply(TurnCost {
                per_request: Some(vec![request(100), request(200)]),
                ..Default::default()
            }),
            fell(250, 50, None),
            reply(TurnCost {
                window: Some(80),
                ..Default::default()
            }),
        ];
        let got: Vec<_> = growth(&items, false)
            .iter()
            .map(|p| (p.slot, p.req, p.v, p.before))
            .collect();
        let want = [
            (0, 1, 100, None),
            (1, 2, 200, None),
            (1, 0, 250, None),
            (1, 0, 50, Some(250)),
            (2, 1, 80, None),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn a_compaction_in_the_running_turn_waits_for_it() {
        let items = vec![
            reply(TurnCost {
                window: Some(100),
                ..Default::default()
            }),
            Item::User(UserItem::default()),
            fell(120, 40, None),
        ];
        assert_eq!(growth(&items, true).len(), 1);
        assert_eq!(growth(&items, false).len(), 3);
    }

    #[test]
    fn a_named_compaction_is_drawn_once() {
        let named = Compacted {
            before: 90,
            after: 30,
            seq: Some(7),
        };
        let items = vec![
            fell(90, 30, Some(7)),
            reply(TurnCost {
                per_request: Some(vec![
                    request(90),
                    RequestCost {
                        compacted: Some(named),
                        ..Default::default()
                    },
                    request(35),
                ]),
                ..Default::default()
            }),
        ];
        let values: Vec<_> = growth(&items, false).iter().map(|p| p.v).collect();
        assert_eq!(values, [90, 30, 35]);
    }

    #[test]
    fn a_thinned_line_keeps_its_peaks_and_drops() {
        let few = [(0.0, 5.0), (2.0, 1.0), (4.0, 9.0)];
        assert_eq!(thin(&few, 1.0), few);
        // A column holding a climb, a compaction's fall and the next climb.
        let many = [
            (0.1, 50.0),
            (0.2, 40.0),
            (0.3, 10.0),
            (0.4, 90.0),
            (0.5, 80.0),
            (0.6, 70.0),
            (1.5, 60.0),
        ];
        let want = [
            (0.1, 50.0),
            (0.3, 10.0),
            (0.4, 90.0),
            (0.6, 70.0),
            (1.5, 60.0),
        ];
        assert_eq!(thin(&many, 1.0), want);
    }

    #[test]
    fn the_axis_is_rounded_up() {
        assert_eq!(nice_ceil(7400.0), 10_000.0);
        assert_eq!(nice_ceil(2100.0), 2500.0);
        assert_eq!(nice_ceil(0.0), 1.0);
    }
}
