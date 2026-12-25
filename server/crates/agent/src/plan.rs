//! Plan mode: the draft the model writes, the card that approves it and the
//! turn that carries it out.

use crate::ask::said;
use crate::error as err;
use crate::session::{Session, meta};
use crate::todos::{MAX_TODOS, seed_todos};
use crate::{Engine, Error, Event};
use config::{Effort, WorkMode};
use serde_json::{Value, json};
use store::{Assignment, Entry, Plan};
use tokio_util::sync::CancellationToken;

tools::args! {
    pub struct AssignmentArg("store.Assignment") {
        pub agent: i64 => "agent",
        pub label: String => "label",
        pub goal: String => "goal",
    }
    /// A write_plan call. A section left out keeps what the draft holds.
    pub struct DraftPatch("agent.draftPatch") {
        pub title: Option<String> => "title",
        pub goal: Option<String> => "goal",
        pub code: Option<Vec<String>> => "code",
        pub tests: Option<Vec<String>> => "tests",
        pub validation: Option<Vec<String>> => "validation",
        pub migration: Option<String> => "migration",
        pub risks: Option<Vec<String>> => "risks",
        pub steps: Option<Vec<String>> => "steps",
        pub execution: Option<Vec<AssignmentArg>> => "execution",
        pub open: Option<Vec<String>> => "open",
        pub preview: Option<String> => "preview",
    }
}

fn trim_all(list: &[String]) -> Option<Vec<String>> {
    let kept: Vec<String> = list
        .iter()
        .map(|v| gostd::trim(v))
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect();
    (!kept.is_empty()).then_some(kept)
}

impl DraftPatch {
    /// Writes the sections sent over the draft and reports which they were.
    fn merge(self, execution: Option<Vec<Assignment>>, d: &mut Plan) -> Vec<&'static str> {
        let mut wrote = Vec::new();
        macro_rules! put {
            ($name:ident, $value:expr) => {
                if let Some(v) = self.$name {
                    d.$name = $value(v);
                    wrote.push(stringify!($name));
                }
            };
        }
        let text = |v: String| gostd::trim(&v).to_owned();
        let list = |v: Vec<String>| trim_all(&v);
        put!(title, text);
        put!(goal, text);
        put!(code, list);
        put!(tests, list);
        put!(validation, list);
        put!(migration, text);
        put!(risks, list);
        put!(steps, list);
        if let Some(execution) = execution {
            d.execution = Some(execution);
            wrote.push("execution");
        }
        put!(open, list);
        put!(preview, text);
        wrote
    }
}

/// The required sections a draft has left empty.
pub(crate) fn missing(d: &Plan) -> Vec<&'static str> {
    fn empty<T>(l: &Option<Vec<T>>) -> bool {
        l.as_ref().is_none_or(Vec::is_empty)
    }
    let checks = [
        ("title", d.title.is_empty()),
        ("goal", d.goal.is_empty()),
        ("code", empty(&d.code)),
        ("tests", empty(&d.tests)),
        ("validation", empty(&d.validation)),
        ("migration", d.migration.is_empty()),
        ("risks", empty(&d.risks)),
        ("steps", empty(&d.steps)),
        ("execution", empty(&d.execution)),
    ];
    let left = checks.into_iter().filter(|c| c.1);
    left.map(|c| c.0).collect()
}

pub(crate) fn render_plan(p: &Plan) -> String {
    let list = |l: &Option<Vec<String>>| l.clone().unwrap_or_default();
    let execution = p.execution.as_deref().unwrap_or_default();
    let lines = execution
        .iter()
        .map(|a| format!("agent {}, {}: {}", a.agent, a.label, a.goal));
    prompts::plan(&prompts::PlanVars {
        title: p.title.clone(),
        goal: p.goal.clone(),
        code: list(&p.code),
        tests: list(&p.tests),
        validation: list(&p.validation),
        migration: p.migration.clone(),
        risks: list(&p.risks),
        steps: list(&p.steps),
        execution: lines.collect(),
        open: list(&p.open),
        preview: p.preview.clone(),
    })
}

/// Checks the assignments against the agents that can work at once, and
/// returns them cleaned and in order. Agent 0 is the one that planned.
pub(crate) fn check_execution(
    list: &[AssignmentArg],
    slots: i64,
) -> Result<Vec<Assignment>, String> {
    let mut out: Vec<Assignment> = Vec::with_capacity(list.len());
    for a in list {
        let n = a.agent;
        if n < 0 || n >= slots {
            let hint = if slots == 1 {
                "no other agent is available, so all the work is agent 0's"
            } else {
                "agent 0 is you"
            };
            return Err(format!(
                "write_plan: agent {n} is outside 0 to {}: {hint}",
                slots - 1
            ));
        }
        if out.iter().any(|o| o.agent == n) {
            return Err(format!(
                "write_plan: agent {n} has two entries: put all its work in one"
            ));
        }
        let goal = gostd::trim(&a.goal).to_owned();
        if goal.is_empty() {
            return Err(format!("write_plan: agent {n} needs a goal"));
        }
        let label = gostd::trim(&a.label).to_owned();
        if label.is_empty() {
            return Err(format!(
                "write_plan: agent {n} needs a label of two to four words"
            ));
        }
        out.push(Assignment {
            agent: n,
            label,
            goal,
        });
    }
    out.sort_by_key(|a| a.agent);
    Ok(out)
}

