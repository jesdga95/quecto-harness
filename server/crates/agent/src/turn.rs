//! One turn: requests to the model and the calls its replies make, until a
//! reply makes none.

use crate::brief::Brief;
use crate::carry::Carry;
use crate::repeat::Repeats;
use crate::session::{AnswerTarget, LiveReply, Meta, Session, interrupted_reply};
use crate::toolrun::{Produced, permission_record, reads_only, withheld};
use crate::usage::{call_usage, turn_end, turn_start, turn_usage};
use crate::{Engine, Event, TurnState};
use config::Mode;
use config::{Agent, Config};
use llm::{ErrorKind, ToolCall};
use perms::{Decision, DecisionKind};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::{CallUsage, ContextBase, Entry, PermissionRecord};
use tokio_util::sync::CancellationToken;

/// Bounds on the naming request, which stands between the message and the
/// first token of the reply, and the most of the message it carries.
const TITLE_TIMEOUT: Duration = Duration::from_secs(30);
const TITLE_TOKENS: i64 = 512;
const TITLE_CHARS: usize = 2000;

/// Bounds a model load, which reads a large file into memory.
const LOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// The longest wait a server can ask for and still have the turn wait it out.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// How often a streaming reply is written to disk.
const PARTIAL_EVERY: Duration = Duration::from_millis(500);

/// What one turn spent that no model call records. The default is no turn,
/// which writes no card.
#[derive(Default)]
pub(crate) struct TurnClock {
    started: Option<Instant>,
    /// The time spent running tool calls.
    tools: Duration,
    agent: String,
    model: String,
}

/// A failure of the turn's own, which no request reported.
pub(crate) fn failure(message: &str) -> llm::Error {
    llm::Error::new(ErrorKind::default(), "chat", message)
}

fn canceled() -> llm::Error {
    llm::Error::new(ErrorKind::Canceled, "chat", "The request was cancelled")
}

/// The request the agent's settings shape.
pub(crate) fn request_for(
    a: &Agent,
    messages: Vec<llm::Message>,
    tools: Vec<llm::Tool>,
    caps: llm::Caps,
) -> llm::ChatRequest {
    llm::ChatRequest {
        model: a.model.clone(),
        messages,
        tools,
        effort: a.effort.clone(),
        preserve_reasoning: a.preserve_reasoning,
        temperature: a.temperature,
        top_p: a.top_p,
        top_k: a.top_k,
        repeat_penalty: a.repeat_penalty,
        seed: a.seed,
        caps,
        ..llm::ChatRequest::default()
    }
}

/// The calendar day the prompt runs on, in the host's zone. Nothing finer goes
/// in, since it would move the first tokens of every request.
fn today() -> String {
    let (year, month, day, ..) = gostd::Time::now().civil();
    format!("{year:04}-{month:02}-{day:02}")
}

/// The fill a turn compacts at: the configured share of the window, lowered
/// where the reply cap would not fit in what is left.
fn compact_limit(n_ctx: i64, share: f64, max_tokens: Option<i64>) -> f64 {
    let limit = share * n_ctx as f64;
    match max_tokens.map(|max| (n_ctx - max) as f64) {
        Some(room) if room > 0.0 && room < limit => room,
        _ => limit,
    }
}

/// The first line of a reply without what a model wraps a title in.
fn clean_title(reply: &str) -> String {
    let line = gostd::trim(reply);
    let line = line.split(['\r', '\n']).next().unwrap_or_default();
    store::title(line.trim_matches([' ', '\t', '"', '\'', '`', '*', '#', '.']))
}

/// What an assistant entry keeps about the request behind it.
fn outcome_meta(reply: &llm::Reply) -> Meta {
    let mut out = Meta::new();
    if !reply.finish_reason.is_empty() {
        out.insert("finish_reason".into(), json!(reply.finish_reason));
    }
    if reply.dropped > 0 {
        out.insert("dropped".into(), json!(reply.dropped));
    }
    out
}

/// Cancels its token after a limit, until dropped.
pub(crate) struct Timer(tokio::task::JoinHandle<()>);

impl Drop for Timer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How one request ended.
enum Ended {
    Done,
    /// The reply was cut so that this queued message could go in.
    Cut(String),
    Failed(llm::Error),
}

impl Engine {
    /// A token that also ends when the limit passes.
    pub(crate) fn timed(
        &self,
        parent: &CancellationToken,
        limit: Duration,
    ) -> (CancellationToken, Timer) {
        let token = parent.child_token();
        let ends = token.clone();
        let timer = self.handle.spawn(async move {
            tokio::time::sleep(limit).await;
            ends.cancel();
        });
        (token, Timer(timer))
    }

