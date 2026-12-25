//! The engine owns every live session: messages in, the queue behind a running
//! turn, and what is done to a session from outside one.

use crate::ask::Asker;
use crate::error as err;
use crate::procs::Registry;
use crate::session::{Meta, NOTICE_KEYS, Sender, Session, Steer, flag, meta};
use crate::todos::tally_todos;
use crate::{Backends, Error, Event, McpServers, Publisher, Searches, Sent, TurnState};
use config::{Agent, Config, Toolset};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};
use store::{Attachment, Entry};
use tokio_util::sync::CancellationToken;

/// What the engine runs on.
pub struct Services {
    /// Cancelled when the harness shuts down, which ends every turn.
    pub shutdown: CancellationToken,
    pub handle: tokio::runtime::Handle,
    pub config: Arc<config::Store>,
    pub sessions: Arc<store::Sessions>,
    pub files: Arc<store::Files>,
    pub backends: Arc<dyn Backends>,
    pub searches: Arc<dyn Searches>,
    pub broker: Arc<perms::Broker>,
    pub publisher: Arc<dyn Publisher>,
}

/// Owns every live session and dispatches turns. Its methods block on disk and
/// on the model server, so none is called from an async worker.
pub struct Engine {
    me: Weak<Engine>,
    pub(crate) shutdown: CancellationToken,
    pub(crate) handle: tokio::runtime::Handle,
    pub(crate) cfg: Arc<config::Store>,
    pub(crate) store: Arc<store::Sessions>,
    pub(crate) files: Arc<store::Files>,
    pub(crate) backends: Arc<dyn Backends>,
    pub(crate) searches: Arc<dyn Searches>,
    pub(crate) broker: Arc<perms::Broker>,
    hub: Arc<dyn Publisher>,
    pub(crate) asks: Asker,
    pub(crate) procs: Arc<Registry>,
    pub(crate) mcp: OnceLock<Arc<dyn McpServers>>,
    pub(crate) routines: OnceLock<Arc<routines::Store>>,
    /// The wait before each retry of a request that failed for a reason that
    /// says nothing about the request itself.
    retry: Mutex<Vec<Duration>>,
    live: Mutex<HashMap<String, Arc<Session>>>,
    /// The threads still running a turn or a write.
    working: (Mutex<usize>, Condvar),
}

impl Engine {
    pub fn new(with: Services) -> Arc<Engine> {
        Arc::new_cyclic(|me: &Weak<Engine>| Engine {
            me: me.clone(),
            procs: Registry::new(me.clone(), with.handle.clone()),
            shutdown: with.shutdown,
            handle: with.handle,
            cfg: with.config,
            store: with.sessions,
            files: with.files,
            backends: with.backends,
            searches: with.searches,
            broker: with.broker,
            hub: with.publisher,
            asks: Asker::default(),
            mcp: OnceLock::new(),
            routines: OnceLock::new(),
            retry: Mutex::new(
                [500, 1000, 2000, 4000, 8000]
                    .map(Duration::from_millis)
                    .into(),
            ),
            live: Mutex::default(),
            working: (Mutex::new(0), Condvar::new()),
        })
    }

    /// The MCP servers to offer. It is called once, before the first turn.
    pub fn set_mcp(&self, mcp: Arc<dyn McpServers>) {
        let _ = self.mcp.set(mcp);
    }

    /// Where the schedule tool saves.
    pub fn set_routines(&self, routines: Arc<routines::Store>) {
        let _ = self.routines.set(routines);
    }

    /// Replaces the waits between retries.
    pub fn set_retry(&self, waits: Vec<Duration>) {
        *self.retry.lock().unwrap_or_else(PoisonError::into_inner) = waits;
    }

    pub(crate) fn retries(&self) -> Vec<Duration> {
        self.retry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn arc(&self) -> Arc<Engine> {
        // Every method is called through the Arc that `new` returned.
        self.me
            .upgrade()
            .expect("the engine is held while it is called")
    }

    /// Runs on a thread of its own, which `wait` waits for.
    pub(crate) fn spawn(&self, work: impl FnOnce() + Send + 'static) {
        struct Done(Arc<Engine>);
        impl Drop for Done {
            fn drop(&mut self) {
                let (count, ended) = &self.0.working;
                *count.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
                ended.notify_all();
            }
        }
        *self
            .working
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner) += 1;
        let done = Done(self.arc());
        std::thread::spawn(move || {
            let _done = done;
            work();
        });
    }

