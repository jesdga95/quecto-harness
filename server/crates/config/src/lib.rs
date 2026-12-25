//! Owns the state directory: config.json, allowlist.json, mcp.json, memory.md
//! and the atomic write used by everything that persists. Nothing is written
//! into a project folder.

mod address;
mod atomic;
mod file;
mod lock;
mod mcp;
mod memory;
mod paths;
mod store;
mod types;

pub use address::valid_address;
pub use atomic::{write_atomic, write_atomic_no_sync};
pub use file::{File, FileAgent, FileSearch, FileSearchAccount};
pub use lock::{Lock, lock_sessions, lock_state};
pub use mcp::{FileMcp, FileMcpServer, MAX_MCP_TIMEOUT_S, resolve_mcp};
pub use mcp_types::{Server as McpServer, Transport};
pub use memory::MAX_MEMORY_BYTES;
pub use paths::Paths;
pub use store::{Store, normalise_command, resolve_project};
pub use types::*;

/// What a change to the state can fail with. The text is shown to a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NoSuchAgent,
    /// A save was made against notes that are no longer held.
    MemoryChanged,
    /// memory.md is not a regular file, and saving would lose what it holds.
    MemoryNotFile(String),
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Error::NoSuchAgent => "No agent with that id: it may have been deleted",
            Error::MemoryChanged => {
                "Memory changed since it was opened: reopen Settings and try again"
            }
            Error::MemoryNotFile(text) | Error::Other(text) => text,
        })
    }
}

impl std::error::Error for Error {}

fn fail<T>(text: impl Into<String>) -> Result<T, Error> {
    Err(Error::Other(text.into()))
}

#[cfg(test)]
mod tests;