impl Engine {
    /// Sets the mode the next turn runs in. A mode the person picks starts new
    /// work, so the plan approved for the last piece of it is dropped.
    pub(crate) fn change_mode(&self, id: &str, mode: WorkMode) -> Result<(), Error> {
        if !config::valid_work_mode(mode.as_str()) {
            return Err(err::bad_mode());
        }
        let s = self.session(id)?;
        {
            let mut inner = s.lock();
            let d = &mut inner.doc;
            if mode == WorkMode::Plan && !tools::in_set(&d.toolset, &d.tools, "write_plan") {
                return Err(err::invalid(format!(
                    "Plan mode is not available: the toolset is {}, which does not offer the plan tools",
                    d.toolset.as_str()
                )));
            }
            if d.mode == mode {
                return Ok(());
            }
            d.mode = mode.clone();
            d.plan = None;
            d.draft = None;
        }
        self.save(&s);
        self.publish(&s.id, Event::new("mode").field("mode", mode.as_str()));
        Ok(())
    }

    /// Sets the thinking level the next turns use. Empty is the agent's own.
    pub(crate) fn change_effort(&self, id: &str, effort: Effort) -> Result<(), Error> {
        if !effort.as_str().is_empty() && !llm::valid_effort(effort.as_str()) {
            return Err(err::invalid(format!(
                "The effort is not {}. Leave it empty to use the agent's own",
                config::EFFORT_NAMES
            )));
        }
        let s = self.session(id)?;
        let changed = {
            let mut inner = s.lock();
            let changed = inner.doc.effort != effort;
            inner.doc.effort = effort;
            changed
        };
        if changed {
            self.save(&s);
        }
        Ok(())
    }

    /// Merges sections into the draft and publishes it.
    pub(crate) fn write_plan(&self, s: &Session, raw: &str) -> Result<tools::Outcome, String> {
        let patch: DraftPatch = tools::args::decode("write_plan", raw)?;
        let steps = patch.steps.as_deref().and_then(trim_all);
        let count = steps.map_or(0, |s| s.len());
        if count > MAX_TODOS {
            return Err(format!(
                "write_plan: {count} steps, keep the plan under {MAX_TODOS}"
            ));
        }
        let execution = match &patch.execution {
            Some(list) => Some(check_execution(list, self.plan_slots(s))?),
            None => None,
        };
        let (wrote, draft) = {
            let mut inner = s.lock();
            let draft = inner.doc.draft.get_or_insert_default();
            let wrote = patch.merge(execution, draft);
            (wrote, draft.clone())
        };
        self.publish(&s.id, Event::new("plan_draft").field("plan", &draft));
        if wrote.is_empty() {
            return Err("write_plan: no section was sent".into());
        }
        let out = prompts::plan_written(&wrote.join(", "), &missing(&draft).join(", "));
        Ok(said(&out))
    }

    /// Puts the draft to the person and blocks until it is answered. An
    /// approval is held until the reply's other calls are answered.
    pub(crate) fn submit_plan(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        call: &llm::ToolCall,
    ) -> Result<tools::Outcome, String> {
        let draft = s.lock().doc.draft.clone();
        let Some(plan) = draft else {
            return Err(
                "exit_plan_mode: there is no draft: write the plan with write_plan first".into(),
            );
        };
        let left = missing(&plan);
        if !left.is_empty() {
            return Err(format!(
                "exit_plan_mode: the plan has no {}: write them with write_plan",
                left.join(", ")
            ));
        }
        let (question, draw) = self.plan_question(s, &call.id, &plan.title);
        let Some(answer) = self.wait_on(cancel, s, question, draw) else {
            return Ok(said(prompts::no_answer()));
        };
        let approved = answer.options.first() == Some(&0);
        let mut out = if approved {
            s.lock().approved = Some(plan);
            said(&prompts::plan_verdict(true, ""))
        } else {
            said(&prompts::plan_verdict(false, gostd::trim(&answer.text)))
        };
        out.meta = Some(meta([("approved", Value::Bool(approved))]));
        Ok(out)
    }

    /// Moves the session into execute mode on the plan approved this turn, and
    /// appends the message that starts the work. True when it did.
    pub(crate) fn take_approval(&self, s: &Session) -> bool {
        let (todos, seq, title) = {
            let mut inner = s.lock();
            let Some(plan) = inner.approved.take() else {
                return false;
            };
            inner.doc.mode = WorkMode::Execute;
            inner.doc.todos = seed_todos(&plan);
            let title = plan.title.clone();
            let execution = plan.execution.as_deref().unwrap_or_default();
            let workers = execution.iter().any(|a| a.agent > 0);
            let content = prompts::plan_approved(&title, &render_plan(&plan), workers);
            inner.doc.plan = Some(plan);
            let at = inner.append(Entry {
                kind: "user".into(),
                role: "user".into(),
                content,
                in_context: true,
                visible: true,
                meta: meta([
                    ("mode", json!(WorkMode::Execute.as_str())),
                    ("kickoff", Value::Bool(true)),
                ]),
                ..Entry::default()
            });
            (inner.doc.todos.clone(), inner.doc.entries[at].seq, title)
        };
        self.save(s);
        self.publish_todos(&s.id, &todos);
        let mode = Event::new("mode")
            .field("mode", WorkMode::Execute.as_str())
            .field("kickoff", &true)
            .field("seq", &seq)
            .field("title", &title);
        self.publish(&s.id, mode);
        true
    }

    /// Answers a call to a tool this turn neither sent nor lets run. The
    /// history can hold calls from an earlier mode or toolset.
    pub(crate) fn unavailable(
        &self,
        s: &Session,
        call: &llm::ToolCall,
        offer: &tools::Offer,
    ) -> Entry {
        let name = call.function.name.as_str();
        let content = if !offer.in_mode(name) {
            prompts::tool_not_in_mode(name, offer.mode.as_str())
        } else if !offer.in_set(name) {
            prompts::tool_not_in_toolset(name, offer.set.as_str())
        } else {
            prompts::tool_not_offered(name)
        };
        self.answer_call(s, call, content)
    }
}