    pub(crate) fn publish(&self, session: &str, event: Event) {
        self.hub.publish(session, event);
    }

    pub(crate) fn publish_error(&self, session: &str, kind: &str, message: &str) {
        let event = Event::new("error")
            .field("kind", kind)
            .field("message", message);
        self.publish(session, event);
    }

    pub(crate) fn publish_status(&self, session: &str, content: &str) {
        let event = Event::new("status_entry").field("content", content);
        self.publish(session, event);
    }

    /// Records the state and tells the app. A state the session is already
    /// in is not published again.
    pub(crate) fn set_state(&self, s: &Session, state: TurnState) {
        {
            let mut inner = s.lock();
            if inner.state == state {
                return;
            }
            inner.state = state.clone();
        }
        self.announce(s, &state);
    }

    /// Publishes a state to the session's own stream and, for a subagent run,
    /// to the launcher watching it.
    pub(crate) fn announce(&self, s: &Session, state: &TurnState) {
        let name = state.as_str();
        self.publish(&s.id, Event::new("status").field("state", name));
        let parent = s.parent.as_str();
        if parent.is_empty() {
            return;
        }
        let (fill, announced) = {
            let inner = s.lock();
            (inner.compute_fill(), inner.announced.clone())
        };
        let child = Event::new("child")
            .field("session", &s.id)
            .field("state", name)
            .field("fill", &fill);
        self.publish(parent, child);
        // A subagent's card is drawn in its launcher, which the session list
        // shows as waiting on a person while the card is open.
        let listed = |state: &TurnState| Event::new("listed").field("state", state.as_str());
        if *state == TurnState::Deciding {
            self.publish(parent, listed(&TurnState::Deciding));
        } else if announced == TurnState::Deciding
            && let Ok(p) = self.session(parent)
        {
            self.publish(parent, listed(&p.state()));
        }
        s.lock().announced = state.clone();
    }

