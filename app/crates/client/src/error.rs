use std::fmt;

/// Every failed call. Status 0 is a request that never reached the harness, and
/// 401 one the token did not open.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
    /// The request never left, so the harness cannot have acted on it.
    pub unsent: bool,
}

pub const UNREACHABLE: &str = "The harness is not reachable";

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        ApiError {
            status,
            message: message.into(),
            unsent: false,
        }
    }
    pub fn unreachable() -> Self {
        ApiError::new(0, UNREACHABLE)
    }

    /// No connection could be made.
    pub fn unsent() -> Self {
        ApiError {
            unsent: true,
            ..ApiError::unreachable()
        }
    }

    pub(crate) fn from_response(status: u16, body: &[u8]) -> Self {
        let message = match status {
            401 => "Not authorized: run quecto-harness open".to_owned(),
            502..=504 => UNREACHABLE.to_owned(),
            _ => serde_json::from_slice::<protocol::ErrorReply>(body)
                .ok()
                .map(|e| e.error)
                .filter(|e| !e.is_empty())
                .unwrap_or_else(|| format!("{status} {}", reason(status))),
        };
        ApiError {
            status,
            message,
            unsent: false,
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        413 => "Request Entity Too Large",
        415 => "Unsupported Media Type",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        _ => "Request failed",
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}