    pub(crate) fn messages(&self, s: &Session, a: &Agent, brief: &Brief) -> Vec<llm::Message> {
        self.messages_until(s, a, brief, None)
    }

    /// The prompt over the entries before `end`. Files are read between the two
    /// locks, so nothing does file IO while the session is held.
    pub(crate) fn messages_until(
        &self,
        s: &Session,
        a: &Agent,
        brief: &Brief,
        end: Option<usize>,
    ) -> Vec<llm::Message> {
        let (refs, features) = {
            let inner = s.lock();
            (inner.file_refs(), inner.features)
        };
        let mut images = std::collections::HashMap::new();
        for held in refs {
            if held.kind != "image" && crate::media::media_part(&held, &[], features).is_none() {
                continue;
            }
            // A file that has gone is left out rather than failing the turn.
            let Ok(raw) = self.files.read(&held.file) else {
                continue;
            };
            if let Some(part) = crate::media::media_part(&held, &raw, features) {
                images.insert(held.file, part);
            }
        }
        let inner = s.lock();
        let all = inner.doc.entries.len();
        let end = end.filter(|&e| e <= all).unwrap_or(all);
        inner.context_messages(a, &today(), brief, &images, end)
    }

    pub(crate) fn schema_tokens(&self, s: &Session) -> i64 {
        s.lock().doc.context_base.as_ref().map_or(0, |b| b.tools)
    }

    /// Estimates the fixed parts of a prompt from their size. The system
    /// message renders with and without the rules, so the step between the two
    /// is the rules' cost.
    fn estimate_base(&self, s: &Arc<Session>, a: &Agent, brief: &Brief) {
        let mut bare = brief.clone();
        bare.rules.clear();
        bare.rules_name.clear();
        let schemas = gojson::to_vec(&tools::schemas(&brief.offer)).map_or(0, |v| v.len());
        let date = today();
        {
            let mut inner = s.lock();
            let base = inner.system_message(a, &date, &bare).content.len() as i64;
            let full = inner.system_message(a, &date, brief).content.len() as i64;
            let per = crate::session::CHARS_PER_TOKEN;
            inner.doc.context_base = Some(ContextBase {
                system: base / per,
                rules: (full - base) / per,
                tools: schemas as i64 / per,
            });
        }
        self.save_soon(s);
    }

    /// Names the conversation from its opening message before answering it, behind the
    /// turn's own system message and tools so that the head of the prompt stays cached.
    /// A failure keeps the title cut from the message.
    fn title_session(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        back: &Arc<dyn llm::Backend>,
        a: &Agent,
        brief: &Brief,
        caps: llm::Caps,
    ) {
        let (first, text) = {
            let inner = s.lock();
            (inner.first_turn(), inner.first_user_message())
        };
        if !first || gostd::trim(&text).is_empty() {
            return;
        }
        let mut messages = self.messages_until(s, a, brief, Some(0));
        let text = gostd::text::cut(&text, TITLE_CHARS);
        messages.push(llm::Message::new("user", prompts::title(text)));
        let mut request = request_for(a, messages, tools::schemas(&brief.offer), caps);
        request.max_tokens = TITLE_TOKENS;
        request.session.clone_from(&s.id);
        let (cancel, _timer) = self.timed(cancel, TITLE_TIMEOUT);
        let (reply, result) = self
            .handle
            .block_on(back.chat(&cancel, &request, &mut |_| Ok(())));
        if result.is_err() {
            return;
        }
        let title = clean_title(&reply.content);
        if title.is_empty() {
            return;
        }
        {
            let mut inner = s.lock();
            // A rename while the request was in flight wins.
            if !inner.first_turn() {
                return;
            }
            inner.doc.title.clone_from(&title);
        }
        self.save(s);
        self.publish(&s.id, Event::new("title").field("title", &title));
    }

    /// Points the session at the agent answering now and makes sure its model
    /// has been read. It is the only place a model is read.
    fn ensure_ready(
        &self,
        cancel: &CancellationToken,
        s: &Session,
    ) -> Result<Result<Agent, llm::Error>, crate::Error> {
        let a = self.point(s)?;
        if s.lock().prepared {
            return Ok(Ok(a));
        }
        self.set_state(s, TurnState::Loading);
        let (cancel, _timer) = self.timed(cancel, LOAD_TIMEOUT);
        let back = self.backends.for_agent(&a);
        match self.handle.block_on(back.prepare(&cancel, &a.model)) {
            Ok(ready) => {
                self.apply(s, &a, ready);
                Ok(Ok(a))
            }
            Err(e) => Ok(Err(e)),
        }
    }

