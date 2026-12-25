//! What the client needs from the thing it talks to. HTTP and the scripted mock
//! both implement it.

use crate::ApiError;
use futures::channel::mpsc::UnboundedReceiver;
use futures::future::BoxFuture;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: &'static str,
    /// The path and query, percent encoded.
    pub path: String,
    pub body: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum ConnEvent {
    Open,
    Message {
        name: String,
        data: String,
    },
    /// The stream ended. A status means the server refused to open it.
    Closed(Option<u16>),
}

/// One open event stream. Dropping it closes the connection.
pub struct Connection {
    pub events: UnboundedReceiver<ConnEvent>,
    pub guard: Box<dyn Send + Sync>,
}

pub trait Transport: Send + Sync {
    fn request(&self, request: Request) -> BoxFuture<'static, Result<Response, ApiError>>;
    fn connect(&self, path: String) -> Connection;
    fn sleep(&self, time: Duration) -> BoxFuture<'static, ()>;
}
