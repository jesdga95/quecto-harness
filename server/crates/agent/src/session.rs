//! One conversation in memory, and the prompt built from it.

use crate::brief::Brief;
use crate::todos::{render_todos, seed_todos, tally_todos};
use config::{Agent, WorkMode};
use llm::{Message, Part};
use protocol::TurnState;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;
use store::{Attachment, Entry};
use tokio_util::sync::CancellationToken;

pub(crate) type Meta = BTreeMap<String, Value>;

/// Builds an entry's meta.
pub(crate) fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Meta {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

/// Whether a meta key holds true.
pub(crate) fn flag(entry: &Entry, key: &str) -> bool {
    entry.meta.get(key) == Some(&Value::Bool(true))
}

pub(crate) fn meta_str<'a>(entry: &'a Entry, key: &str) -> &'a str {
    entry.meta.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A number kept in meta, which reads back from disk as either kind.
pub(crate) fn meta_int(entry: &Entry, key: &str) -> Option<i64> {
    let v = entry.meta.get(key)?;
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}

/// Who a message is from: the name a person reads, and the session a reply is
/// addressed to. Both empty is a person.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Sender {
    pub name: String,
    pub session: String,
}

/// A message typed while a turn was running.
#[derive(Debug, Clone, Default)]
pub(crate) struct Steer {
    pub id: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub from: Sender,
    /// Stored on the entry the message becomes. Only a notice has one.
    pub meta: Meta,
    /// Sent by a report or a finished command, which a stopped session does not
    /// wake for.
    pub automatic: bool,
    /// Whether it limits a subagent to plan mode, as a plan turn's message
    /// does, or lifts that limit. A notice does neither.
    pub plan_only: Option<bool>,
}

/// The meta keys that hold a notice's records.
pub(crate) const NOTICE_KEYS: [&str; 2] = ["procs", "reports"];

pub(crate) fn is_notice(e: &Entry) -> bool {
    NOTICE_KEYS.iter().any(|k| e.meta.contains_key(*k))
}

/// Puts two messages on their own lines.
pub(crate) fn join_messages(first: &str, second: &str) -> String {
    match (first.is_empty(), second.is_empty()) {
        (true, _) => second.to_owned(),
        (_, true) => first.to_owned(),
        _ => format!("{first}\n{second}"),
    }
}

/// Joins the waiting messages into one. The sender and the notice records are
/// kept only when every message shares them.
pub(crate) fn join_steers(list: Vec<Steer>) -> Steer {
    let mut out = Steer {
        from: list.first().map(|s| s.from.clone()).unwrap_or_default(),
        ..Steer::default()
    };
    let mut records: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    let mut notices = true;
    out.automatic = true;
    for st in list {
        out.automatic &= st.automatic;
        out.text = join_messages(&out.text, &st.text);
        out.attachments.extend(st.attachments);
        let mut notice = false;
        for key in NOTICE_KEYS {
            if let Some(Value::Array(r)) = st.meta.get(key) {
                records.entry(key).or_default().extend(r.iter().cloned());
                notice = true;
            }
        }
        notices = notices && notice;
        if st.from != out.from {
            out.from = Sender::default();
        }
        out.plan_only = st.plan_only.or(out.plan_only);
    }
    if notices {
        out.meta = records
            .into_iter()
            .map(|(k, r)| (k.to_owned(), Value::Array(r)))
            .collect();
    }
    out
}

/// The entry that keeps a reply cut off part way. None when it had no text.
pub(crate) fn interrupted_reply(content: String, reasoning: String) -> Option<Entry> {
    let answered = !gostd::trim(&content).is_empty();
    if !answered && gostd::trim(&reasoning).is_empty() {
        return None;
    }
    Some(Entry {
        kind: "assistant".into(),
        role: "assistant".into(),
        content,
        reasoning,
        meta: meta([("interrupted", Value::Bool(true))]),
        in_context: answered,
        visible: true,
        ..Entry::default()
    })
}

/// One tool call as far as its fragments have arrived.
pub(crate) struct LiveCall {
    pub index: i64,
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// The reply of the request under way, as far as it has streamed.
pub(crate) struct LiveReply {
    pub since: gostd::Time,
    pub content: String,
    pub reasoning: String,
    pub calls: Vec<LiveCall>,
    /// When the text was last written to disk.
    pub saved: Option<Instant>,
}

impl LiveReply {
    pub fn new() -> Self {
        LiveReply {
            since: gostd::Time::now(),
            content: String::new(),
            reasoning: String::new(),
            calls: Vec::new(),
            saved: None,
        }
    }