    /// Writes what a model answered onto a session, unless it has moved on
    /// since the read began.
    fn apply(&self, s: &Session, a: &Agent, ready: llm::Ready) {
        {
            let mut inner = s.lock();
            if inner.doc.agent != a.id || inner.doc.model != a.model {
                return;
            }
            if ready.n_ctx > 0 {
                inner.doc.n_ctx = ready.n_ctx;
                inner.doc.n_ctx_source = ready.source;
            }
            inner.caps = ready.caps;
            inner.features = ready.features;
            inner.prepared = true;
        }
        self.save(s);
        self.publish_usage(s);
    }

    /// Ends the turn on an error, which stays in the transcript.
    fn fail(&self, s: &Arc<Session>, kind: &str, message: &str, clock: &TurnClock) {
        s.lock().append(crate::brief::failure(kind, message));
        self.set_state(s, TurnState::Failed);
        self.publish_error(&s.id, kind, message);
        self.end_turn(s, TurnState::Idle, "error", 0, clock);
        self.flush_steer(s);
    }

    /// Separates a cancellation, which is a stop, from a failure.
    pub(crate) fn end_with_error(
        &self,
        s: &Arc<Session>,
        e: &llm::Error,
        clock: &TurnClock,
        usage: Option<CallUsage>,
    ) {
        if e.canceled() {
            return self.mark_stopped(s, clock, usage);
        }
        let kind = match e.kind.as_str() {
            "" => "internal",
            kind => kind,
        };
        self.fail(s, kind, &e.message, clock);
    }

    /// Ends the turn on a stop. A call that ran without a reply of its own is
    /// counted on the marker.
    fn mark_stopped(&self, s: &Arc<Session>, clock: &TurnClock, usage: Option<CallUsage>) {
        {
            let mut inner = s.lock();
            let mut marker = crate::brief::status("Stopped".into());
            marker.usage = usage;
            inner.append(marker);
        }
        self.set_state(s, TurnState::Stopped);
        self.save(s);
        self.publish_status(&s.id, "Stopped");
        self.end_turn(s, TurnState::Idle, "stopped", 0, clock);
        self.flush_steer(s);
    }

    /// What this turn spent, over the calls its entries recorded.
    fn turn_card(&self, s: &Session, clock: &TurnClock) -> Option<Meta> {
        let started = clock.started?;
        let inner = s.lock();
        let usage = turn_usage(&inner.doc.entries, turn_start(&inner.doc.entries));
        usage.fields(started.elapsed(), clock.tools, &clock.agent, &clock.model)
    }

    /// Writes the turn's totals on the reply that ended it, publishes them and
    /// returns the session to idle.
    fn end_turn(
        &self,
        s: &Arc<Session>,
        next: TurnState,
        reason: &str,
        iterations: usize,
        clock: &TurnClock,
    ) {
        let card = self.turn_card(s, clock);
        if let Some(card) = &card {
            {
                let mut inner = s.lock();
                let entries = &mut inner.doc.entries;
                if let Some(i) = turn_end(entries, turn_start(entries)) {
                    entries[i].meta.extend(card.clone());
                }
            }
            self.save_soon(s);
        }
        self.finish(s, next, reason, iterations, card);
    }

    /// Publishes done and returns the session to the state a message is
    /// accepted in. The file reaches the disk first.
    pub(crate) fn finish(
        &self,
        s: &Session,
        next: TurnState,
        reason: &str,
        iterations: usize,
        card: Option<Meta>,
    ) {
        self.save(s);
        self.store.drop_partial(&s.id);
        {
            let mut inner = s.lock();
            inner.state = next.clone();
            inner.cancel = None;
            inner.turn_mode = None;
            inner.turn_permissions = None;
        }
        let mut event = Event::new("done")
            .field("finish_reason", reason)
            .field("iterations", &iterations);
        // The card's keys are fixed names, which an event holds as such.
        for (key, value) in card.unwrap_or_default() {
            if let Some(key) = CARD_KEYS.iter().find(|k| **k == key) {
                event = event.field(key, &value);
            }
        }
        self.publish(&s.id, event);
        self.announce(s, &next);
    }

