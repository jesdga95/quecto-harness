use crate::ErrorKind;
use gohttp::Cause;
use gostd::quote;
use std::time::Duration;

/// Every failure this crate returns, worded for the reader. `status` is zero
/// when no response was received, and `body` holds the first 8 KiB of a
/// refused one. An empty kind is an error a caller's own callback returned.
#[derive(Debug, Clone, Default)]
pub struct Error {
    pub kind: ErrorKind,
    pub status: i64,
    pub message: String,
    pub body: Vec<u8>,
    /// The request that failed. It stays out of the message.
    pub op: &'static str,
    /// How long the server asked to be left alone, or zero.
    pub retry_after: Duration,
    canceled: bool,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// The kind of a failure, or empty when there was none.
pub fn kind<T>(result: &Result<T, Error>) -> ErrorKind {
    result
        .as_ref()
        .err()
        .map_or_else(ErrorKind::default, |e| e.kind.clone())
}

impl Error {
    pub fn new(kind: ErrorKind, op: &'static str, message: impl Into<String>) -> Self {
        Error {
            kind,
            op,
            message: message.into(),
            ..Error::default()
        }
    }

    /// Whether the request ended because this harness ended it, or because
    /// the time allowed for headers ran out.
    pub fn canceled(&self) -> bool {
        self.canceled || self.kind == ErrorKind::Canceled
    }

    /// What the server said about a refused request, or empty.
    pub fn reason(&self) -> String {
        server_message(&self.body)
    }

    pub(crate) fn cancelled(op: &'static str) -> Self {
        Error {
            canceled: true,
            ..Error::new(ErrorKind::Canceled, op, "The request was cancelled")
        }
    }

    /// A request that failed before a whole reply arrived.
    pub(crate) fn transport(op: &'static str, base_url: &str, e: &gohttp::Error) -> Self {
        let message = match e.cause {
            Cause::Canceled | Cause::HeaderTimeout => return Error::cancelled(op),
            Cause::UnexpectedEof => format!("Reach {base_url}: {e}"),
            Cause::Network | Cause::Request | Cause::Reply => format!(
                "Reach {base_url}: the model server is not answering, check it is running and that the address is right"
            ),
        };
        Error::new(ErrorKind::Unreachable, op, message)
    }

    /// A reply with a status that is not a success.
    pub(crate) fn refused(
        op: &'static str,
        base_url: &str,
        model: &str,
        status: u16,
        body: Vec<u8>,
    ) -> Self {
        let msg = server_message(&body);
        let lower = msg.to_lowercase();
        let missing = status == 400 && lower.contains("model") && lower.contains("not found");
        let said = |d: &str| fallback(&msg, d).to_owned();
        let (kind, message) = match status {
            401 | 403 => (
                ErrorKind::Auth,
                format!(
                    "Authenticate with {base_url}: the key was rejected, check the API key for this address"
                ),
            ),
            _ if status == 404 || missing => (ErrorKind::NotFound, not_on(model, base_url)),
            429 => (
                ErrorKind::Busy,
                format!(
                    "The model server is limiting requests: send the message again in a moment ({})",
                    said("rate limited")
                ),
            ),
            529 => (
                ErrorKind::Busy,
                format!(
                    "The model server is overloaded: send the message again in a moment ({})",
                    said("overloaded")
                ),
            ),
            503 if lower.contains("loading") => (
                ErrorKind::ModelLoading,
                format!(
                    "Model {} is loading: send the message again in a moment",
                    quote(model)
                ),
            ),
            400..500 => (
                ErrorKind::BadRequest,
                format!(
                    "The model server refused the request: {}",
                    said("no reason given")
                ),
            ),
            _ => (
                ErrorKind::Upstream,
                format!(
                    "The model server failed: {}",
                    said(&format!("status {status}"))
                ),
            ),
        };
        Error {
            status: i64::from(status),
            body,
            ..Error::new(kind, op, message)
        }
    }

    /// Reads a Retry-After header given in seconds.
    pub(crate) fn with_retry_after(mut self, header: &str) -> Self {
        if let Ok(n) = header.trim().parse::<i64>()
            && n > 0
        {
            self.retry_after = Duration::from_secs(n.unsigned_abs());
        }
        self
    }

    /// Turns a refused request into an overflow when the protocol recognises
    /// the body as one.
    pub(crate) fn mark_overflow(mut self, is_overflow: impl Fn(&[u8]) -> bool) -> Self {
        if self.kind == ErrorKind::BadRequest && is_overflow(&self.body) {
            self.kind = ErrorKind::ContextOverflow;
            "The conversation is longer than the model's context window: compact it or start a new session"
                .clone_into(&mut self.message);
        }
        self
    }

    /// A request that could not be rendered.
    pub(crate) fn build(e: impl std::fmt::Display) -> Self {
        Error::new(
            ErrorKind::BadRequest,
            "chat",
            format!("Build the request: {e}"),
        )
    }

    pub(crate) fn early_close() -> Self {
        Error::new(
            ErrorKind::Upstream,
            "chat",
            "The model server closed the stream early: send the message again",
        )
    }

    pub(crate) fn stalled(waited: Duration) -> Self {
        let message = format!(
            "The model server stopped sending for {} seconds: send the message again",
            waited.as_secs()
        );
        Error::new(ErrorKind::Stalled, "chat", message)
    }

    pub(crate) fn malformed(dropped: usize) -> Self {
        let message =
            format!("The model server sent nothing usable: {dropped} frames could not be read");
        Error::new(ErrorKind::Malformed, "chat", message)
    }

    /// A reply sent whole that could not be read to its end.
    pub(crate) fn unread(e: &gohttp::Error) -> Self {
        Error {
            canceled: e.cause == Cause::Canceled,
            ..Error::new(ErrorKind::Malformed, "chat", format!("Read the reply: {e}"))
        }
    }

    /// A failure the server reported inside a reply.
    pub(crate) fn upstream(message: &str) -> Self {
        let message = fallback(message, "no reason given");
        Error::new(
            ErrorKind::Upstream,
            "chat",
            format!("The model server failed: {message}"),
        )
    }
}

pub(crate) fn not_on(model: &str, base_url: &str) -> String {
    format!(
        "Model {} is not on {base_url}: pick another from the model list",
        quote(model)
    )
}

pub(crate) fn fallback<'a>(text: &'a str, other: &'a str) -> &'a str {
    if text.trim().is_empty() { other } else { text }
}

gostd::go_struct! {
    pub struct ErrorBody {
        pub error: Option<ErrorMessage> => "error",
        pub message: Option<String> => "message",
    }
    pub struct ErrorMessage {
        pub message: Option<String> => "message",
    }
}

/// The readable part of an error body, which most servers put at error.message
/// or message. Any other body is quoted from its start.
fn server_message(body: &[u8]) -> String {
    let body = gostd::trim_bytes(body);
    if let Ok(found) = gostd::from_slice::<ErrorBody>(body)
        && let Some(text) = found.error.and_then(|e| e.message).or(found.message)
    {
        return text;
    }
    gostd::lossy(&body[..body.len().min(300)]).into_owned()
}
