//! Work handed to subagents, the messages between a session and the ones it
//! launched, and what a subagent reports when its turn ends.

use crate::ask::said;
use crate::brief::{Brief, agent_or_none};
use crate::engine::{new_session, usable};
use crate::session::{Launch, Meta, Sender, Session, join_messages, meta};
use crate::{Engine, Event, TurnState};
use config::{Agent, Config};
use llm::ToolCall;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// The most characters of the name a subagent run is filed under.
const MAX_TITLE: usize = 60;

tools::args! {
    pub struct AgentArgs("struct { Agent string \"json:\\\"agent\\\"\"; Title string \"json:\\\"title\\\"\"; Task string \"json:\\\"task\\\"\"; Wait *bool \"json:\\\"wait\\\"\" }") {
        pub agent: String => "agent",
        pub title: String => "title",
        pub task: String => "task",
        pub wait: Option<bool> => "wait",
    }
    pub struct WaitArgs("struct { Wait *bool \"json:\\\"wait\\\"\" }") {
        pub wait: Option<bool> => "wait",
    }
    pub struct NameArgs("struct { Agent string \"json:\\\"agent\\\"\" }") {
        pub agent: String => "agent",
    }
    pub struct MessageArgs("struct { To string \"json:\\\"to\\\"\"; Text string \"json:\\\"text\\\"\" }") {
        pub to: String => "to",
        pub text: String => "text",
    }
}

/// Whether a call waits for its result. One that does not say follows the
/// setting.
pub(crate) fn waits(call: &ToolCall, by_default: bool) -> bool {
    let (args, failure): (WaitArgs, _) = tools::args::read(&call.function.arguments, false);
    match args.wait {
        Some(wait) if failure.is_none() => wait,
        _ => by_default,
    }
}

fn full(a: &Agent) -> String {
    format!(
        "subagent: {} runs up to {} at a time and that many are working now: wait for one to finish, or pick another agent",
        a.name, a.concurrency
    )
}

/// The agent a name means among those the caller was told of.
pub(crate) fn find_agent<'a>(cfg: &'a Config, me: &Agent, name: &str) -> Result<&'a Agent, String> {
    let want = gostd::trim(name);
    let folded = want.to_lowercase();
    let mut names = Vec::new();
    for a in cfg
        .agents
        .iter()
        .filter(|a| a.enabled && me.calls.contains(&a.id))
    {
        if a.name.to_lowercase() == folded {
            return Ok(a);
        }
        names.push(a.name.as_str());
    }
    if names.is_empty() {
        return Err("subagent: there are no agents to run this".into());
    }
    let names = names.join(", ");
    if want.is_empty() {
        return Err(format!("subagent: agent is empty: name one of {names}"));
    }
    Err(format!(
        "subagent: no agent named {}. There is {names}",
        gostd::quote(want)
    ))
}

impl Brief {
    /// Answers a subagent call this turn did not send, from what built the
    /// offer. None lets the call go on to the tool.
    pub(crate) fn refuse(&self, turn: &Config, call: &ToolCall) -> Option<String> {
        if call.function.name != "subagent" || self.offer.agents {
            return None;
        }
        if !self.launcher.is_empty() {
            return Some("subagent: a subagent hands work to nobody: do the task yourself".into());
        }
        let (args, _): (NameArgs, _) = tools::args::read(&call.function.arguments, false);
        // An agent found here was left out only for having no slot left.
        Some(match find_agent(turn, &self.caller, &args.agent) {
            Ok(target) => full(target),
            Err(e) => e,
        })
    }
}

/// What a subagent finished with, or the sentence saying why there is none.
pub(crate) fn answer_of(child: &Session, ended: Option<TurnState>) -> String {
    let inner = child.lock();
    let state = ended.unwrap_or_else(|| inner.state.clone());
    let mut answer = "";
    let mut cut = None;
    for e in inner.doc.entries.iter().rev() {
        if e.kind != "assistant" {
            continue;
        }
        // The last reply says whether the model ran out of room.
        cut.get_or_insert_with(|| llm::cut_off(crate::session::meta_str(e, "finish_reason")));
        if !gostd::trim(&e.content).is_empty() {
            answer = &e.content;
            break;
        }
    }
    let why = if cut == Some(true) {
        prompts::task_cut()
    } else if state == TurnState::Stopped {
        prompts::task_stopped()
    } else if state == TurnState::Failed {
        prompts::task_failed()
    } else if answer.is_empty() {
        return prompts::task_silent().into();
    } else {
        ""
    };
    join_messages(answer, why)
}

pub(crate) struct Started {
    pub child: String,
    pub agent: Agent,
}

impl Engine {
    /// Whether a subagent this session launched is still working.
    pub(crate) fn children_running(&self, parent: &str) -> bool {
        !self.live_children(parent).is_empty()
    }

    pub(crate) fn live_children(&self, parent: &str) -> Vec<Arc<Session>> {
        let mut out = self.live_sessions();
        out.retain(|s| s.parent == parent && s.state() != TurnState::Idle);
        out
    }