    /// Folds one streamed event into the live reply and publishes it under the
    /// same hold of the lock, which lets a view read both at once.
    fn forward(&self, s: &Session, event: &llm::Event) {
        let mut inner = s.lock();
        if let Some(live) = &mut inner.live {
            live.add(event);
        }
        let out = match event {
            llm::Event::Content(text) => Event::new("delta").field("text", text),
            llm::Event::Reasoning(text) => Event::new("reasoning").field("text", text),
            llm::Event::ToolCall {
                index,
                id,
                name,
                arguments,
            } => Event::new("tool_call")
                .field("index", index)
                .field("id", id)
                .field("name", name)
                .field("arguments", arguments),
            _ => return,
        };
        self.publish(&s.id, out);
        let due = |l: &LiveReply| l.saved.is_none_or(|at| at.elapsed() >= PARTIAL_EVERY);
        if inner.live.as_ref().is_some_and(due) {
            drop(inner);
            self.save_partial(s);
        }
    }

    /// Writes what the turn has streamed so far, which marks it as running. A
    /// harness that is killed reads it back at its next start.
    fn save_partial(&self, s: &Session) {
        let partial = {
            let mut inner = s.lock();
            let mut partial = store::Partial {
                after: inner.doc.entries.last().map_or(0, |e| e.seq),
                ..store::Partial::default()
            };
            if let Some(live) = &mut inner.live {
                partial.content.clone_from(&live.content);
                partial.reasoning.clone_from(&live.reasoning);
                if !live.is_empty() {
                    live.saved = Some(Instant::now());
                }
            }
            partial
        };
        // The reply itself goes on, and its entry is written when it ends.
        let _ = self.store.save_partial(&s.id, &partial);
    }

    /// Names the request about to be sent, when the server can end its
    /// thinking. Each attempt gets an id of its own.
    fn offer_answer_now(&self, s: &Session, back: &Arc<dyn llm::Backend>) -> String {
        let id = {
            let mut inner = s.lock();
            if !inner.features.answer_now {
                return String::new();
            }
            let random = gostd::base32_id::<17>(26).to_ascii_uppercase();
            let id = format!("qh-{random}");
            inner.answer = Some(AnswerTarget {
                back: back.clone(),
                id: id.clone(),
            });
            id
        };
        self.publish(&s.id, Event::new("answer_now").field("available", &true));
        id
    }

    fn withdraw_answer_now(&self, s: &Session) {
        let had = s.lock().answer.take().is_some();
        if had {
            self.publish(&s.id, Event::new("answer_now").field("available", &false));
        }
    }

