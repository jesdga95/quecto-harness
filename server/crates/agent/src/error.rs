//! What the engine refuses, classed by how a request for it is answered.

use crate::{Class, Error};

macro_rules! errors {
    ($($name:ident: $class:ident = $text:literal;)*) => {
        $(pub(crate) fn $name() -> Error {
            Error::new(Class::$class, $text)
        })*
    };
}

errors! {
    busy: Conflict = "The session is busy: stop the current turn first";
    not_found: NotFound = "No session with that id";
    empty_text: Invalid = "The message is empty: type something or attach a file";
    not_last: Conflict = "That is not the last message: only the last one can be sent again";
    no_project: Invalid = "That folder is not in the project list: add it first";
    no_agent: Invalid = "No agent is selected: create one in the agents dialog";
    agents_off: Invalid = "Every agent is disabled: enable one in the agents dialog";
    agent_off: Invalid = "The agent is disabled: enable it in the agents dialog";
    no_address: Invalid = "The agent has no address: add it in the agents dialog";
    no_model: Invalid = "The agent has no model: choose one in the agents dialog";
    compacting: Conflict = "The conversation is being compacted: that finishes on its own";
    too_short: Conflict = "Not enough content to compact: keep working and try again later";
    no_shell: Conflict = "That command is not running in the foreground any more";
    child_compacting: Conflict = "A subagent of this session is compacting: delete the session when that ends";
    child_running: Conflict = "A subagent of this session has not stopped: delete the session again in a moment";
    steer_gone: Gone = "The message was already sent: it is in the conversation now";
    bad_mode: Invalid = "The mode is not plan or execute";
    no_question: NotFound = "That question is no longer open: the turn moved on";
    not_ready: Conflict = "The model is not loaded yet: send a message in this session first";
    no_draft: Conflict = "The model did not write a message: try again";
    follows_global: Invalid = "This conversation follows the global permissions";
    bad_permissions: Invalid = "Permissions must be ask, allowlist or full";
}

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new(Class::Invalid, message)
}
