//! A Model Context Protocol client for tools alone: it starts a server, lists
//! its tools and calls them, over stdio or Streamable HTTP. It declares no
//! client capabilities and answers any request a server sends it, other than
//! ping, as a method it does not have.

mod client;
mod error;
mod http;
mod jsonrpc;
mod manager;
mod result;
mod stdio;

pub use client::{CallResult, Client, Content, Options, ResourceContents, ServerInfo, Tool};
pub use error::{Error, Kind};
pub use manager::{CallError, Manager, ServerStatus, State};
pub use mcp_types::{HttpSpec, Offered, Rendered, Server, Spec, StdioSpec, Transport};
pub use result::{MAX_IMAGES, render};

#[cfg(test)]
mod tests;
