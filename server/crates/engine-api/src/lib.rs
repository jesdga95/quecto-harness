//! What the agent loop and the HTTP server say to each other: the events a
//! session publishes, the engine the handlers drive, and the MCP servers the
//! engine reads.

mod event;
mod types;

pub use event::{Event, Publisher};
pub use types::*;

use config::{Effort, Mode, WorkMode};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The sessions of one harness. The methods block, so an async caller runs them
/// on a blocking thread, never on a runtime worker.
pub trait Engine: Send + Sync {
    /// Starts a session in a listed project, bound to the agent answering now.
    fn create(&self, project: &str) -> Result<(store::Session, TurnState), Error>;
    /// Resolves a session, reading it back from disk if nothing holds it.
    fn get(&self, id: &str) -> Result<SessionRef, Error>;
    /// Resolves a session a reader opens, whose model is read again next turn.
    fn open(&self, id: &str) -> Result<SessionRef, Error>;
    /// The session with the reply still streaming. `mark` is called while the
    /// session is held, so its number and the reply agree.
    fn view(&self, id: &str, mark: &dyn Fn() -> i64) -> Result<View, Error>;
    /// The document and what the session is doing.
    fn snapshot(&self, id: &str) -> Result<(store::Session, TurnState), Error>;
    fn compactable(&self, id: &str) -> bool;
    /// None until a request has reported usage.
    fn breakdown(&self, id: &str) -> Option<Breakdown>;
    /// The messages waiting for the running turn, oldest first.
    fn steers(&self, id: &str) -> Vec<Steer>;

    /// Starts a turn with the message, or queues it behind the one running.
    /// Each file is the path of an attachment.
    fn send(&self, id: &str, text: &str, files: &[String]) -> Result<Sent, Error>;
    fn edit_steer(&self, id: &str, steer: &str, text: &str) -> Result<(), Error>;
    /// Returns a notice for the reader, empty when there is nothing to say.
    fn delete_steer(&self, id: &str, steer: &str) -> Result<String, Error>;
    /// Whether the running request was cut to deliver the message.
    fn send_now(&self, id: &str, steer: &str) -> Result<bool, Error>;
    /// Replaces the last message and runs its turn again. None keeps the text.
    fn resend(&self, id: &str, seq: i64, text: Option<&str>) -> Result<i64, Error>;
    fn stop(&self, id: &str) -> Result<TurnState, Error>;
    /// Tells the request under way to stop thinking. False where none can be.
    fn answer_now<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        id: &'a str,
    ) -> Boxed<'a, Result<bool, Error>>;
    /// A commit summary and body for a diff, asked of the session's model.
    fn draft_commit<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        id: &'a str,
        diff: &'a str,
        recent: &'a [String],
    ) -> Boxed<'a, Result<(String, String), Error>>;
    fn compact(&self, id: &str) -> Result<(), Error>;
    fn rename(&self, id: &str, title: &str) -> Result<(), Error>;
    fn delete(&self, id: &str) -> Result<(), Error>;
    fn set_mode(&self, id: &str, mode: WorkMode) -> Result<(), Error>;
    fn set_effort(&self, id: &str, effort: Effort) -> Result<(), Error>;
    fn set_routine_mode(&self, id: &str, mode: Mode) -> Result<(), Error>;

    fn processes(&self, id: &str) -> Vec<Process>;
    fn stop_process(&self, id: &str, process: &str) -> Result<(), Error>;
    /// One command's output cut to `limit` bytes, and whether it was cut. None
    /// where the session has no such command.
    fn process_output(
        &self,
        id: &str,
        process: &str,
        limit: usize,
    ) -> Option<(Process, String, bool)>;
    fn shell_action(&self, id: &str, call: &str, action: &str) -> Result<(), Error>;

    /// Every session that is not idle.
    fn busy(&self) -> BTreeMap<String, TurnState>;
    /// How many background commands each session has running.
    fn background(&self) -> BTreeMap<String, i64>;
    /// What a session is doing, without reading one back from disk.
    fn live_state(&self, id: &str) -> TurnState;
    /// The context a held session has now. None where nothing holds it.
    fn live_fill(&self, id: &str) -> Option<i64>;
    /// What a session is doing, reading it back from disk if need be.
    fn state(&self, id: &str) -> TurnState;

    /// An open question by its own id.
    fn open_question(&self, question: &str) -> Option<Question>;
    /// The question a session is waiting on.
    fn pending_question(&self, session: &str) -> Option<Question>;
    fn answer(&self, question: &str, answer: Answer) -> Result<(), Error>;

    /// Tells the sessions that the selected agent or its settings changed.
    fn set_agent(&self);
    /// Tells the sessions that an agent was removed.
    fn forget(&self, agent: &str);
    /// Waits for the running turns to end, at most this long.
    fn wait(&self, limit: Duration);
}

/// The configured MCP servers, as a turn reads them and calls their tools.
pub trait McpServers: tools::McpCaller {
    /// Whether any server is configured and on.
    fn enabled(&self) -> bool;
    fn server(&self, name: &str) -> Option<mcp_types::Server>;
    /// The tools offered to a project, and a note for each server left out.
    fn tools<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        project: &'a str,
    ) -> Boxed<'a, (Vec<mcp_types::Offered>, Vec<String>)>;
}