    /// The sessions on an agent that have a turn under way, whoever started
    /// them.
    pub(crate) fn busy_on(&self, agent: &str) -> i64 {
        let live = self.live_sessions().into_iter().filter(|s| {
            let inner = s.lock();
            inner.doc.agent == agent && inner.state != TurnState::Idle
        });
        live.count() as i64
    }

    /// Runs a subagent call. One that waits answers with the subagent's result;
    /// one that does not answers with its handle.
    pub(crate) fn run_agent(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        call: &ToolCall,
    ) -> Result<tools::Outcome, String> {
        let launched = s.lock().launches.remove(&call.id);
        if let Some(launch) = launched {
            return self.await_agent(cancel, launch);
        }
        if waits(call, self.cfg.config().subagent_wait) {
            let launch = self.launch(s, call);
            return self.await_agent(cancel, launch);
        }
        let Started { child, agent } = self.start_agent(s, call, None)?;
        let slots = agent.concurrency.max(0);
        let busy = if slots > 0 {
            self.busy_on(&agent.id)
        } else {
            0
        };
        let mut result = said(&prompts::subagent_started(&agent.name, &child, busy, slots));
        result.meta = Some(meta([
            ("session", json!(child)),
            ("agent", json!(agent.name)),
            ("background", Value::Bool(true)),
        ]));
        Ok(result)
    }

    /// Starts every waiting subagent call in the run that begins the list, so
    /// calls made together work at the same time.
    pub(crate) fn prelaunch(&self, s: &Session, calls: &[ToolCall]) {
        let by_default = self.cfg.config().subagent_wait;
        let run = calls
            .iter()
            .take_while(|c| c.function.name == "subagent" && waits(c, by_default))
            .count();
        if run < 2 {
            return;
        }
        for call in &calls[..run] {
            if s.lock().launches.contains_key(&call.id) {
                continue;
            }
            let launch = self.launch(s, call);
            s.lock().launches.insert(call.id.clone(), launch);
        }
    }

    /// Starts a subagent whose result is handed back rather than sent as a
    /// message.
    fn launch(&self, s: &Session, call: &ToolCall) -> Launch {
        let (tell, done) = oneshot::channel();
        match self.start_agent(s, call, Some(tell)) {
            Ok(Started { child, agent }) => Launch {
                child,
                agent: agent.name,
                done: Ok(done),
            },
            Err(e) => Launch {
                child: String::new(),
                agent: String::new(),
                done: Err(e),
            },
        }
    }

    fn await_agent(
        &self,
        cancel: &CancellationToken,
        launch: Launch,
    ) -> Result<tools::Outcome, String> {
        let done = launch.done?;
        let text = self.handle.block_on(async {
            tokio::select! {
                biased;
                text = done => text.ok(),
                () = cancel.cancelled() => None,
            }
        });
        let mut out = match text {
            Some(text) => said(&prompts::subagent_result(&launch.agent, &text)),
            None => said(&prompts::subagent_unfinished(&launch.agent)),
        };
        out.meta = Some(meta([
            ("session", json!(launch.child)),
            ("agent", json!(launch.agent)),
        ]));
        Ok(out)
    }

    /// Checks a subagent call and starts the subagent. A waiter is set before
    /// the turn starts, so one that ends at once still finds it.
    pub(crate) fn start_agent(
        &self,
        s: &Session,
        call: &ToolCall,
        waiter: Option<oneshot::Sender<String>>,
    ) -> Result<Started, String> {
        let args: AgentArgs = tools::args::decode("subagent", &call.function.arguments)?;
        let title = gostd::fields(&args.title);
        if title.is_empty() {
            return Err("subagent: title is empty, name the task in a few words".into());
        }
        let length = title.chars().count();
        if length > MAX_TITLE {
            return Err(format!(
                "subagent: title is {length} characters, the most is {MAX_TITLE}"
            ));
        }
        let task = gostd::trim(&args.task);
        if task.is_empty() {
            return Err("subagent: task is empty, say what the agent is to do".into());
        }

        let cfg = self.cfg.config();
        let parent = s.lock().snapshot();
        let me = agent_or_none(&cfg, &parent.agent);
        let target = find_agent(&cfg, &me, &args.agent)?.clone();
        if let Err(e) = usable(&target) {
            return Err(format!("subagent: {} is not ready: {e}", target.name));
        }
        // What the limit counts is requests to one model server, this session's
        // own included.
        if target.concurrency > 0 && self.busy_on(&target.id) >= target.concurrency {
            return Err(full(&target));
        }

        // A subagent keeps its launcher's toolset and mode, so it is never sent
        // a tool the launcher was not.
        let mut doc = new_session(&parent.project, &target, parent.toolset);
        doc.parent.clone_from(&s.id);
        doc.tools = parent.tools;
        let (mode, granted) = {
            let inner = s.lock();
            (inner.turn_mode.clone(), inner.turn_permissions.clone())
        };
        doc.mode = mode.unwrap_or(parent.mode);
        doc.routine_mode = parent.routine_mode;
        doc.title.clone_from(&title);
        doc.named = true;
        let child = Session::new(doc);
        {
            let mut inner = child.lock();
            inner.waiter = waiter;
            inner.granted = granted;
        }
        let child = self.hold(child);
        self.save(&child);

        let from = Sender {
            name: me.name,
            session: s.id.clone(),
        };
        self.deliver(&child, from, task, Vec::new(), Meta::new())
            .map_err(|e| format!("subagent: {e}"))?;
        let event = Event::new("child")
            .field("call_id", &call.id)
            .field("session", &child.id)
            .field("agent", &target.name)
            .field("title", &title)
            .field("state", TurnState::Preflight.as_str());
        self.publish(&s.id, event);
        // A stop that passed over the launcher's children before this one was
        // working has to reach it here.
        let stopped = s.lock().cancel.as_ref().is_some_and(|c| c.is_cancelled());
        if stopped && let Err(e) = self.halt(&child.id) {
            self.publish_error(&s.id, "internal", &e.message);
        }
        Ok(Started {
            child: child.id.clone(),
            agent: target,
        })
    }

