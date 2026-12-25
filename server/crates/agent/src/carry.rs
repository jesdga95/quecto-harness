//! Sends a turn that ended short of its approved plan back to the next step.

use crate::Engine;
use crate::session::{Inner, Meta, Session, flag, is_notice};
use crate::todos::{next_todo, tally_todos};
use config::WorkMode;
use serde_json::Value;
use store::Entry;

/// A turn is sent back at most this many times, and stops being sent back once
/// this many rounds in a row completed no step.
const MAX_CARRY_ROUNDS: usize = 20;
const MAX_STALLED: usize = 2;

/// One turn's record of sending the model back to its plan.
#[derive(Debug, Default)]
pub(crate) struct Carry {
    rounds: usize,
    stalled: usize,
    done: Option<usize>,
}

impl Engine {
    /// A reply cut off at the token limit, a subagent, a session with no plan
    /// and a turn answering a later request are left to end. So is a turn
    /// whose subagents still run, since each answer starts a turn of its own.
    pub(crate) fn carry_on(
        &self,
        s: &Session,
        res: &llm::Reply,
        mode: &WorkMode,
        c: &mut Carry,
    ) -> bool {
        if *mode != WorkMode::Execute
            || llm::cut_off(&res.finish_reason)
            || self.children_running(&s.id)
        {
            return false;
        }
        let note = {
            let mut inner = s.lock();
            let d = &inner.doc;
            if !s.parent.is_empty() || d.plan.is_none() || d.todos.is_empty() || !inner.on_kickoff()
            {
                return false;
            }
            let (done, _) = tally_todos(&d.todos);
            let total = d.todos.len();
            if done == total {
                return false;
            }
            let next = next_todo(&d.todos).to_owned();
            if c.done.is_none_or(|last| done > last) {
                c.stalled = 0;
            } else {
                c.stalled += 1;
            }
            c.done = Some(done);
            if c.stalled >= MAX_STALLED || c.rounds >= MAX_CARRY_ROUNDS {
                return false;
            }
            c.rounds += 1;
            let left = total - done;
            inner.append(Entry {
                kind: "user".into(),
                role: "user".into(),
                content: prompts::plan_continue(left, total, &next),
                in_context: true,
                meta: Meta::from([
                    ("mode".into(), Value::from(WorkMode::Execute.as_str())),
                    ("continue".into(), Value::Bool(true)),
                ]),
                ..Entry::default()
            });
            let note = format!("The plan has {left} of {total} steps left: carrying on");
            inner.append(crate::brief::status(note.clone()));
            note
        };
        self.save(s);
        self.publish_status(&s.id, &note);
        true
    }
}

impl Inner {
    /// Whether the request the turn answers is the one an approved plan
    /// started. A notice of a finished process or subagent is not a request.
    fn on_kickoff(&self) -> bool {
        let entries = self.doc.entries.iter().rev();
        entries
            .filter(|e| e.kind == "user" && !flag(e, "continue") && !is_notice(e))
            .map(|e| flag(e, "kickoff"))
            .next()
            .unwrap_or(false)
    }
}
