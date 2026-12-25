//! Talks to one model server. This crate holds the types a turn is made of, the
//! event stream reader and the registry of protocols. Each protocol registers
//! itself from its own file. Nothing here knows sessions, tools or permissions.

mod backend;
mod client;
mod errors;
mod pool;
mod protocols;
mod registry;
mod stream;
mod types;

pub use backend::{Backend, Future, Info, Model, OnEvent, Props, Ready};
pub use client::Client;
pub use errors::{Error, kind};
pub use pool::{Pool, key};
pub use registry::{Spec, default_protocol, is_protocol, protocol_names, protocols, sampling};
pub use stream::{
    Event, FINISH_LENGTH, FINISH_STOP, FINISH_TOOL_CALLS, Reply, cut_off, unparsed_tool_call,
};
pub use types::*;

#[cfg(test)]
mod tests;