    /// Delivers one agent's message to the other end of a launch.
    pub(crate) fn send_to_agent(
        &self,
        s: &Session,
        call: &ToolCall,
    ) -> Result<tools::Outcome, String> {
        let args: MessageArgs = tools::args::decode("send_message", &call.function.arguments)?;
        let text = gostd::trim(&args.text);
        if text.is_empty() {
            return Err("send_message: text is empty".into());
        }
        let mut to = gostd::trim(&args.to);
        if to.eq_ignore_ascii_case("parent") {
            to = &s.parent;
        }
        if to.is_empty() {
            return Err(
                "send_message: nobody gave you this task, so there is no parent to answer".into(),
            );
        }
        let target = self
            .session(to)
            .ok()
            .filter(|t| t.id == s.parent || t.parent == s.id);
        let Some(target) = target else {
            return Err(self.unreachable(s, &args.to));
        };
        let mine = s.lock().doc.agent.clone();
        let from = Sender {
            name: agent_or_none(&self.cfg.config(), &mine).name,
            session: s.id.clone(),
        };
        let mine = target.parent == s.id;
        // A subagent takes the limits of the turn that sends it work.
        let plan_only = mine.then(|| {
            let (granted, mode) = {
                let inner = s.lock();
                let mode = inner.turn_mode.clone().unwrap_or_else(|| inner.mode());
                (inner.turn_permissions.clone(), mode)
            };
            target.lock().granted = granted;
            mode == config::WorkMode::Plan
        });
        let sent = self
            .deliver_as(
                &target,
                from,
                text,
                Vec::new(),
                Meta::new(),
                // An answer to the launcher is a report.
                !mine,
                plan_only,
            )
            .map_err(|e| format!("send_message: {e}"))?;
        // A stop that passed over the subagents before this woke one.
        let stopped = s.lock().cancel.as_ref().is_some_and(|c| c.is_cancelled());
        if mine
            && stopped
            && let Err(e) = self.halt(&target.id)
        {
            self.publish_error(&s.id, "internal", &e.message);
        }
        Ok(said(&prompts::message_sent(sent.queued)))
    }

    /// Names the handles that would have worked.
    fn unreachable(&self, s: &Session, to: &str) -> String {
        let mut handles = Vec::new();
        if !s.parent.is_empty() {
            handles.push(s.parent.clone());
        }
        for c in self.live_sessions() {
            if c.parent == s.id {
                handles.push(c.id.clone());
            }
        }
        handles.sort();
        let to = gostd::quote(to);
        if handles.is_empty() {
            return format!(
                "send_message: {to} is not a handle you can reach: you have launched nobody"
            );
        }
        format!(
            "send_message: {to} is not a handle you can reach: send to {}",
            handles.join(" or ")
        )
    }

    /// Hands a subagent's result to its launcher: to the call that waits for
    /// it, else as a message.
    /// `ended` says how a run finished where its state no longer does.
    pub(crate) fn report(&self, child: &Arc<Session>, ended: Option<TurnState>) {
        let (agent, title) = {
            let inner = child.lock();
            (inner.doc.agent.clone(), inner.doc.title.clone())
        };
        let Ok(parent) = self.session(&child.parent) else {
            return;
        };
        // The subagent's stream carries its file writes, so the launcher is
        // told its working tree may have moved.
        self.publish(&parent.id, Event::new("changed"));

        let cfg = self.cfg.config();
        let name = agent_or_none(&cfg, &agent).name;
        let limit = usize::try_from(cfg.output_limit_bytes)
            .ok()
            .filter(|&l| l > 0)
            .unwrap_or(16384);
        let (text, _) = tools::truncate(&answer_of(child, ended), limit);
        let waiter = child.lock().waiter.take();
        if let Some(waiter) = waiter {
            let _ = waiter.send(text);
            return;
        }
        let record = json!({"session": child.id, "agent": name, "title": title, "text": text});
        let extra = meta([("reports", Value::Array(vec![record]))]);
        let from = Sender {
            name,
            session: child.id.clone(),
        };
        if let Err(e) = self.deliver(&parent, from, &text, Vec::new(), extra) {
            self.publish_error(&parent.id, "internal", &e.message);
        }
    }
}
