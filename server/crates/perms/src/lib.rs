//! Decides whether a tool call may run. It never executes one. The decision is
//! apart from the execution, so the turn can wait while a request handler
//! answers from another task.

mod policy;

pub use policy::{default_prefix, denial_content};
pub use protocol::DecisionKind;

use gostd::{Time, go_struct};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Allow,
    Prompt,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Allow => "allow",
            Action::Prompt => "prompt",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NoSuchRequest,
    SessionCanceled,
    /// The caller's own token was cancelled.
    Canceled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Error::NoSuchRequest => "That decision is no longer pending: the turn moved on",
            Error::SessionCanceled => "the session was stopped",
            Error::Canceled => "context canceled",
        })
    }
}

impl std::error::Error for Error {}

go_struct! {
    /// One pending question about one tool call.
    pub struct Request {
        pub id: String => "id",
        /// The session blocked on this. `route` is the one drawing the card, which
        /// differs only when a subagent asked.
        pub session: String => "session",
        pub route: String => "route" omitempty,
        /// Who asked, for the label.
        pub agent: String => "agent" omitempty,
        pub project: String => "project",
        pub tool: String => "tool",
        pub command: String => "command" omitempty,
        pub path: String => "path" omitempty,
        pub prefix: String => "prefix",
        pub args: String => "args",
        /// The caller's own plain-language account of the command.
        pub description: String => "description" omitempty,
        /// An MCP call's server and tool as configured, which the wire name in
        /// `tool` cannot be read back into.
        pub server: String => "server" omitempty,
        pub mcp_tool: String => "mcp_tool" omitempty,
        pub created: Time => "created",
    }
}

impl Request {
    /// Where the card is drawn. A request that names no route is drawn in the
    /// session it blocks.
    fn drawn_in(&self) -> &str {
        if self.route.is_empty() {
            &self.session
        } else {
            &self.route
        }
    }
}

/// The answer. `prefix` is read when the kind is always, `reason` when it is
/// deny.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decision {
    pub kind: DecisionKind,
    pub prefix: String,
    pub reason: String,
    /// A problem that did not change the outcome, such as an allowlist that
    /// could not be saved.
    pub note: String,
}

impl Decision {
    pub fn once() -> Decision {
        Decision {
            kind: DecisionKind::Once,
            ..Decision::default()
        }
    }
}

struct Waiting {
    request: Request,
    answer: oneshot::Sender<Decision>,
}

type Emit = Box<dyn Fn(&str, &Request) + Send + Sync>;

/// Turns a policy question into a pending request, and holds the asker until
/// someone answers or the session is cancelled.
pub struct Broker {
    cfg: Arc<config::Store>,
    emit: Emit,
    /// Oldest first.
    waiting: Mutex<Vec<Waiting>>,
}

impl Broker {
    /// `emit` publishes a request to the session that draws it. It is called
    /// without a lock held.
    pub fn new(
        cfg: Arc<config::Store>,
        emit: impl Fn(&str, &Request) + Send + Sync + 'static,
    ) -> Broker {
        Broker {
            cfg,
            emit: Box::new(emit),
            waiting: Mutex::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Vec<Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a pending request, publishes it and waits for the answer. Stop
    /// it with the token: a dropped future leaves its request pending.
    pub async fn ask(
        &self,
        cancel: &CancellationToken,
        mut request: Request,
    ) -> Result<Decision, Error> {
        if request.id.is_empty() {
            request.id = new_request_id();
        }
        if request.created.is_zero() {
            request.created = Time::now();
        }
        let (answer, answered) = oneshot::channel();
        self.held().push(Waiting {
            request: request.clone(),
            answer,
        });
        (self.emit)(request.drawn_in(), &request);
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                self.held().retain(|w| w.request.id != request.id);
                Err(Error::Canceled)
            }
            decision = answered => decision.map_err(|_| Error::SessionCanceled),
        }
    }

    /// Answers a pending request. An unknown id is what a second click on the
    /// card produces. A rule is on disk before the asker is released, so this
    /// writes a file when the kind is always.
    pub fn resolve(&self, id: &str, mut decision: Decision) -> Result<(), Error> {
        let Waiting { request, answer } = {
            let mut held = self.held();
            let at = held.iter().position(|w| w.request.id == id);
            held.remove(at.ok_or(Error::NoSuchRequest)?)
        };
        if decision.kind == DecisionKind::Always {
            let (saved, file, ran) = if request.server.is_empty() {
                (
                    self.cfg.add_allow(&request.project, &decision.prefix),
                    "allowlist",
                    "command",
                )
            } else {
                (
                    self.cfg.allow_mcp(&request.server, &request.mcp_tool),
                    "mcp.json",
                    "tool",
                )
            };
            if let Err(e) = saved {
                decision.kind = DecisionKind::Once;
                decision.note =
                    format!("save {file}: {e}: the {ran} ran, but the rule was not kept");
            }
        }
        // The asker may have been cancelled in the meantime.
        let _ = answer.send(decision);
        Ok(())
    }

    /// A pending request, which a handler reads to check that a submitted prefix
    /// matches the command being decided.
    pub fn lookup(&self, id: &str) -> Option<Request> {
        self.held()
            .iter()
            .find(|w| w.request.id == id)
            .map(|w| w.request.clone())
    }

    /// The unanswered requests a session draws, for replay after a page
    /// reconnects. A subagent's card is among its root's.
    pub fn pending(&self, session: &str) -> Vec<Request> {
        self.held()
            .iter()
            .map(|w| &w.request)
            .filter(|r| r.drawn_in() == session)
            .cloned()
            .collect()
    }

    /// Releases everything a session is blocked on.
    pub fn cancel_session(&self, session: &str) {
        self.held().retain(|w| w.request.session != session);
    }

    pub fn cancel_all(&self) {
        self.held().clear();
    }
}

pub fn new_request_id() -> String {
    format!("perm_{}", gostd::base32_id::<8>(12))
}

#[cfg(test)]
mod tests;
