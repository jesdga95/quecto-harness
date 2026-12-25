use crate::http::SESSION_EXPIRED;

/// Which way a request to a server failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Canceled,
    Deadline,
    /// The connection has ended.
    Closed,
    /// The server answered with a JSON-RPC error of this code.
    Rpc(i64),
    Other,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
}

const CLOSED: &str = "the server connection is closed";

impl Error {
    pub(crate) fn other(message: impl Into<String>) -> Error {
        Error {
            kind: Kind::Other,
            message: message.into(),
        }
    }

    pub(crate) fn canceled() -> Error {
        Error {
            kind: Kind::Canceled,
            message: "context canceled".into(),
        }
    }

    pub(crate) fn deadline() -> Error {
        Error {
            kind: Kind::Deadline,
            message: "context deadline exceeded".into(),
        }
    }

    /// The connection ended, for the reason given where one is known.
    pub(crate) fn closed(reason: &str) -> Error {
        let message = if reason.is_empty() {
            CLOSED.to_owned()
        } else {
            format!("{CLOSED}: {reason}")
        };
        Error {
            kind: Kind::Closed,
            message,
        }
    }

    /// Whether the server refused the request because it no longer knows the
    /// session. The request was not carried out.
    pub(crate) fn session_expired(&self) -> bool {
        self.kind == Kind::Closed && self.reason() == SESSION_EXPIRED
    }

    pub(crate) fn within(self, what: &str) -> Error {
        Error {
            message: format!("{what}: {}", self.message),
            ..self
        }
    }

    /// The reason a connection ended, without the words that say it did.
    pub(crate) fn reason(&self) -> &str {
        self.message
            .strip_prefix(CLOSED)
            .and_then(|rest| rest.strip_prefix(": "))
            .unwrap_or(&self.message)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