    pub fn add(&mut self, event: &llm::Event) {
        match event {
            llm::Event::Content(text) => self.content.push_str(text),
            llm::Event::Reasoning(text) => self.reasoning.push_str(text),
            llm::Event::ToolCall {
                index,
                id,
                name,
                arguments,
            } => {
                let at = self.calls.iter().rposition(|c| c.index == *index);
                let at = at.unwrap_or_else(|| {
                    self.calls.push(LiveCall {
                        index: *index,
                        id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                    });
                    self.calls.len() - 1
                });
                let call = &mut self.calls[at];
                if call.id.is_empty() {
                    call.id.clone_from(id);
                }
                if !name.is_empty() {
                    call.name.clone_from(name);
                }
                call.arguments.push_str(arguments);
            }
            _ => {}
        }
    }

    pub fn is_empty(&self) -> bool {
        self.content.is_empty() && self.reasoning.is_empty() && self.calls.is_empty()
    }
}

/// A subagent started for a call that waits for its result.
pub(crate) struct Launch {
    pub child: String,
    pub agent: String,
    pub done: Result<tokio::sync::oneshot::Receiver<String>, String>,
}

/// The request an answer-now names and the server it went to.
#[derive(Clone)]
pub(crate) struct AnswerTarget {
    pub back: Arc<dyn llm::Backend>,
    pub id: String,
}

/// Everything about a session that changes, behind one lock. `doc` is what the
/// file holds.
pub(crate) struct Inner {
    pub doc: store::Session,

    /// The messages waiting for the running turn, oldest first.
    pub steers: Vec<Steer>,
    pub steer_seq: u64,
    /// Ends the request being streamed, and `send_now` names the message it
    /// was cut for.
    pub cut_stream: Option<CancellationToken>,
    pub send_now: String,

    pub caps: llm::Caps,
    pub features: llm::Features,
    /// The number of the first entry the current model could have measured.
    pub usage_since: i64,
    /// The last warnings written, so that the same one is not written twice.
    pub rules_note: String,
    pub mcp_note: String,
    /// The model has been read, so a request can be shaped for it.
    pub prepared: bool,
    /// A plan approved during the running turn.
    pub approved: Option<store::Plan>,

    /// Receives the result of a subagent's first turn.
    pub waiter: Option<tokio::sync::oneshot::Sender<String>>,
    pub launches: HashMap<String, Launch>,

    pub live: Option<LiveReply>,
    pub answer: Option<AnswerTarget>,

    /// The user stopped the session and has sent nothing since.
    pub stopped: bool,
    /// The modes the running turn was built with, which a launch passes on.
    pub turn_mode: Option<config::WorkMode>,
    /// A plan turn of the launcher sent the last message. The next turn plans,
    /// whatever the session\'s own mode.
    pub plan_only: bool,
    pub turn_permissions: Option<config::Mode>,
    /// The widest permissions the launcher's turn gave a subagent.
    pub granted: Option<config::Mode>,

