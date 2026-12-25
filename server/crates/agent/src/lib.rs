//! The agent loop: sessions, turns, compaction, delegation, plan mode, the
//! background processes of a session and what a turn spends.
//!
//! Turns run on threads of their own, so their disk work never holds an async
//! worker. A call is ended by cancelling its token, never by dropping it.

mod api;
mod ask;
mod brief;
mod carry;
mod commit;
mod compact;
mod delegate;
mod engine;
mod error;
mod media;
mod plan;
mod procs;
mod repeat;
mod routine;
mod save;
mod session;
mod shell;
mod todos;
mod toolrun;
mod turn;
mod usage;

use std::sync::Arc;

pub use engine::{Engine, Services};
pub use engine_api::{
    Answer, Boxed, Breakdown, Class, Error, Event, McpServers, Process, Publisher, Question,
    QuestionOption, Reply, ReplyCall, Sent, SessionRef, Steer, TurnState, View,
};

/// The most files one message carries, since each is inlined into the prompt.
pub(crate) const MAX_ATTACHMENTS: usize = 5;

/// The host as the system prompt names it.
pub(crate) const OS: &str = if cfg!(target_os = "macos") {
    "darwin"
} else {
    std::env::consts::OS
};

/// The model server for one agent.
pub trait Backends: Send + Sync {
    fn for_agent(&self, agent: &config::Agent) -> Arc<dyn llm::Backend>;
}

/// The pooled client for an agent's address and key.
pub struct Clients(pub Arc<llm::Pool>);

impl Backends for Clients {
    fn for_agent(&self, a: &config::Agent) -> Arc<dyn llm::Backend> {
        self.0.get(&a.url, &a.key, &a.protocol)
    }
}

/// The search provider one account names.
pub trait Searches: Send + Sync {
    fn provider(&self, name: &str, url: &str, key: &str) -> Option<Arc<dyn search::Provider>>;
}

impl Searches for search::Providers {
    fn provider(&self, name: &str, url: &str, key: &str) -> Option<Arc<dyn search::Provider>> {
        self.get(name, url, key).ok().map(Arc::from)
    }
}

/// A pending permission request as the app draws it.
pub fn permission_event(r: &perms::Request) -> Event {
    Event::new("permission")
        .field("id", &r.id)
        .field("tool", &r.tool)
        .field("command", &r.command)
        .field("path", &r.path)
        .field("prefix", &r.prefix)
        .field("args", &r.args)
        .field("description", &r.description)
}

#[cfg(test)]
mod tests;
