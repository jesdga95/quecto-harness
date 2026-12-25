//! JSON-RPC 2.0 frames.

use gostd::{Raw, go_struct};

pub(crate) const METHOD_NOT_FOUND: i64 = -32601;

/// The most bytes of one incoming frame.
pub(crate) const MAX_FRAME: usize = 4 << 20;

go_struct! {
    /// A response has an id and a result or an error, a request an id and a
    /// method, a notification a method alone. The id stays as written, since
    /// the answer to a server's request echoes the same token.
    pub struct Message {
        pub jsonrpc: String => "jsonrpc",
        pub id: Raw => "id" omitempty,
        pub method: String => "method" omitempty,
        pub params: Raw => "params" omitempty,
        pub result: Raw => "result" omitempty,
        pub error: Option<RpcError> => "error" omitempty,
    }

    pub struct RpcError {
        pub code: i64 => "code",
        pub message: String => "message",
        pub data: Raw => "data" omitempty,
    }
}

impl Message {
    pub fn is_response(&self) -> bool {
        self.id.is_some() && self.method.is_empty()
    }

    pub fn is_request(&self) -> bool {
        self.id.is_some() && !self.method.is_empty()
    }

    /// Reads one frame. None for one that is not JSON-RPC.
    pub fn read(raw: &[u8]) -> Option<Message> {
        let m: Message = gostd::from_slice(raw).ok()?;
        (!m.method.is_empty() || m.id.is_some()).then_some(m)
    }
}

/// Reads one body that holds a message or a batch of them.
pub(crate) fn decode_frames(raw: &[u8]) -> Vec<Message> {
    let text = gostd::lossy(raw);
    match serde_json::from_str::<Vec<Box<serde_json::value::RawValue>>>(&text) {
        Ok(batch) => batch
            .iter()
            .filter_map(|b| Message::read(b.get().as_bytes()))
            .collect(),
        Err(_) => Message::read(raw).into_iter().collect(),
    }
}