    pub state: TurnState,
    /// The last state told to the launcher of a subagent run.
    pub announced: TurnState,
    pub cancel: Option<CancellationToken>,
    pub turn_seq: i64,
    /// Deleted, so nothing still running writes the file again.
    pub gone: bool,
    pub dirty: bool,
    pub durable: bool,
    pub saving: bool,
    /// The person's actions on each bash call still waited on, by call id.
    pub shells: HashMap<String, tokio::sync::mpsc::Sender<crate::shell::Action>>,
}

pub(crate) struct Session {
    pub id: String,
    /// The session that launched this one, which never changes.
    pub parent: String,
    inner: Mutex<Inner>,
    /// Signalled each time the writer stops.
    pub idle: Condvar,
    /// What this session has read, which write and edit check a file against.
    pub seen: Arc<tools::Seen>,
}

impl Session {
    pub fn new(doc: store::Session) -> Self {
        let turn_seq = doc.entries.iter().map(|e| e.seq).max().unwrap_or(0).max(0);
        Session {
            id: doc.id.clone(),
            parent: doc.parent.clone(),
            seen: Arc::default(),
            idle: Condvar::new(),
            inner: Mutex::new(Inner {
                doc,
                steers: Vec::new(),
                steer_seq: 0,
                cut_stream: None,
                send_now: String::new(),
                caps: llm::Caps::default(),
                features: llm::Features::default(),
                usage_since: 0,
                rules_note: String::new(),
                mcp_note: String::new(),
                prepared: false,
                approved: None,
                waiter: None,
                launches: HashMap::new(),
                live: None,
                answer: None,
                stopped: false,
                turn_mode: None,
                plan_only: false,
                turn_permissions: None,
                granted: None,
                state: TurnState::Idle,
                announced: TurnState::default(),
                cancel: None,
                turn_seq,
                gone: false,
                dirty: false,
                durable: false,
                saving: false,
                shells: HashMap::new(),
            }),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn state(&self) -> TurnState {
        self.lock().state.clone()
    }
}

impl Inner {
    /// The document as it stands, which is what is saved.
    pub fn snapshot(&self) -> store::Session {
        let mut doc = self.doc.clone();
        // A live session lists its entries even when it has none.
        doc.entries.1 = true;
        doc
    }

    /// Numbers and stamps one entry and returns its place.
    pub fn append(&mut self, mut e: Entry) -> usize {
        self.turn_seq += 1;
        e.seq = self.turn_seq;
        if e.at.is_zero() {
            e.at = gostd::Time::now_utc();
        }
        self.doc.updated = e.at;
        self.doc.entries.push(e);
        self.doc.entries.len() - 1
    }

    /// Moves the session to an agent and a model and forgets what the previous
    /// model's tokenizer implied.
    pub fn repoint(&mut self, agent: &str, model: &str) {
        if self.doc.agent != agent {
            self.doc.effort = config::Effort::default();
        }
        agent.clone_into(&mut self.doc.agent);
        model.clone_into(&mut self.doc.model);
        self.forget_model();
        self.doc.context_base = None;
        self.usage_since = self.turn_seq + 1;
    }

    pub fn forget_model(&mut self) {
        self.doc.n_ctx = 0;
        self.doc.n_ctx_source.clear();
        self.caps = llm::Caps::default();
        self.features = llm::Features::default();
        self.prepared = false;
    }

    /// The waiting messages.
    pub fn queue(
        &mut self,
        from: Sender,
        text: &str,
        attachments: Vec<Attachment>,
        meta: Meta,
    ) -> Result<(), String> {
        let total: usize = attachments.len()
            + self
                .steers
                .iter()
                .map(|s| s.attachments.len())
                .sum::<usize>();
        if total > crate::MAX_ATTACHMENTS {
            return Err(format!(
                "Attach {total} files: at most {} fit in one message",
                crate::MAX_ATTACHMENTS
            ));
        }
        self.steer_seq += 1;
        self.steers.push(Steer {
            id: format!("q{}", self.steer_seq),
            text: text.to_owned(),
            attachments,
            from,
            meta,
            automatic: false,
            plan_only: None,
        });
        Ok(())
    }

    /// The mode the next turn runs in: the session's own, unless the last
    /// message limits it to plan mode.
    pub fn mode(&self) -> WorkMode {
        if self.plan_only {
            WorkMode::Plan
        } else {
            self.doc.mode.clone()
        }
    }

    /// Whether a waiting message has to wait out the turn running, which would
    /// do more than plan on behalf of a plan turn.
    pub fn held_back(&self, steer: &Steer) -> bool {
        steer.plan_only == Some(true) && self.turn_mode != Some(WorkMode::Plan)
    }

    /// Removes the messages the running turn takes, or only the one named, and
    /// returns them as one.
    pub fn take_steers(&mut self, only: &str) -> Option<Steer> {
        let joins = |s: &Steer| (only.is_empty() || s.id == only) && !self.held_back(s);
        let joining: Vec<bool> = self.steers.iter().map(joins).collect();
        self.take_where(joining)
    }

    /// Removes the messages the next turn starts with. Those of a plan turn
    /// wait for a turn of their own when any other is queued.
    pub fn take_next(&mut self) -> Option<Steer> {
        let others = self.steers.iter().any(|s| s.plan_only != Some(true));
        let next = |s: &Steer| !others || s.plan_only != Some(true);
        let starting: Vec<bool> = self.steers.iter().map(next).collect();
        self.take_where(starting)
    }

    fn take_where(&mut self, which: Vec<bool>) -> Option<Steer> {
        let (mut taken, mut kept) = (Vec::new(), Vec::new());
        for (steer, take) in std::mem::take(&mut self.steers).into_iter().zip(which) {
            if take {
                taken.push(steer);
            } else {
                kept.push(steer);
            }
        }
        self.steers = kept;
        (!taken.is_empty()).then(|| join_steers(taken))
    }

    /// One user message has been sent and no title was typed.
    pub fn first_turn(&self) -> bool {
        !self.doc.named
            && self
                .doc
                .entries
                .iter()
                .filter(|e| e.kind == "user" && !flag(e, "continue"))
                .count()
                == 1
    }

    pub fn first_user_message(&self) -> String {
        let first = self.doc.entries.iter().find(|e| e.kind == "user");
        first.map(|e| e.content.clone()).unwrap_or_default()
    }

    /// The newest message the user sent. The harness's own nudge is not one.
    pub fn last_user_entry(&self) -> Option<usize> {
        self.doc
            .entries
            .iter()
            .rposition(|e| e.kind == "user" && !flag(e, "continue"))
    }

    /// Drops the entry at `i` and everything after it, then repairs what they
    /// had changed. Sequence numbers are not reused.
    pub fn rewind_to(&mut self, i: usize) {
        self.doc.entries.truncate(i);
        self.restore_context();
        self.restore_todos();
    }

    fn restore_context(&mut self) {
        let mut from = 0;
        self.doc.compactions = 0;
        for (i, e) in self.doc.entries.iter().enumerate() {
            if e.kind == "compaction" {
                from = i;
                self.doc.compactions += 1;
            }
        }
        // A compaction keeps the messages it did not summarise, which start at
        // the entry it names.
        if from > 0
            && let Some(tail) = meta_int(&self.doc.entries[from], "tail")
            && let Some(at) = self.doc.entries[..from].iter().position(|e| e.seq == tail)
        {
            from = at;
        }
        for (i, e) in self.doc.entries.iter_mut().enumerate() {
            let sent = matches!(
                e.kind.as_str(),
                "user" | "assistant" | "tool" | "compaction"
            );
            e.in_context = sent && i >= from;
        }
    }

    fn restore_todos(&mut self) {
        for i in (0..self.doc.entries.len()).rev() {
            let e = &self.doc.entries[i];
            if e.kind == "tool" && e.tool_name == "exit_plan_mode" && flag(e, "approved") {
                if let Some(plan) = &self.doc.plan {
                    self.doc.todos = seed_todos(plan);
                    return;
                }
                continue;
            }
            if e.kind != "tool" || e.tool_name != "todo_write" {
                continue;
            }
            // A call the tool refused left the plan alone.
            let args = self.arguments_of(i, &e.tool_call_id);
            if let Some(Ok(todos)) = args.map(crate::todos::parse_todos) {
                self.doc.todos = todos;
                return;
            }
        }
        self.doc.todos.clear();
    }

    /// Closes a turn the harness stopped under, given what it had saved of the
    /// reply. It reports whether anything was added.
    pub fn close_interrupted(&mut self, partial: Option<store::Partial>) -> bool {
        let unanswered = self.answer_open_calls();
        let running = partial.is_some();
        // Text saved before the last entry belongs to a request that ended.
        let last = self.doc.entries.last().map_or(0, |e| e.seq);
        let cut = partial.filter(|p| p.after == last);
        if let Some(entry) = cut.and_then(|p| interrupted_reply(p.content, p.reasoning)) {
            self.append(entry);
        }
        if unanswered || running {
            self.append(crate::brief::status(
                "Interrupted: the harness stopped while this turn was running".into(),
            ));
        }
        unanswered || running
    }

    /// Answers every call of the last assistant entry that has no result.
    fn answer_open_calls(&mut self) -> bool {
        let Some(last) = self.doc.entries.iter().rposition(|e| e.kind == "assistant") else {
            return false;
        };
        let calls = self.doc.entries[last].tool_calls.clone();
        let answered: Vec<String> = self.doc.entries[last + 1..]
            .iter()
            .filter(|e| e.kind == "tool")
            .map(|e| e.tool_call_id.clone())
            .collect();
        let started: Vec<String> = match self.doc.entries[last].meta.get("started") {
            Some(Value::Array(ids)) => ids
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        let mut added = false;
        for c in calls {
            if answered.contains(&c.id) {
                continue;
            }
            let content = if started.contains(&c.id) {
                prompts::outcome_unknown()
            } else {
                prompts::not_run()
            };
            self.append(Entry {
                kind: "tool".into(),
                role: "tool".into(),
                tool_call_id: c.id,
                tool_name: c.function.name,
                content: content.into(),
                in_context: true,
                visible: true,
                meta: meta([("error", Value::Bool(true))]),
                ..Entry::default()
            });
            added = true;
        }
        added
    }

    /// The arguments of the call a tool entry answers.
    fn arguments_of(&self, at: usize, id: &str) -> Option<&str> {
        let assistant = self.doc.entries[..at]
            .iter()
            .rev()
            .find(|e| e.kind == "assistant")?;
        let call = assistant.tool_calls.iter().find(|c| c.id == id)?;
        Some(&call.function.arguments)
    }

    /// The stored attachments the in-context messages need, read before the
    /// lock is taken again.
    pub fn file_refs(&self) -> Vec<Attachment> {
        let held = self.doc.entries.iter().filter(|e| e.in_context);
        held.flat_map(|e| e.attachments.iter())
            .filter(|a| !a.file.is_empty())
            .cloned()
            .collect()
    }

    /// The system prompt, followed by every in-context entry before `end`,
    /// with what the wire format requires repaired.
    pub fn context_messages(
        &self,
        agent: &Agent,
        date: &str,
        brief: &Brief,
        images: &HashMap<String, Part>,
        end: usize,
    ) -> Vec<Message> {
        let entries = &self.doc.entries;
        let mut msgs = vec![self.system_message(agent, date, brief)];
        let summary = entries[..end]
            .iter()
            .rposition(|e| e.kind == "compaction" && e.in_context);
        // The mode the messages so far were sent in. A message sent in another
        // carries that mode's rules in front of it.
        let mut mode = WorkMode::Execute;
        if let Some(at) = summary {
            let e = &entries[at];
            let kept = e.meta.contains_key("tail");
            let mut carry = meta_str(e, "carry").to_owned();
            mode = entry_mode(e);
            if e.meta.contains_key("mode") && mode == WorkMode::Plan {
                carry = brief.mode_rules(&WorkMode::Plan);
            }
            msgs.push(Message::new(
                "user",
                prompts::compaction(&prompts::CompactionVars {
                    summary: e.content.clone(),
                    todos: meta_str(e, "todos").to_owned(),
                    carry,
                    last_user: meta_str(e, "last_user").to_owned(),
                    kept,
                }),
            ));
        }
        for (i, e) in entries[..end].iter().enumerate() {
            if !e.in_context {
                continue;
            }
            match e.kind.as_str() {
                "user" => {
                    let mut switched = String::new();
                    let sent_in = entry_mode(e);
                    if flag(e, "kickoff") {
                        mode = sent_in;
                    } else if sent_in != mode {
                        switched = brief.mode_rules(&sent_in);
                        mode = sent_in;
                    }
                    msgs.push(user_message(e, images, &switched, self.features));
                }
                "assistant" => {
                    let mut m = Message::new("assistant", e.content.clone());
                    // Thinking from an earlier turn goes back only when the
                    // agent asks for it.
                    if agent.preserve_reasoning {
                        m.reasoning_content.clone_from(&e.reasoning);
                        m.replay.clone_from(&e.replay);
                    }
                    m.tool_calls.clone_from(&e.tool_calls);
                    msgs.push(m);
                    repair_tool_results(&mut msgs, entries, i, images);
                }
                // A summary is sent above, and tool results beside their
                // assistant.
                _ => {}
            }
        }
        msgs
    }

    pub fn system_message(&self, agent: &Agent, date: &str, brief: &Brief) -> Message {
        let names: Vec<String> = tools::names(&brief.offer)
            .iter()
            .map(|n| (*n).to_owned())
            .collect();
        let not_all = names.len() < tools::all_count();
        Message::new(
            "system",
            prompts::system(&prompts::SystemVars {
                project: self.doc.project.clone(),
                os: crate::OS.to_owned(),
                date: date.to_owned(),
                agents: brief.agents.clone(),
                subagent_wait: brief.subagent_wait,
                launcher: brief.launcher.clone(),
                rules: brief.rules.clone(),
                rules_name: brief.rules_name.clone(),
                instructions: agent.instructions.clone(),
                memory: self.doc.memory.clone(),
                tools: names,
                not_all_tools: not_all,
                mcp_servers: brief.offer.mcp_servers(),
            }),
        )
    }

    /// The mode the messages a compaction summarises were sent in.
    pub fn mode_at(&self, tail_seq: i64, kept: bool) -> WorkMode {
        let mut mode = WorkMode::Execute;
        for e in self.doc.entries.iter() {
            if kept && e.seq >= tail_seq {
                break;
            }
            if e.kind == "user" {
                mode = entry_mode(e);
            }
        }
        mode
    }

    /// What a compaction carries: plan mode's rules, or the approved plan when
    /// its approval is not among the messages kept.
    pub fn carry_for(&self, mode: &WorkMode, brief: &Brief, tail_seq: i64, kept: bool) -> String {
        if *mode == WorkMode::Plan {
            return brief.mode_rules(mode);
        }
        let Some(plan) = &self.doc.plan else {
            return String::new();
        };
        let among_kept = |e: &Entry| kept && e.seq >= tail_seq && flag(e, "kickoff");
        if self.doc.entries.iter().any(among_kept) {
            return String::new();
        }
        prompts::plan_carried(&crate::plan::render_plan(plan))
    }

    /// The newest call that measured what is in context now, under this model.
    pub fn last_measured(&self) -> Option<(usize, &store::CallUsage)> {
        store::last_measured(&self.doc.entries)
            .filter(|(i, _)| self.doc.entries[*i].seq >= self.usage_since)
    }

    /// The tokens in context. The last call that reported is authoritative up
    /// to its reply; what was added since is estimated.
    pub fn compute_fill(&self) -> i64 {
        match self.last_measured() {
            None => {
                let fixed = self.doc.context_base.as_ref();
                self.estimate_chars(None) / CHARS_PER_TOKEN
                    + fixed.map_or(0, |b| b.system + b.rules + b.tools)
            }
            Some((i, u)) => {
                u.prompt + u.completion + self.estimate_chars(Some(i)) / CHARS_PER_TOKEN
            }
        }
    }

    /// Enough has been said since the last summary to be worth another.
    pub fn compactable(&self) -> bool {
        let held = self.doc.entries.iter();
        let total: i64 = held
            .filter(|e| e.in_context && e.kind != "compaction")
            .map(entry_chars)
            .sum();
        total >= COMPACT_FLOOR
    }

    /// Where the messages a compaction keeps begin: the earliest assistant
    /// entry whose run to the end fits in the share, or the length.
    pub fn tail_start(&self) -> usize {
        let share = (TAIL_SHARE * self.estimate_chars(None) as f64) as i64;
        let budget = TAIL_CHARS.min(share);
        let entries = &self.doc.entries;
        let (mut start, mut size) = (entries.len(), 0);
        for (i, e) in entries.iter().enumerate().rev() {
            if e.kind == "compaction" && e.in_context {
                break;
            }
            if !e.in_context {
                continue;
            }
            size += entry_chars(e);
            if size > budget {
                break;
            }
            if e.kind == "assistant" {
                start = i;
            }
        }
        start
    }

    fn estimate_chars(&self, after: Option<usize>) -> i64 {
        let from = after.map_or(0, |i| i + 1);
        let held = self.doc.entries.iter().skip(from);
        held.filter(|e| e.in_context).map(entry_chars).sum()
    }

    /// The context in the four parts a reader can act on, from the last report.
    pub fn breakdown(&self) -> Option<crate::Breakdown> {
        let (_, u) = self.last_measured()?;
        let base = self.doc.context_base.as_ref()?;
        let messages = u.prompt + u.completion - base.system - base.rules - u.tool_tokens;
        (messages >= 0).then_some(crate::Breakdown {
            system: base.system,
            rules: base.rules,
            tools: u.tool_tokens,
            messages,
        })
    }

    /// Whether a compaction sends the plan: only when the plan was set since
    /// the request began.
    pub fn carries_todos(&self) -> bool {
        let (done, _) = tally_todos(&self.doc.todos);
        if done == self.doc.todos.len() {
            return false;
        }
        let current = render_todos(&self.doc.todos);
        for e in self.doc.entries.iter().rev() {
            if flag(e, "kickoff") {
                let plan = self.doc.plan.as_ref();
                return plan.is_some_and(|p| render_todos(&seed_todos(p)) == current);
            }
            if e.kind == "user" && e.from.is_empty() && !flag(e, "steer") && !flag(e, "continue") {
                return false;
            }
            if e.kind == "tool" && e.tool_name == "todo_write" && e.content == current {
                return true;
            }
        }
        false
    }
}

/// The rough ratio a token cost is estimated at.
pub(crate) const CHARS_PER_TOKEN: i64 = 4;
/// The fewest characters since the last summary that a compaction takes.
const COMPACT_FLOOR: i64 = 4000;
/// The most a compaction keeps word for word: a fixed size or a share.
const TAIL_CHARS: i64 = 16000;
const TAIL_SHARE: f64 = 0.1;

/// The size of one entry as the prompt carries it.
pub(crate) fn entry_chars(e: &Entry) -> i64 {
    let mut total = e.content.len() + e.reasoning.len() + e.todo_note.len();
    if e.kind == "compaction" {
        total += meta_str(e, "todos").len();
    }
    if !e.tool_calls.is_empty() {
        total += gojson::to_vec(&e.tool_calls).map_or(0, |b| b.len());
    }
    total as i64
}

/// The mode an entry was written in, execute when it names none.
pub(crate) fn entry_mode(e: &Entry) -> WorkMode {
    if meta_str(e, "mode") == "plan" {
        WorkMode::Plan
    } else {
        WorkMode::Execute
    }
}

/// The message as typed, with each text file under it, each picture, document
/// and video beside it, and the rules of a mode it was the first sent in ahead.
fn user_message(
    e: &Entry,
    images: &HashMap<String, Part>,
    rules: &str,
    features: llm::Features,
) -> Message {
    let mut text = String::new();
    if !rules.is_empty() {
        text.push_str(rules);
        text.push_str("\n\n");
    }
    if e.from.is_empty() {
        text.push_str(&e.content);
    } else {
        text.push_str(&prompts::message(&e.from, &e.from_session, &e.content));
    }
    let mut parts = Vec::new();
    for a in &e.attachments {
        match a.kind.as_str() {
            "image" => parts.extend(images.get(&a.file).cloned()),
            "document" | "video" => {
                if let Some(part) = images.get(&a.file) {
                    parts.push(part.clone());
                    continue;
                }
                text.push_str("\n\n");
                text.push_str(&prompts::not_sent(
                    gostd::path::base(&a.path),
                    crate::media::not_sent_reason(a, features),
                ));
            }
            _ => {
                text.push_str("\n\n");
                text.push_str(&prompts::attachment(&a.path, &a.content));
            }
        }
    }
    if parts.is_empty() {
        return Message::new("user", text);
    }
    Message {
        parts: with_text(&text, parts),
        ..Message::new("user", "")
    }
}

/// Puts the text ahead of the pictures, leaving an empty one out.
fn with_text(text: &str, mut parts: Vec<Part>) -> Vec<Part> {
    if !text.is_empty() {
        parts.insert(0, Part::text(text));
    }
    parts
}

/// Adds one tool message per call of the entry at `at`, synthesising those a
/// crash left unanswered.
fn repair_tool_results(
    msgs: &mut Vec<Message>,
    entries: &[Entry],
    at: usize,
    images: &HashMap<String, Part>,
) {
    let mut answered: HashMap<&str, &Entry> = HashMap::new();
    for e in &entries[at + 1..] {
        if e.kind == "assistant" {
            break;
        }
        if e.kind == "tool" && e.in_context {
            answered.insert(&e.tool_call_id, e);
        }
    }
    for c in &entries[at].tool_calls {
        msgs.push(match answered.get(c.id.as_str()) {
            Some(e) => tool_message(&c.id, e, images),
            None => Message {
                tool_call_id: c.id.clone(),
                name: c.function.name.clone(),
                ..Message::new("tool", prompts::not_run())
            },
        });
    }
}

/// One result as the model reads it.
fn tool_message(id: &str, e: &Entry, images: &HashMap<String, Part>) -> Message {
    let mut content = if e.content.is_empty() {
        "(no output)".to_owned()
    } else {
        e.content.clone()
    };
    if !e.todo_note.is_empty() {
        content = join_messages(&content, &format!("\n{}", e.todo_note));
    }
    let parts: Vec<Part> = e
        .attachments
        .iter()
        .filter(|a| a.kind == "image")
        .filter_map(|a| images.get(&a.file).cloned())
        .collect();
    let mut m = Message {
        tool_call_id: id.to_owned(),
        name: e.tool_name.clone(),
        ..Message::new("tool", content)
    };
    if !parts.is_empty() {
        m.parts = with_text(&m.content, parts);
    }
    m
}