    /// Sends one request, retrying a failure that says nothing about the
    /// request itself. It answers with what the last attempt spent; a discarded
    /// attempt's record goes on the note saying it was sent again.
    fn request(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        back: &Arc<dyn llm::Backend>,
        request: &mut llm::ChatRequest,
        schemas: i64,
    ) -> (llm::Reply, CallUsage, Ended) {
        let waits = self.retries();
        let mut attempt = 0;
        loop {
            let mut first = None;
            let sent = Instant::now();
            request.request_id = self.offer_answer_now(s, back);
            let cut = cancel.child_token();
            s.lock().cut_stream = Some(cut.clone());
            let (reply, result) = self.handle.block_on(back.chat(&cut, request, &mut |event| {
                if first.is_none() && event.carries_output() {
                    first = Some(Instant::now());
                }
                self.forward(s, &event);
                Ok(())
            }));
            self.withdraw_answer_now(s);
            let cut_for = {
                let mut inner = s.lock();
                inner.cut_stream = None;
                std::mem::take(&mut inner.send_now)
            };
            // An empty reply is usually fixed by a retry, and a chat template
            // may refuse to render one later.
            let empty = result.is_ok()
                && reply.content.is_empty()
                && reply.reasoning.is_empty()
                && reply.tool_calls.is_empty();
            let result = if empty {
                Err(failure(
                    "The model returned an empty reply: send the message again, or check the model server",
                ))
            } else {
                result
            };
            let stopped = result.as_ref().err().is_some_and(llm::Error::canceled);
            let usage = call_usage(&reply, sent, first, schemas, stopped);
            let e = match result {
                Ok(()) => return (reply, usage, Ended::Done),
                Err(e) => e,
            };
            if !cut_for.is_empty() && !cancel.is_cancelled() && stopped {
                return (reply, usage, Ended::Cut(cut_for));
            }
            let retryable = empty
                || matches!(
                    e.kind,
                    ErrorKind::Upstream
                        | ErrorKind::ModelLoading
                        | ErrorKind::Unreachable
                        | ErrorKind::Busy
                );
            if !retryable || attempt >= waits.len() || cancel.is_cancelled() {
                return (reply, usage, Ended::Failed(e));
            }
            let mut wait = waits[attempt];
            if e.retry_after > wait {
                // A server that asks for longer than a turn should hang is
                // left to the reader.
                if e.retry_after > MAX_RETRY_AFTER {
                    return (reply, usage, Ended::Failed(e));
                }
                wait = e.retry_after;
            }
            attempt += 1;
            self.note_retry(s, &e, wait, attempt, waits.len(), usage.clone());
            let slept = self.handle.block_on(async {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => false,
                    () = tokio::time::sleep(wait) => true,
                }
            });
            if !slept {
                return (reply, usage, Ended::Failed(canceled()));
            }
            self.set_state(s, TurnState::Streaming);
        }
    }

    /// Records a failed attempt and drops what it had streamed, so the retry
    /// starts from a clean reply.
    fn note_retry(
        &self,
        s: &Session,
        e: &llm::Error,
        wait: Duration,
        attempt: usize,
        retries: usize,
        usage: CallUsage,
    ) {
        let rounded = Duration::from_millis((wait.as_millis() as u64 + 50) / 100 * 100);
        let text = format!(
            "{}. Trying again in {}, attempt {} of {}",
            e.message.trim_end_matches('.'),
            gostd::time::duration_text(rounded),
            attempt + 1,
            retries + 1
        );
        let drew = {
            let mut inner = s.lock();
            let drew = inner.live.as_ref().is_some_and(|l| !l.is_empty());
            inner.live = Some(LiveReply::new());
            let mut note = crate::brief::status(text.clone());
            note.usage = Some(usage);
            inner.append(note);
            drew
        };
        self.save(s);
        if drew {
            self.publish(&s.id, Event::new("resync"));
        } else {
            self.publish_status(&s.id, &text);
        }
    }

    /// Keeps what a request streamed before it was stopped or failed. A call
    /// cut off midway is dropped, and so is a reply with no text. Returns the
    /// record that found no entry to go on.
    fn keep_partial(&self, s: &Session, usage: CallUsage) -> Option<CallUsage> {
        {
            let mut inner = s.lock();
            let Some(live) = inner.live.take() else {
                return Some(usage);
            };
            let Some(mut entry) = interrupted_reply(live.content, live.reasoning) else {
                return Some(usage);
            };
            entry.usage = Some(usage);
            inner.append(entry);
        }
        self.save(s);
        None
    }

    /// A line of the transcript that says what the harness did.
    fn note(&self, s: &Session, text: &str) {
        s.lock().append(crate::brief::status(text.to_owned()));
        self.save(s);
        self.publish_status(&s.id, text);
    }

    pub(crate) fn run(&self, cancel: &CancellationToken, s: &Arc<Session>) {
        // A turn stopped part way through a run of subagent calls leaves
        // launches nobody will wait on.
        s.lock().launches.clear();
        self.save_partial(s);
        let mut clock = TurnClock {
            started: Some(Instant::now()),
            ..TurnClock::default()
        };
        let a = match self.ensure_ready(cancel, s) {
            Ok(Ok(a)) => a,
            Ok(Err(e)) => return self.end_with_error(s, &e, &clock, None),
            Err(e) => return self.fail(s, "internal", &e.message, &clock),
        };
        clock.agent.clone_from(&a.name);
        clock.model.clone_from(&a.model);
        let mut cfg = self.cfg.config();
        let (project, routine_mode, caps) = {
            let inner = s.lock();
            (
                inner.doc.project.clone(),
                inner.doc.routine_mode.clone(),
                inner.caps.clone(),
            )
        };
        if !routine_mode.as_str().is_empty() {
            cfg.mode = routine_mode;
        }
        {
            let mut inner = s.lock();
            if let Some(granted) = &inner.granted {
                cfg.mode = narrower(cfg.mode, granted.clone());
            }
            inner.turn_permissions = Some(cfg.mode.clone());
        }
        // The agent, the settings and the capabilities hold for the whole turn,
        // since all of them shape the prompt the server has cached.
        let mut brief = self.brief_for(cancel, s, &cfg);
        s.lock().turn_mode = Some(brief.offer.mode.clone());
        let back = self.backends.for_agent(&a);
        // A subagent is filed under its task, so nothing is spent on a name.
        if s.parent.is_empty() {
            self.title_session(cancel, s, &back, &a, &brief, caps.clone());
        }
        self.estimate_base(s, &a, &brief);
        let runner = match self.runner(s, &project, &cfg, &brief) {
            Ok(runner) => runner,
            Err(e) => return self.fail(s, "internal", &e, &clock),
        };
        let mut turn = Turn {
            cfg,
            a,
            runner,
            calls: 0,
            seen: Repeats::default(),
            clock,
        };
        self.steps(cancel, s, &back, &mut brief, &mut turn, caps);
    }

    fn runner(
        &self,
        s: &Session,
        project: &str,
        cfg: &Config,
        brief: &Brief,
    ) -> Result<tools::Runner, String> {
        let mut runner = tools::Runner::new(project, cfg)?;
        runner.hide(&self.cfg.paths().home);
        runner.seen = Some(s.seen.clone());
        runner.spill_to(&self.store.spill_dir(&s.id));
        runner.mcp = self
            .mcp
            .get()
            .map(|m| m.clone() as Arc<dyn tools::McpCaller>);
        runner.mcp_tools = mcp_table(&brief.offer);
        // A provider that fails to build leaves the tool to say it is not set up.
        if cfg.search.enabled()
            && let Some(account) = cfg.search.account()
        {
            runner.search = self
                .searches
                .provider(&account.name, &account.url, &account.key);
        }
        Ok(runner)
    }

    fn steps(
        &self,
        cancel: &CancellationToken,
        s: &Arc<Session>,
        back: &Arc<dyn llm::Backend>,
        brief: &mut Brief,
        turn: &mut Turn,
        caps: llm::Caps,
    ) {
        // Zero is no budget, so only Stop ends a runaway turn.
        let budget = turn.cfg.max_tool_calls;
        // The note on a spent budget is written once, and a model that calls
        // tools again after being refused ends the turn.
        let (mut noted, mut refused) = (false, false);
        // Set while a request found too long has been compacted and sent again
        // without an answer yet.
        let mut overflowed = false;
        let mut carried = Carry::default();
        // Holds the rest of the queue back for one pass, after one message was
        // sent ahead of it.
        let mut skip_absorb = false;
        let mut iteration = 0;
        loop {
            self.set_state(s, TurnState::Preflight);
            // Before the context is measured, so a large message compacts.
            if std::mem::take(&mut skip_absorb) {
            } else if self.absorb(s, "") {
                turn.seen.reset();
            }

            let (fill, n_ctx, enough) = {
                let inner = s.lock();
                (
                    inner.compute_fill(),
                    turn.a.window(inner.doc.n_ctx, &inner.doc.n_ctx_source).0,
                    inner.compactable(),
                )
            };
            // A window nothing reported is no limit.
            if n_ctx > 0
                && fill as f64 >= compact_limit(n_ctx, turn.cfg.compact_at, turn.a.max_tokens)
                && enough
            {
                self.set_state(s, TurnState::Compacting);
                if let Err(e) = self.summarise(cancel, s, back, &turn.a, brief, caps.clone(), true)
                {
                    return self.end_with_error(s, &e, &turn.clock, None);
                }
            }

            // A spent budget refuses further calls, so the turn ends on an
            // answer. The tools stay, since dropping them would miss the cache.
            let spent = budget > 0 && turn.calls >= budget;
            if spent && !noted {
                let text = format!(
                    "Tool call limit reached after {} calls: further calls are refused and the model was asked to answer",
                    turn.calls
                );
                self.note(s, &text);
                noted = true;
            }

            self.set_state(s, TurnState::Streaming);
            let messages = self.messages(s, &turn.a, brief);
            let mut request = request_for(
                &turn.a,
                messages,
                tools::schemas(&brief.offer),
                caps.clone(),
            );
            request.session.clone_from(&s.id);
            if let Some(max) = turn.a.max_tokens {
                request.max_tokens = max;
            }
            s.lock().live = Some(LiveReply::new());
            let schemas = self.schema_tokens(s);

            let (reply, usage, ended) = self.request(cancel, s, back, &mut request, schemas);
            match ended {
                Ended::Done => overflowed = false,
                Ended::Cut(steer) => {
                    self.keep_partial(s, usage);
                    self.absorb(s, &steer);
                    turn.seen.reset();
                    skip_absorb = true;
                    iteration += 1;
                    continue;
                }
                Ended::Failed(e) => {
                    let bad = e.kind == ErrorKind::BadRequest;
                    // The fill is an estimate, so a window can be overrun
                    // before the threshold. Compacting recovers once.
                    if e.kind == ErrorKind::ContextOverflow && !overflowed && s.lock().compactable()
                    {
                        overflowed = true;
                        s.lock().live = None;
                        self.set_state(s, TurnState::Compacting);
                        if let Err(e) =
                            self.summarise(cancel, s, back, &turn.a, brief, caps.clone(), false)
                        {
                            return self.end_with_error(s, &e, &turn.clock, None);
                        }
                        iteration += 1;
                        continue;
                    }
                    // A server that will not take a picture refuses the whole
                    // request, so the newest ones become errors in their results.
                    if bad && self.refuse_images(s, &e) {
                        s.lock().live = None;
                        iteration += 1;
                        continue;
                    }
                    if bad {
                        self.refuse_media(s, &e);
                    }
                    let usage = self.keep_partial(s, usage);
                    return self.end_with_error(s, &e, &turn.clock, usage);
                }
            }
            if reply.dropped > 0 {
                let message = format!(
                    "The model server sent {} frames that could not be read: some output was lost",
                    reply.dropped
                );
                self.publish_error(&s.id, "malformed", &message);
            }

            {
                let mut inner = s.lock();
                inner.append(Entry {
                    kind: "assistant".into(),
                    role: "assistant".into(),
                    content: reply.content.clone(),
                    reasoning: reply.reasoning.clone(),
                    tool_calls: reply.tool_calls.clone(),
                    replay: reply.replay.clone(),
                    meta: outcome_meta(&reply),
                    usage: Some(usage),
                    in_context: true,
                    visible: true,
                    ..Entry::default()
                });
                inner.live = None;
            }
            self.save_soon(s);
            self.publish_usage(s);

            if reply.tool_calls.is_empty() {
                // A turn the model meant to continue reads as a finished one,
                // so the transcript says the call was never run.
                if llm::unparsed_tool_call(&reply.content) {
                    self.note(
                        s,
                        "The answer carries a tool call the model server did not parse: nothing was run and the turn ended",
                    );
                }
                // A message that landed meanwhile makes this the middle of
                // the turn.
                if self.absorb(s, "") {
                    turn.seen.reset();
                    iteration += 1;
                    continue;
                }
                if !cancel.is_cancelled()
                    && self.carry_on(s, &reply, &brief.offer.mode, &mut carried)
                {
                    iteration += 1;
                    continue;
                }
                self.set_state(s, TurnState::Final);
                self.end_turn(
                    s,
                    TurnState::Idle,
                    &reply.finish_reason,
                    iteration + 1,
                    &turn.clock,
                );
                // One that landed since the check above has no turn to join.
                self.flush_steer(s);
                return;
            }

            if spent {
                self.refuse_calls(s, &reply.tool_calls);
                if refused {
                    self.set_state(s, TurnState::Final);
                    self.end_turn(s, TurnState::Idle, "tool_limit", iteration + 1, &turn.clock);
                    self.flush_steer(s);
                    return;
                }
                refused = true;
                iteration += 1;
                continue;
            }

            if !self.run_calls(cancel, s, brief, turn, &reply.tool_calls) {
                return;
            }

            // An approved plan turns the rest of the turn into its execution,
            // with execute's tools and a fresh budget.
            if self.take_approval(s) {
                *brief = self.brief_for(cancel, s, &turn.cfg);
                s.lock().turn_mode = Some(brief.offer.mode.clone());
                turn.runner.mcp_tools = mcp_table(&brief.offer);
                turn.calls = 0;
                self.estimate_base(s, &turn.a, brief);
            }
            iteration += 1;
        }
    }

    /// Runs the calls of one reply in order. False when the turn was stopped.
    fn run_calls(
        &self,
        cancel: &CancellationToken,
        s: &Arc<Session>,
        brief: &Brief,
        turn: &mut Turn,
        calls: &[ToolCall],
    ) -> bool {
        let mut i = 0;
        while i < calls.len() {
            let call = &calls[i];
            // Calls that only read and need no card run at the same time.
            let records = self.read_run(s, turn, &brief.offer, &calls[i..]);
            if records.len() > 1 {
                let run = records.len();
                turn.calls += run as i64;
                self.run_reads(
                    cancel,
                    s,
                    turn,
                    &brief.offer,
                    &calls[i..i + run],
                    records,
                    i,
                );
                i += run;
                if cancel.is_cancelled() {
                    self.mark_stopped(s, &turn.clock, None);
                    return false;
                }
                continue;
            }
            let index = i;
            i += 1;
            turn.calls += 1;
            // A tool this turn did not send is answered here, so a subagent or
            // a routine cannot call what its request left out.
            let record = permission_record(call);
            if let Some(entry) = self.reject(s, &turn.cfg, brief, call, &record) {
                self.save_soon(s);
                self.publish_output(s, index, call, &entry);
                continue;
            }
            let Ok(mut record) = record else {
                continue;
            };
            let note = turn.seen.see(call);
            let decided = self.decide(
                cancel,
                s,
                &turn.cfg,
                &turn.a,
                &turn.runner,
                call,
                &mut record,
            );
            let Some(decision) = decided else {
                self.stop_with(s, call, record, &turn.clock);
                return false;
            };
            self.set_state(s, TurnState::Executing);
            if decision.kind != DecisionKind::Deny {
                self.publish_started(s, &turn.runner, call, index);
                self.mark_started(s, call);
                if call.function.name == "subagent" && brief.offer.agents {
                    self.prelaunch(s, &calls[index..]);
                }
            }
            let began = Instant::now();
            let out = self.run_tool(cancel, s, &turn.runner, call, &decision);
            let entry = self.append_tool(s, call, Some(record), out, &note, Some(&brief.offer));
            turn.clock.tools += began.elapsed();
            self.save_soon(s);
            self.publish_output(s, index, call, &entry);
            if cancel.is_cancelled() {
                self.mark_stopped(s, &turn.clock, None);
                return false;
            }
        }
        true
    }

    /// Records the call a stop left unanswered, so the reply keeps its pair.
    fn stop_with(
        &self,
        s: &Arc<Session>,
        call: &ToolCall,
        record: PermissionRecord,
        clock: &TurnClock,
    ) {
        let out = Produced {
            content: prompts::tool_stopped().into(),
            ..Produced::default()
        };
        self.append_tool(s, call, Some(record), out, "", None);
        self.save(s);
        self.mark_stopped(s, clock, None);
    }

    /// The records of the consecutive reads that can start without a card.
    fn read_run(
        &self,
        s: &Session,
        turn: &Turn,
        offer: &tools::Offer,
        calls: &[ToolCall],
    ) -> Vec<PermissionRecord> {
        let project = s.lock().doc.project.clone();
        let mut records = Vec::new();
        for call in calls {
            let name = call.function.name.as_str();
            if !reads_only(offer, name) || !offer.in_mode(name) || withheld(offer, name) {
                break;
            }
            let Ok(mut record) = permission_record(call) else {
                break;
            };
            if !self.auto_allow(&project, &turn.runner, &turn.cfg.mode, &mut record) {
                break;
            }
            records.push(record);
        }
        records
    }

    /// Runs calls that only read at the same time, and appends their results in
    /// the order the model made them.
    #[allow(clippy::too_many_arguments)]
    fn run_reads(
        &self,
        cancel: &CancellationToken,
        s: &Arc<Session>,
        turn: &mut Turn,
        offer: &tools::Offer,
        calls: &[ToolCall],
        records: Vec<PermissionRecord>,
        first: usize,
    ) {
        let mut notes = Vec::with_capacity(calls.len());
        for (k, call) in calls.iter().enumerate() {
            notes.push(turn.seen.see(call));
            self.publish_started(s, &turn.runner, call, first + k);
        }
        self.set_state(s, TurnState::Executing);
        let began = Instant::now();
        let runner = &turn.runner;
        let outs: Vec<Produced> = std::thread::scope(|scope| {
            let running: Vec<_> = calls
                .iter()
                .map(|call| {
                    scope.spawn(move || self.run_tool(cancel, s, runner, call, &Decision::once()))
                })
                .collect();
            running
                .into_iter()
                .map(|t| {
                    t.join()
                        .unwrap_or_else(|_| Produced::failed(prompts::tool_crashed().into()))
                })
                .collect()
        });
        turn.clock.tools += began.elapsed();
        for (k, ((call, record), out)) in calls.iter().zip(records).zip(outs).enumerate() {
            let entry = self.append_tool(s, call, Some(record), out, &notes[k], Some(offer));
            self.save_soon(s);
            self.publish_output(s, first + k, call, &entry);
        }
    }
}

/// What one turn holds from its first request to its last.
struct Turn {
    cfg: Config,
    a: Agent,
    runner: tools::Runner,
    /// The tool calls made against the budget.
    calls: i64,
    seen: Repeats,
    clock: TurnClock,
}

/// The names a turn's card may hold.
const CARD_KEYS: [&str; 16] = [
    "tokens",
    "input_tokens",
    "ms",
    "llm_ms",
    "gen_ms",
    "first_ms",
    "tool_ms",
    "tok_per_s",
    "requests",
    "per_request",
    "window_tokens",
    "cached_tokens",
    "unrecorded",
    "stopped",
    "agent",
    "model",
];

/// The turn's MCP tools by the name each is sent under.
fn mcp_table(offer: &tools::Offer) -> std::collections::HashMap<String, mcp_types::Offered> {
    offer
        .mcp
        .iter()
        .map(|t| (t.wire.clone(), t.clone()))
        .collect()
}

/// The one of two permission modes that lets less run unasked.
fn narrower(a: Mode, b: Mode) -> Mode {
    let rank = |m: &Mode| match m {
        Mode::Full => 2,
        Mode::Allowlist => 1,
        _ => 0,
    };
    if rank(&b) < rank(&a) { b } else { a }
}