    fn live(&self) -> MutexGuard<'_, HashMap<String, Arc<Session>>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn live_sessions(&self) -> Vec<Arc<Session>> {
        self.live().values().cloned().collect()
    }

    pub(crate) fn held(&self, id: &str) -> Option<Arc<Session>> {
        self.live().get(id).cloned()
    }

    /// Drops a session from memory and leaves its file, as a restart would.
    #[cfg(test)]
    pub(crate) fn release(&self, id: &str) {
        self.live().remove(id);
    }

    pub(crate) fn hold(&self, s: Session) -> Arc<Session> {
        let s = Arc::new(s);
        self.live().insert(s.id.clone(), s.clone());
        s
    }

    /// The live session with an id, read from its file the first time, so
    /// there is only ever one for an id.
    pub(crate) fn session(&self, id: &str) -> Result<Arc<Session>, Error> {
        if let Some(s) = self.held(id) {
            return Ok(s);
        }
        let doc = self.store.load(id).map_err(|_| err::not_found())?;
        let s = Session::new(doc);
        // A session read from disk runs nothing, so what is unfinished was cut
        // off by a harness that stopped.
        let repaired = s.lock().close_interrupted(self.store.partial(id));
        let s = {
            let mut live = self.live();
            if let Some(held) = live.get(id) {
                return Ok(held.clone());
            }
            let s = Arc::new(s);
            live.insert(id.to_owned(), s.clone());
            s
        };
        if repaired {
            self.save(&s);
            self.store.drop_partial(id);
        }
        Ok(s)
    }

    /// Starts a session in a project the user has added, on the agent answering
    /// now. Nothing is read from the model server.
    pub(crate) fn start_session(&self, project: &str) -> Result<Arc<Session>, Error> {
        if !self.cfg.has_project(project) {
            return Err(err::no_project());
        }
        let a = self.active()?;
        let cfg = self.cfg.config();
        let mut doc = new_session(project, &a, cfg.toolset.clone());
        if cfg.toolset == Toolset::Custom {
            doc.tools = cfg.tools;
        }
        let s = self.hold(Session::new(doc));
        self.save(&s);
        Ok(s)
    }

    /// Resolves a session and marks its model unread. A turn under way is left
    /// alone, since it has the model it is talking to.
    pub(crate) fn reopen(&self, id: &str) -> Result<Arc<Session>, Error> {
        let s = self.session(id)?;
        {
            let mut inner = s.lock();
            if inner.state == TurnState::Idle {
                inner.prepared = false;
            }
        }
        Ok(s)
    }

    /// What a session is doing, without reading one back from disk.
    pub(crate) fn state_held(&self, id: &str) -> TurnState {
        self.held(id).map_or(TurnState::Idle, |s| s.state())
    }

    /// Every session that is not idle and what it is doing.
    pub(crate) fn busy_states(&self) -> BTreeMap<String, TurnState> {
        let held = self.live_sessions();
        let mut out = BTreeMap::new();
        for s in &held {
            let state = s.state();
            if state != TurnState::Idle {
                out.insert(s.id.clone(), state);
            }
        }
        for s in &held {
            if !s.parent.is_empty() && out.get(&s.id) == Some(&TurnState::Deciding) {
                out.insert(s.parent.clone(), TurnState::Deciding);
            }
        }
        out
    }

    /// The agent every session answers with, checked before it is used.
    pub(crate) fn active(&self) -> Result<Agent, Error> {
        let cfg = self.cfg.config();
        let Some(a) = cfg.agent() else {
            return Err(no_agent(&cfg));
        };
        usable(a)?;
        Ok(a.clone())
    }

    /// Starts a turn with the message, or queues it against the one running.
    /// Attached files are read here, so one that cannot be read refuses the
    /// message.
    pub(crate) fn send_message_in(
        &self,
        id: &str,
        text: &str,
        files: &[String],
    ) -> Result<Sent, Error> {
        if gostd::trim(text).is_empty() && files.is_empty() {
            return Err(err::empty_text());
        }
        let s = self.session(id)?;
        let attachments = self.read_attachments(&s, files)?;
        self.deliver(&s, Sender::default(), text, attachments, Meta::new())
    }

    /// Every path that delivers a message goes through here, so a turn that
    /// starts in between queues the message rather than refusing it.
    pub(crate) fn deliver(
        &self,
        s: &Arc<Session>,
        from: Sender,
        text: &str,
        attachments: Vec<Attachment>,
        extra: Meta,
    ) -> Result<Sent, Error> {
        let report =
            !from.session.is_empty() && self.held(&from.session).is_some_and(|c| c.parent == s.id);
        let notice = NOTICE_KEYS.iter().any(|k| extra.contains_key(*k));
        // Only the person's own message has no name.
        let plan_only = from.name.is_empty().then_some(false);
        self.deliver_as(
            s,
            from,
            text,
            attachments,
            extra,
            report || notice,
            plan_only,
        )
    }

    /// `deliver` for a message whose kind is already known. An automatic one to
    /// a session the user stopped is appended and starts no turn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn deliver_as(
        &self,
        s: &Arc<Session>,
        from: Sender,
        text: &str,
        attachments: Vec<Attachment>,
        extra: Meta,
        automatic: bool,
        plan_only: Option<bool>,
    ) -> Result<Sent, Error> {
        let named = !from.name.is_empty();
        let (entry, cancel) = {
            let mut inner = s.lock();
            if inner.gone {
                return Err(err::not_found());
            }
            if inner.state != TurnState::Idle {
                inner
                    .queue(from, text, attachments, extra)
                    .map_err(err::invalid)?;
                if let Some(queued) = inner.steers.last_mut() {
                    queued.automatic = automatic;
                    queued.plan_only = plan_only;
                }
                self.publish(&s.id, queued(&inner.steers));
                return Ok(Sent {
                    queued: true,
                    seq: 0,
                    steers: inner.steers.iter().map(steer_view).collect(),
                });
            }
            if inner.doc.entries.is_empty() {
                self.load_memory(s, &mut inner);
            }
            // Read under the lock a stop takes, so one racing with this either
            // holds the message or cancels the turn it starts.
            let cancel = (!(automatic && inner.stopped)).then(|| {
                inner.stopped = false;
                inner.state = TurnState::Preflight;
                let cancel = self.shutdown.child_token();
                inner.cancel = Some(cancel.clone());
                cancel
            });
            inner.plan_only = plan_only.unwrap_or(inner.plan_only);
            let mut carried = meta([("mode", json!(inner.mode().as_str()))]);
            carried.extend(extra);
            let at = inner.append(Entry {
                kind: "user".into(),
                role: "user".into(),
                content: text.to_owned(),
                from: from.name,
                from_session: from.session,
                attachments,
                in_context: true,
                visible: true,
                meta: carried,
                ..Entry::default()
            });
            if inner.doc.title.is_empty() {
                inner.doc.title = store::title(text);
            }
            (inner.doc.entries[at].clone(), cancel)
        };
        self.save(s);
        // A message from another agent was typed into no composer, so nothing
        // has drawn it.
        if named {
            self.publish_message(&s.id, &entry);
        }
        if let Some(cancel) = cancel {
            self.announce(s, &TurnState::Preflight);
            self.start_turn(s, cancel);
        }
        Ok(Sent {
            queued: false,
            seq: entry.seq,
            steers: Vec::new(),
        })
    }

    /// Gives a conversation the saved notes. A subagent gets none, and notes
    /// that cannot be read leave what is held.
    pub(crate) fn load_memory(&self, s: &Session, inner: &mut crate::session::Inner) {
        if !s.parent.is_empty() {
            return;
        }
        if let Ok(notes) = self.cfg.memory() {
            inner.doc.memory = notes;
        }
    }

    /// Appends the queued messages, or only the one named, as one entry, so the
    /// turn carries on with it in the history.
    pub(crate) fn absorb(&self, s: &Session, only: &str) -> bool {
        let entry = {
            let mut inner = s.lock();
            let Some(held) = inner.take_steers(only) else {
                return false;
            };
            // A limited turn under way stays in plan mode, so lifting the limit
            // shows from the next turn.
            let limited = inner.plan_only && inner.turn_mode == Some(config::WorkMode::Plan);
            inner.plan_only = held.plan_only.unwrap_or(inner.plan_only);
            let mode = if limited {
                config::WorkMode::Plan
            } else {
                inner.mode()
            };
            let mut carried = meta([("mode", json!(mode.as_str())), ("steer", Value::Bool(true))]);
            carried.extend(held.meta);
            let at = inner.append(Entry {
                kind: "user".into(),
                role: "user".into(),
                content: held.text,
                from: held.from.name,
                from_session: held.from.session,
                attachments: held.attachments,
                in_context: true,
                visible: true,
                meta: carried,
                ..Entry::default()
            });
            // Published under the lock, before another message can join.
            self.publish(&s.id, queued(&inner.steers));
            inner.doc.entries[at].clone()
        };
        self.save(s);
        self.publish_message(&s.id, &entry);
        true
    }

    /// Replaces the text of a queued message. Its attachments stay.
    pub(crate) fn change_steer(&self, id: &str, steer: &str, text: &str) -> Result<(), Error> {
        let s = self.session(id)?;
        let mut inner = s.lock();
        let found = inner.steers.iter_mut().find(|st| st.id == steer);
        let Some(found) = found else {
            return Err(err::steer_gone());
        };
        if gostd::trim(text).is_empty() && found.attachments.is_empty() {
            return Err(err::empty_text());
        }
        text.clone_into(&mut found.text);
        self.publish(&s.id, queued(&inner.steers));
        Ok(())
    }

    /// Removes a queued message and the stored copies of its files. The notice
    /// names what is still on disk, and is empty when nothing is.
    pub(crate) fn remove_steer(&self, id: &str, steer: &str) -> Result<String, Error> {
        let s = self.session(id)?;
        let gone = {
            let mut inner = s.lock();
            let Some(at) = inner.steers.iter().position(|st| st.id == steer) else {
                return Err(err::steer_gone());
            };
            let gone = inner.steers.remove(at);
            self.publish(&s.id, queued(&inner.steers));
            gone
        };
        let ids = gone.attachments.into_iter().map(|a| a.file);
        let ids: Vec<String> = ids.filter(|f| !f.is_empty()).collect();
        let (aside, stuck) = self.files.discard(&ids);
        if aside.is_empty() && stuck.is_empty() {
            return Ok(String::new());
        }
        let mut notice =
            String::from("The message was deleted, but some of its files are still on disk.");
        if !aside.is_empty() {
            notice += " The harness will retry deleting these at startup: ";
            notice += &aside.join(", ");
            notice.push('.');
        }
        if !stuck.is_empty() {
            notice += " Check the permissions on the attachments folder and delete these by hand: ";
            notice += &stuck.join(", ");
            notice.push('.');
        }
        Ok(notice)
    }

    /// Delivers one queued message without waiting for the step in hand. A
    /// reply still being written is cut where it stands. A command or subagent
    /// that is running is never interrupted. True when a reply was cut.
    pub(crate) fn cut_for(&self, id: &str, steer: &str) -> Result<bool, Error> {
        let s = self.session(id)?;
        let mut inner = s.lock();
        let Some(found) = inner.steers.iter().find(|st| st.id == steer) else {
            return Err(err::steer_gone());
        };
        let held = inner.held_back(found);
        let Some(cut) = inner.cut_stream.clone().filter(|_| !held) else {
            return Ok(false);
        };
        steer.clone_into(&mut inner.send_now);
        cut.cancel();
        Ok(true)
    }

    /// Draws a message the app has not drawn for itself.
    pub(crate) fn publish_message(&self, session: &str, entry: &Entry) {
        let mut event = Event::new("message")
            .field("entry", &entry.seq)
            .field("text", &entry.content)
            .field("from", &entry.from)
            .field("attachments", &attachment_fields(&entry.attachments))
            .field("steer", &flag(entry, "steer"));
        // A notice is drawn as a row for each process or subagent it reports.
        for key in NOTICE_KEYS {
            if let Some(records) = entry.meta.get(key) {
                event = event.field(key, records);
            }
        }
        self.publish(session, event);
    }

    /// Sends the messages the turn ended without picking up.
    pub(crate) fn flush_steer(&self, s: &Arc<Session>) {
        // One that starts no turn leaves the rest to be sent after it.
        while self.flush_next(s) {}
    }

    /// Sends the next waiting message, and says whether more are waiting on a
    /// session still idle.
    fn flush_next(&self, s: &Arc<Session>) -> bool {
        let held = {
            let mut inner = s.lock();
            // A turn that started since picks the queue up itself.
            if inner.state != TurnState::Idle {
                return false;
            }
            let Some(held) = inner.take_next() else {
                return false;
            };
            self.publish(&s.id, queued(&inner.steers));
            held
        };
        let sent = self.deliver_as(
            s,
            held.from.clone(),
            &held.text,
            held.attachments.clone(),
            held.meta,
            held.automatic,
            held.plan_only,
        );
        match sent {
            Err(e) => self.publish_error(&s.id, "internal", &e.message),
            // A message from the person is on the page as a queue entry, so
            // this draws its bubble now that the queue has let go of it.
            Ok(sent) if !sent.queued && held.from.name.is_empty() => {
                let entry = Entry {
                    seq: sent.seq,
                    content: held.text,
                    attachments: held.attachments,
                    ..Entry::default()
                };
                self.publish_message(&s.id, &entry);
            }
            Ok(_) => {}
        }
        let inner = s.lock();
        inner.state == TurnState::Idle && !inner.steers.is_empty()
    }

    /// Replaces the last message and runs its turn again, returning the number
    /// of the entry that replaced it. No text sends the message as it stands.
    pub(crate) fn send_again(&self, id: &str, seq: i64, text: Option<&str>) -> Result<i64, Error> {
        let s = self.session(id)?;
        let (replaced, cancel) = {
            let mut inner = s.lock();
            if inner.state != TurnState::Idle {
                return Err(err::busy());
            }
            let last = inner.last_user_entry();
            let Some(i) = last.filter(|&i| inner.doc.entries[i].seq == seq) else {
                return Err(err::not_last());
            };
            let previous = inner.doc.entries[i].clone();
            let (mut content, mut edited) = (previous.content, previous.edited);
            if let Some(text) = text
                && text != content
            {
                (content, edited) = (text.to_owned(), true);
            }
            if gostd::trim(&content).is_empty() && previous.attachments.is_empty() {
                return Err(err::empty_text());
            }
            inner.rewind_to(i);
            let at = inner.append(Entry {
                kind: "user".into(),
                role: "user".into(),
                content: content.clone(),
                attachments: previous.attachments,
                edited,
                in_context: true,
                visible: true,
                ..Entry::default()
            });
            // A session takes its name from its opening message.
            if inner.first_turn() {
                inner.doc.title = store::title(&content);
            }
            inner.stopped = false;
            inner.plan_only = false;
            inner.state = TurnState::Preflight;
            let cancel = self.shutdown.child_token();
            inner.cancel = Some(cancel.clone());
            (inner.doc.entries[at].seq, cancel)
        };
        self.save(&s);
        self.publish(&s.id, Event::new("resync"));
        self.announce(&s, &TurnState::Preflight);
        self.start_turn(&s, cancel);
        Ok(replaced)
    }

    /// Runs one turn on a thread of its own. The session is already in
    /// preflight with its token set. A finished list of steps is cleared first.
    fn start_turn(&self, s: &Arc<Session>, cancel: CancellationToken) {
        let finished = {
            let mut inner = s.lock();
            let (done, _) = tally_todos(&inner.doc.todos);
            let finished = !inner.doc.todos.is_empty() && done == inner.doc.todos.len();
            if finished {
                inner.doc.todos.clear();
            }
            finished
        };
        if finished {
            self.publish_todos(&s.id, &[]);
        }
        let (engine, s) = (self.arc(), s.clone());
        self.spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| {
                engine.run(&cancel, &s);
                if !s.parent.is_empty() {
                    engine.report(&s, None);
                }
            });
            if std::panic::catch_unwind(run).is_err() {
                engine.abandon(&s);
            }
        });
    }

    /// Leaves a session whose turn failed in the harness itself ready for the
    /// next message, with every call answered and a launcher told.
    fn abandon(&self, s: &Arc<Session>) {
        let cancel = {
            let mut inner = s.lock();
            inner.state = TurnState::Failed;
            inner.live = None;
            inner.close_interrupted(None);
            inner.cancel.clone()
        };
        if let Some(cancel) = cancel {
            cancel.cancel();
        }
        self.broker.cancel_session(&s.id);
        self.asks.cancel_session(&s.id);
        self.publish_error(
            &s.id,
            "internal",
            "The turn failed inside the harness: send the message again",
        );
        self.finish(s, TurnState::Idle, "error", 0, None);
        // The page holds no result for the calls closed here.
        self.publish(&s.id, Event::new("resync"));
        if !s.parent.is_empty() {
            self.report(s, Some(TurnState::Failed));
        }
        self.flush_steer(s);
    }

    /// Cancels the turn. It appends nothing: the turn writes the marker, so the
    /// order of entries is one thread's order. A compaction is not stopped.
    pub(crate) fn halt(&self, id: &str) -> Result<TurnState, Error> {
        let s = self.session(id)?;
        // A background command outlives its turn, so these go first and a turn
        // an exit notice just started is stopped with the rest.
        self.stop_processes(id, true);
        let (cancel, state) = {
            let mut inner = s.lock();
            if inner.state != TurnState::Compacting {
                inner.stopped = true;
                // What another agent sent does not wake a stopped session.
                for steer in &mut inner.steers {
                    steer.automatic |= !steer.from.session.is_empty();
                }
            }
            (inner.cancel.clone(), inner.state.clone())
        };
        let Some(cancel) = cancel.filter(|_| state != TurnState::Idle) else {
            return Ok(TurnState::Idle);
        };
        if state == TurnState::Compacting {
            return Err(err::compacting());
        }
        cancel.cancel();
        self.broker.cancel_session(id);
        self.asks.cancel_session(id);
        // An idle one too, which a command of its own could still wake.
        let mut children = self.live_sessions();
        children.retain(|c| c.parent == id);
        for child in children {
            if let Err(e) = self.halt(&child.id) {
                self.publish_error(id, "internal", &e.message);
            }
        }
        Ok(TurnState::Stopped)
    }

    /// Moves every live session onto the agent answering now. Nothing is sent
    /// to the model server.
    pub(crate) fn follow_agent(&self) {
        let cfg = self.cfg.config();
        let (id, model) = cfg
            .agent()
            .map(|a| (a.id.clone(), a.model.clone()))
            .unwrap_or_default();
        for s in self.live_sessions() {
            if s.parent.is_empty() {
                self.point_to(&s, &id, &model);
            }
        }
    }

    /// Drops what sessions read from an agent whose address or key changed.
    pub(crate) fn forget_agent(&self, agent: &str) {
        for s in self.live_sessions() {
            let hit = {
                let mut inner = s.lock();
                let hit = inner.doc.agent == agent;
                if hit {
                    inner.forget_model();
                }
                hit
            };
            if hit {
                self.save(&s);
                self.publish_usage(&s);
            }
        }
    }

    /// Moves a session onto an agent and a model.
    fn point_to(&self, s: &Session, agent: &str, model: &str) {
        let changed = {
            let mut inner = s.lock();
            let changed = inner.doc.agent != agent || inner.doc.model != model;
            if changed {
                inner.repoint(agent, model);
            }
            changed
        };
        if changed {
            self.save(s);
            self.publish_usage(s);
        }
    }

    /// Moves a session onto the agent answering now and answers with it. A
    /// subagent stays on the agent it was launched on.
    pub(crate) fn point(&self, s: &Session) -> Result<Agent, Error> {
        if !s.parent.is_empty() {
            let mine = s.lock().doc.agent.clone();
            let cfg = self.cfg.config();
            let a = cfg.agent_by_id(&mine).ok_or_else(err::no_agent)?;
            usable(a)?;
            return Ok(a.clone());
        }
        let mut a = self.active()?;
        self.point_to(s, &a.id, &a.model);
        let effort = s.lock().doc.effort.clone();
        if !effort.as_str().is_empty() {
            a.effort = effort;
        }
        Ok(a)
    }

    /// Sends the context meter what it needs. With no report since the model
    /// changed, the fill is the estimate compaction uses.
    pub(crate) fn publish_usage(&self, s: &Session) {
        let (usage, fill, compactable, reported, source, agent, parts) = {
            let inner = s.lock();
            (
                inner
                    .last_measured()
                    .map(|(_, u)| u.clone())
                    .unwrap_or_default(),
                inner.compute_fill(),
                inner.compactable(),
                inner.doc.n_ctx,
                inner.doc.n_ctx_source.clone(),
                inner.doc.agent.clone(),
                inner.breakdown(),
            )
        };
        // The window comes from the agent as it stands now, so an override
        // moves the meter without a reload.
        let cfg = self.cfg.config();
        let n_ctx = crate::brief::agent_or_none(&cfg, &agent)
            .window(reported, &source)
            .0;
        let mut event = Event::new("usage")
            .field("prompt_tokens", &usage.prompt)
            .field("completion_tokens", &usage.completion)
            .field("cached_tokens", &usage.cached)
            .field("fill", &fill)
            .field("n_ctx", &n_ctx)
            .field("compactable", &compactable);
        if let Some(parts) = parts {
            event = event.field("breakdown", &parts);
        }
        self.publish(&s.id, event);
    }

    /// Sets the session title. An empty one hands it back to the harness.
    pub(crate) fn retitle(&self, id: &str, title: &str) -> Result<(), Error> {
        let s = self.session(id)?;
        {
            let mut inner = s.lock();
            inner.doc.title = title.to_owned();
            inner.doc.named = !gostd::trim(title).is_empty();
            if !inner.doc.named {
                inner.doc.title = store::title(&inner.first_user_message());
            }
        }
        self.save(&s);
        Ok(())
    }

    /// Removes a session, its files and its subagent runs. Runs still working
    /// are stopped first, and nothing is removed unless all of them end.
    pub(crate) fn remove(&self, id: &str) -> Result<(), Error> {
        let s = self.session(id)?;
        let stopped = {
            let mut inner = s.lock();
            if inner.state != TurnState::Idle {
                return Err(err::busy());
            }
            // A report from a run being stopped waits and wakes nothing.
            std::mem::replace(&mut inner.stopped, true)
        };
        let removed = self.remove_family(&s);
        if removed.is_err() {
            s.lock().stopped = stopped;
        }
        removed
    }

    fn remove_family(&self, s: &Arc<Session>) -> Result<(), Error> {
        let mut family = vec![s.clone()];
        let mut next = 0;
        while next < family.len() {
            for child in self.store.children(&family[next].id) {
                family.push(self.session(&child.id)?);
            }
            next += 1;
        }
        self.stop_runs(&family[1..])?;
        for (i, member) in family.iter().enumerate() {
            let mut inner = member.lock();
            if inner.state != TurnState::Idle {
                drop(inner);
                family[..i].iter().for_each(|m| m.lock().gone = false);
                return Err(err::busy());
            }
            // Nothing still running writes the file back.
            inner.gone = true;
        }
        // Runs go first, so a failure leaves none without its launcher.
        for member in family.iter().rev() {
            self.wait_saved(member);
            self.stop_processes(&member.id, true);
            let doc = member.lock().snapshot();
            self.store
                .delete(&member.id)
                .map_err(|e| err::invalid(e.to_string()))?;
            for entry in doc.entries.iter() {
                for a in entry.attachments.iter().filter(|a| !a.file.is_empty()) {
                    let _ = self.files.remove(&a.file);
                }
            }
            self.live().remove(&member.id);
        }
        Ok(())
    }

    /// Stops the runs still working and waits for each to end.
    fn stop_runs(&self, runs: &[Arc<Session>]) -> Result<(), Error> {
        if runs.iter().any(|r| r.state() == TurnState::Compacting) {
            return Err(err::child_compacting());
        }
        for run in runs {
            // What waits for it would start another turn.
            run.lock().steers.clear();
            self.halt(&run.id)?;
        }
        let until = Instant::now() + STOP_WAIT;
        while runs.iter().any(|r| r.state() != TurnState::Idle) {
            if Instant::now() > until {
                return Err(err::child_running());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// Blocks until the running turns finish or the time passes, then ends
    /// every background command.
    pub(crate) fn drain(&self, limit: Duration) {
        let until = Instant::now() + limit;
        self.wait_working(until);
        // A shutdown kills the background commands, and each still has its end
        // to tell, which is saved before this returns.
        if self.shutdown.is_cancelled() {
            self.procs.wait_followed(until);
            self.wait_working(until);
        }
        for s in self.live_sessions() {
            self.procs.stop_all(&s.id, true);
        }
    }

    fn wait_working(&self, until: Instant) {
        let (count, ended) = &self.working;
        let mut held = count.lock().unwrap_or_else(PoisonError::into_inner);
        while *held > 0 {
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                break;
            };
            let waited = ended.wait_timeout(held, left);
            held = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// How long a deletion waits for the runs it stops.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// The document a new session starts as.
pub(crate) fn new_session(project: &str, a: &Agent, toolset: Toolset) -> store::Session {
    let now = gostd::Time::now_utc();
    store::Session {
        id: store::new_id(),
        project: project.to_owned(),
        agent: a.id.clone(),
        model: a.model.clone(),
        mode: config::WorkMode::Execute,
        toolset,
        created: now,
        updated: now,
        ..store::Session::default()
    }
}

/// What stops an agent answering, so a message is refused where it was typed.
pub(crate) fn usable(a: &Agent) -> Result<(), Error> {
    if !a.enabled {
        return Err(err::agent_off());
    }
    if a.url.is_empty() {
        return Err(err::no_address());
    }
    if a.model.is_empty() {
        return Err(err::no_model());
    }
    Ok(())
}

fn no_agent(cfg: &Config) -> Error {
    if cfg.agents.is_empty() {
        err::no_agent()
    } else {
        err::agents_off()
    }
}

pub(crate) fn steer_view(s: &Steer) -> engine_api::Steer {
    engine_api::Steer {
        id: s.id.clone(),
        text: s.text.clone(),
        attachments: s.attachments.clone(),
        from: s.from.name.clone(),
    }
}

/// The queue for the app.
pub(crate) fn queued(held: &[Steer]) -> Event {
    let steers: Vec<Value> = held
        .iter()
        .map(|s| {
            json!({"id": s.id, "text": s.text, "from": s.from.name,
                "attachments": attachment_fields(&s.attachments)})
        })
        .collect();
    Event::new("queued").field("steers", &steers)
}

/// What the app needs to draw attachments, a text file's content included.
pub(crate) fn attachment_fields(attachments: &[Attachment]) -> Vec<Value> {
    let fields = |a: &Attachment| {
        let mut f = json!({"path": a.path, "kind": a.kind, "bytes": a.bytes, "file": a.file});
        if !a.content.is_empty() {
            f["content"] = json!(a.content);
        }
        if !a.refused.is_empty() {
            f["refused"] = json!(a.refused);
        }
        f
    };
    attachments.iter().map(fields).collect()
}
