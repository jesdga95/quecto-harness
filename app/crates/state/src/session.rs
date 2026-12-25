//! The open conversation and its event reducer. The reducer is plain data in,
//! and what has to happen elsewhere comes out as effects.

use client::clock::now_ms;
use client::plan::Plan;
use client::protocol::{Effort, PermMode, ProcessStatus, Toolset, WorkMode};
use client::transcript::{apply_event, next_id, push_notices, push_user, stopped};
use client::{
    AssistantItem, Child, HarnessEvent as E, ModeItem, Process, Session, Steer, Todo, Transcript,
    TranscriptItem as Item, TurnCost, TurnStatus, Usage, tools,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    LoadGit,
    LoadSessions,
    /// `settled` reads past the caches, as a load has just finished.
    RefreshModels {
        settled: bool,
    },
    /// A write may have drawn something new.
    Announce,
    /// Text arrived, which can only bring up a file the reader opened.
    AnnounceOpened,
    /// A turn started from idle.
    TurnStarted,
    PlanAppeared,
    /// A write or an edit finished on this path.
    Written(String),
    ConnectionLost(Option<String>),
    ConnectionBack,
    Proc(ProcEvent),
    Resynced,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProcEvent {
    Start(Process),
    Output {
        id: String,
        lines: Vec<String>,
        bytes: i64,
        truncated: bool,
    },
    End {
        id: String,
        status: ProcessStatus,
        exit_code: Option<i64>,
        bytes: i64,
        ended_at: i64,
    },
}

/// The transcript rows touched since the screens were last told, by item id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rows {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

impl Rows {
    pub fn add(&mut self, id: &str) {
        self.added.push(id.to_owned());
    }

    pub fn change(&mut self, id: &str) {
        let held = |ids: &[String]| ids.iter().rev().any(|i| i == id);
        if !held(&self.changed) && !held(&self.added) {
            self.changed.push(id.to_owned());
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.changed.retain(|i| i != id);
        let added = self.added.len();
        self.added.retain(|i| i != id);
        // A row added and dropped between two reports was never seen.
        if added == self.added.len() {
            self.removed.push(id.to_owned());
        }
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }
}

/// How full the context is. With no window known the ratio is zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextUse {
    pub fill: i64,
    pub limited: bool,
    pub ratio: f64,
    pub percent: i64,
    pub measured: bool,
}

pub struct SessionData {
    /// Empty while no session is open.
    pub id: String,
    /// The session last fetched, the only record of a subagent run.
    pub opened: Option<Session>,
    pub items: Vec<Item>,
    pub steers: Vec<Steer>,
    /// The queued message being reworded in the composer, and its text so
    /// far. Both outlast opening another session.
    pub editing: String,
    pub edit_text: String,
    /// Rows touched and not yet reported.
    pub rows: Rows,
    /// The first row of the newest reply, which a stopped turn's cost goes by.
    pub reply_from: Option<String>,
    pub todos: Vec<Todo>,
    pub work_mode: WorkMode,
    pub toolset: Option<Toolset>,
    pub tools: Vec<String>,
    /// Set on a conversation a routine started.
    pub routine_mode: Option<PermMode>,
    /// None is the agent's own level.
    pub effort: Option<Effort>,
    pub draft: Option<Plan>,
    pub status: TurnStatus,
    /// The model has been asked and nothing has come back.
    pub awaiting_model: bool,
    pub answer_now: bool,
    /// When the wait began, in epoch milliseconds.
    pub wait_since: i64,
    pub usage: Usage,
    /// Subagent runs this session launched, newest first.
    pub runs: Vec<Child>,
    /// Counts queue snapshots from the stream, so a late reply to a send is
    /// not drawn over a newer one.
    pub queue_events: u64,
}

impl Default for SessionData {
    fn default() -> Self {
        SessionData {
            id: String::new(),
            opened: None,
            items: Vec::new(),
            steers: Vec::new(),
            editing: String::new(),
            edit_text: String::new(),
            rows: Rows::default(),
            reply_from: None,
            todos: Vec::new(),
            work_mode: WorkMode::Execute,
            toolset: None,
            tools: Vec::new(),
            routine_mode: None,
            effort: None,
            draft: None,
            status: TurnStatus::Idle,
            awaiting_model: false,
            answer_now: false,
            wait_since: 0,
            usage: Usage::default(),
            runs: Vec::new(),
            queue_events: 0,
        }
    }
}

fn asked_of_model(s: TurnStatus) -> bool {
    matches!(
        s,
        TurnStatus::Loading | TurnStatus::Thinking | TurnStatus::Streaming | TurnStatus::Compacting
    )
}

fn waiting(t: &Transcript) -> bool {
    matches!(t.status, TurnStatus::Loading | TurnStatus::Compacting)
        || (asked_of_model(t.status) && !t.replying)
}

impl SessionData {
    /// Back to the empty screen.
    pub fn clear(&mut self) {
        let queue_events = self.queue_events;
        *self = SessionData {
            queue_events,
            ..Default::default()
        };
    }

    fn take_snapshot(&mut self, t: Transcript, now: i64) {
        self.wait_since = t.waiting_since.unwrap_or(now);
        self.awaiting_model = waiting(&t);
        self.answer_now = t.answer_now;
        self.items = t.items;
        self.usage = t.usage;
        self.todos = t.todos;
        self.work_mode = t.mode;
        self.draft = t.draft;
        self.steers = t.steers;
        self.queue_events += 1;
        self.status = t.status;
        // The newest reply is the calls at the end and the text before them.
        let is_call = |i: &&Item| matches!(i, Item::Tool(_) | Item::Permission(_));
        let is_text = |i: &&Item| matches!(i, Item::Assistant(_) | Item::Reasoning(_));
        let calls = self.items.iter().rev().take_while(is_call).count();
        let text = self
            .items
            .iter()
            .rev()
            .skip(calls)
            .take_while(is_text)
            .count();
        let first = self.items.len() - calls - text;
        self.reply_from = self.items.get(first).map(|i| i.id().to_owned());
    }

    /// Whether this event is the first of a reply. All of a reply arrives before
    /// its calls run, so anything streamed after a finished call is a new one.
    fn starts_reply(&self, event: &E) -> bool {
        let last = self.items.last();
        match event {
            E::Delta { .. } => !matches!(last, Some(Item::Assistant(_) | Item::Reasoning(_))),
            E::Reasoning { .. } => !matches!(last, Some(Item::Reasoning(_))),
            E::ToolCall { .. } => match last {
                Some(Item::Assistant(_) | Item::Reasoning(_)) => false,
                Some(Item::Tool(t)) => !t.running,
                _ => true,
            },
            _ => false,
        }
    }

    /// Puts a stopped turn's cost where reading the session again shows it: on
    /// the text of the newest reply, or on a row of its own where that reply
    /// only thought. A reply that was only calls, or an earlier turn's, has none.
    fn place_stopped_cost(&mut self, cost: &TurnCost) {
        let Some(from) = &self.reply_from else { return };
        let Some(from) = self.items.iter().position(|i| i.id() == from) else {
            return;
        };
        let reply = &self.items[from..];
        let new_turn = |i: &Item| {
            matches!(i, Item::User(u) if !u.steer) || matches!(i, Item::Mode(m) if m.kickoff)
        };
        if reply.iter().any(new_turn) {
            return;
        }
        let text = reply.iter().rev().find(|i| matches!(i, Item::Assistant(_)));
        if let Some(id) = text.map(|i| i.id().to_owned()) {
            self.update(&id, |item| {
                if let Item::Assistant(a) = item {
                    a.cost = Some(cost.clone());
                    a.at = Some(now_ms());
                }
            });
            return;
        }
        let thought = reply.iter().any(|i| matches!(i, Item::Reasoning(_)));
        let called = reply.iter().any(|i| matches!(i, Item::Tool(_)));
        if !thought || called {
            return;
        }
        // The row goes above the marker, which is reported again after it.
        let Some(marker) = self.items.pop() else {
            return;
        };
        self.rows.remove(marker.id());
        self.push(Item::Assistant(AssistantItem {
            id: next_id("a"),
            text: String::new(),
            streaming: false,
            cost: Some(cost.clone()),
            at: Some(now_ms()),
        }));
        self.push(marker);
    }

    /// A session just fetched.
    pub fn open(&mut self, t: Transcript, now: i64) {
        self.id.clone_from(&t.session.id);
        self.opened = Some(t.session.clone());
        self.rows = Rows::default();
        self.toolset = Some(t.toolset.clone());
        self.tools.clone_from(&t.tools);
        self.routine_mode.clone_from(&t.routine_mode);
        self.effort.clone_from(&t.effort);
        self.runs.clone_from(&t.session.children);
        self.take_snapshot(t, now);
    }

    pub fn start_wait(&mut self, now: i64) {
        if !self.awaiting_model {
            self.wait_since = now;
        }
        self.awaiting_model = true;
    }

    /// Records where a subagent run has got to, adding one not held yet.
    pub fn note_run(
        &mut self,
        id: &str,
        status: TurnStatus,
        agent: Option<&str>,
        title: Option<&str>,
        fill: Option<i64>,
    ) {
        let set = |into: &mut String, from: Option<&str>| {
            if let Some(v) = from.filter(|v| !v.is_empty()) {
                v.clone_into(into);
            }
        };
        if let Some(run) = self.runs.iter_mut().find(|r| r.id == id) {
            run.status = status;
            set(&mut run.agent, agent);
            set(&mut run.title, title);
            run.fill = fill.or(run.fill);
            return;
        }
        let run = Child {
            id: id.to_owned(),
            status,
            agent: agent.unwrap_or("").to_owned(),
            title: title.unwrap_or("").to_owned(),
            fill,
        };
        self.runs.insert(0, run);
    }

    /// Adds a row at the end, to be reported.
    pub(crate) fn push(&mut self, item: Item) {
        self.rows.add(item.id());
        self.items.push(item);
    }

    /// Reports the rows past `len` as new.
    pub(crate) fn note_added(&mut self, len: usize) {
        for item in &self.items[len.min(self.items.len())..] {
            self.rows.add(item.id());
        }
    }

    /// Changes one row and reports it.
    pub(crate) fn update<R>(&mut self, id: &str, change: impl FnOnce(&mut Item) -> R) -> Option<R> {
        let item = self.items.iter_mut().rev().find(|i| i.id() == id)?;
        let out = change(item);
        self.rows.change(id);
        Some(out)
    }

    pub(crate) fn remove(&mut self, ids: &[String]) {
        let rows = &mut self.rows;
        self.items.retain(|i| {
            let gone = ids.iter().any(|d| d == i.id());
            if gone {
                rows.remove(i.id());
            }
            !gone
        });
    }

    /// The path and content a write row draws a file from.
    fn drawn_file(&self, id: &str) -> Option<String> {
        let tool = self.items.iter().rev().find(|i| i.id() == id)?.as_tool()?;
        (tool.name == tools::WRITE && tool.args.get("content").is_some())
            .then(|| tool.args.get("path")?.as_str().map(str::to_owned))
            .flatten()
    }

    /// One event of the open session's stream.
    pub fn apply(&mut self, event: E, now: i64) -> Vec<Effect> {
        let mut out = Vec::new();
        match &event {
            E::Resync { transcript } => {
                self.take_snapshot((**transcript).clone(), now);
                return vec![Effect::Resynced];
            }
            E::Queued { steers } => {
                self.steers.clone_from(steers);
                self.queue_events += 1;
                return out;
            }
            E::Message { .. } => {
                let len = self.items.len();
                add_message(&mut self.items, &event, true);
                self.note_added(len);
                return out;
            }
            E::Todos { todos } => {
                self.todos.clone_from(todos);
                return out;
            }
            E::PlanDraft { plan } => {
                let first = self.draft.is_none();
                self.draft = Some(plan.clone());
                return if first {
                    vec![Effect::PlanAppeared]
                } else {
                    out
                };
            }
            E::Mode {
                mode,
                kickoff,
                title,
                ..
            } => {
                self.work_mode = mode.clone();
                if *kickoff {
                    let item = ModeItem {
                        id: next_id("m"),
                        mode: mode.clone(),
                        kickoff: true,
                        title: title.clone(),
                    };
                    self.push(Item::Mode(item));
                } else {
                    self.draft = None;
                }
                return out;
            }
            E::Child {
                session,
                status,
                agent,
                title,
                fill,
                ..
            } => {
                self.note_run(session, *status, agent.as_deref(), title.as_deref(), *fill);
            }
            E::Changed => return vec![Effect::LoadGit],
            E::Connection { connected, message } => {
                return vec![if *connected {
                    Effect::ConnectionBack
                } else {
                    Effect::ConnectionLost(message.clone())
                }];
            }
            E::Title { .. } => return vec![Effect::LoadSessions],
            E::Delta { .. } | E::ToolCall { .. } => {
                self.awaiting_model = false;
                self.answer_now = false;
            }
            E::Reasoning { .. } => self.awaiting_model = false,
            E::AnswerNow { available } => {
                self.answer_now = *available;
                return out;
            }
            E::ProcStart { proc } => return vec![Effect::Proc(ProcEvent::Start(proc.clone()))],
            E::ProcOutput {
                id,
                lines,
                bytes,
                truncated,
            } => {
                let ev = ProcEvent::Output {
                    id: id.clone(),
                    lines: lines.clone(),
                    bytes: *bytes,
                    truncated: *truncated,
                };
                return vec![Effect::Proc(ev)];
            }
            E::ProcEnd {
                id,
                status,
                exit_code,
                bytes,
                ended_at,
            } => {
                let ev = ProcEvent::End {
                    id: id.clone(),
                    status: status.clone(),
                    exit_code: *exit_code,
                    bytes: *bytes,
                    ended_at: *ended_at,
                };
                return vec![Effect::Proc(ev)];
            }
            _ => {}
        }

        let drawn = match &event {
            E::ToolArgs { id, .. } => self.drawn_file(id),
            _ => None,
        };
        let len = self.items.len();
        let starts = self.starts_reply(&event);
        for at in apply_event(&mut self.items, &event) {
            self.rows.change(self.items[at].id());
        }
        self.note_added(len);
        if starts {
            self.reply_from = self.items.get(len).map(|i| i.id().to_owned());
        }
        if let E::Done { cost: Some(cost) } = &event
            && stopped(&self.items)
        {
            self.place_stopped_cost(cost);
        }

        match event {
            E::Delta { .. } => out.push(Effect::AnnounceOpened),
            // Only a file not drawn before can be news, and finding that out
            // reads the whole transcript.
            E::ToolArgs { id, .. } => {
                let now = self.drawn_file(&id);
                if now.is_some() && now != drawn {
                    out.push(Effect::Announce);
                }
            }
            E::ToolOutput { id, .. } => {
                let card = self
                    .items
                    .iter()
                    .find(|i| i.id() == id)
                    .and_then(Item::as_tool);
                if let Some(card) = card {
                    let writes = card.name == tools::WRITE || card.name == tools::EDIT;
                    if writes || card.name == tools::BASH {
                        out.push(Effect::LoadGit);
                    }
                    if writes {
                        if let Some(path) = card.args.get("path").and_then(|p| p.as_str()) {
                            out.push(Effect::Written(path.to_owned()));
                        }
                        out.push(Effect::Announce);
                    }
                }
            }
            E::Usage(u) => {
                let was = &self.usage;
                self.usage = Usage {
                    fill: u.fill.or(was.fill),
                    tok_per_s: u.tok_per_s.or(was.tok_per_s),
                    cached_pct: u.cached_pct.or(was.cached_pct),
                    ..u
                };
            }
            E::Compacted { .. } => self.usage.compactable = Some(false),
            E::Done { cost } => {
                self.settle();
                if let Some(c) = cost.filter(|c| c.tok_per_s > 0.0) {
                    self.usage.tok_per_s = Some(client::js::round(c.tok_per_s));
                }
            }
            E::Error { .. } => self.settle(),
            E::Status { status } => {
                let settled = self.status == TurnStatus::Loading && status != TurnStatus::Loading;
                if self.status == TurnStatus::Idle && status != TurnStatus::Idle {
                    out.push(Effect::TurnStarted);
                }
                self.status = status;
                if asked_of_model(status) {
                    self.start_wait(now);
                }
                if status == TurnStatus::Idle {
                    self.awaiting_model = false;
                }
                out.push(Effect::RefreshModels { settled });
            }
            _ => {}
        }
        out
    }

    fn settle(&mut self) {
        self.status = TurnStatus::Idle;
        self.awaiting_model = false;
        self.answer_now = false;
    }

    /// Every card still waiting, a subagent's included.
    pub fn open_permissions(&self) -> impl Iterator<Item = &client::PermissionItem> {
        self.items.iter().filter_map(|i| match i {
            Item::Permission(p) if p.outcome.is_none() => Some(p),
            _ => None,
        })
    }

    /// The card that blocks the composer, which a subagent's does not.
    pub fn blocking_permission(&self) -> Option<&client::PermissionItem> {
        self.open_permissions().find(|p| p.agent.is_empty())
    }

    /// The question that blocks the composer.
    pub fn pending_question(&self) -> Option<&client::ToolItem> {
        self.items.iter().filter_map(Item::as_tool).find(|t| {
            t.running
                && (t.name == tools::ASK_USER_QUESTION || t.name == tools::EXIT_PLAN_MODE)
                && ((t.name == tools::ASK_USER_QUESTION
                    && crate::question::asked(&t.args).len() > 1)
                    || t.ask_id.is_some())
        })
    }

    pub fn context_use(&self) -> ContextUse {
        let u = &self.usage;
        let fill = u.fill.unwrap_or(u.prompt_tokens + u.completion_tokens);
        let limited = u.n_ctx > 0;
        let ratio = if limited {
            fill as f64 / u.n_ctx as f64
        } else {
            0.0
        };
        let percent = if limited {
            client::js::round(ratio * 100.0).min(100)
        } else {
            0
        };
        ContextUse {
            fill,
            limited,
            ratio,
            percent,
            measured: limited || fill > 0,
        }
    }

    /// Turns and steps.
    pub fn turn_stats(&self) -> (usize, usize) {
        let turns = self
            .items
            .iter()
            .filter(|i| matches!(i, Item::User(_)))
            .count();
        let steps = self
            .items
            .iter()
            .filter(|i| !matches!(i, Item::User(_) | Item::Assistant(_)))
            .count();
        (turns, steps)
    }

    /// Whether the last message can be sent again.
    pub fn can_resend(&self, id: &str) -> bool {
        let last = self.items.iter().rev().find_map(|i| match i {
            Item::User(u) => Some(u),
            _ => None,
        });
        self.status == TurnStatus::Idle
            && last.is_some_and(|u| u.id == id && u.seq != 0 && u.from.is_empty())
    }

    /// Tool calls in the turn a resend discards.
    pub fn tail_tool_calls(&self) -> usize {
        self.items
            .iter()
            .rev()
            .take_while(|i| !matches!(i, Item::User(_)))
            .filter(|i| matches!(i, Item::Tool(_)))
            .count()
    }

    /// The divider a message sent now needs, when the mode moved.
    pub fn mode_change(&self) -> Option<Item> {
        let last = self
            .items
            .iter()
            .rev()
            .find_map(|i| match i {
                Item::Mode(m) => Some(m.mode.clone()),
                _ => None,
            })
            .unwrap_or(WorkMode::Execute);
        (self.work_mode != last).then(|| {
            Item::Mode(ModeItem {
                id: next_id("m"),
                mode: self.work_mode.clone(),
                kickoff: false,
                title: String::new(),
            })
        })
    }
}

/// Draws a `message` event: notices, or a message not already in the log.
pub(crate) fn add_message(items: &mut Vec<Item>, event: &E, steered: bool) {
    let E::Message {
        seq,
        text,
        files,
        from,
        steer,
        procs,
        reports,
    } = event
    else {
        return;
    };
    if !procs.is_empty() || !reports.is_empty() {
        push_notices(items, procs, reports, *seq);
    } else if !items
        .iter()
        .any(|i| matches!(i, Item::User(u) if u.seq == *seq))
    {
        push_user(
            items,
            text.clone(),
            files.clone(),
            *seq,
            from.clone(),
            steered && *steer,
        );
    }
}
