use gostd::errno;
use std::error::Error as StdError;
use std::io;

/// Why a request or the reading of its reply ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The caller cancelled it.
    Canceled,
    /// The server sent no headers in the time allowed.
    HeaderTimeout,
    /// The body ended before all of it arrived.
    UnexpectedEof,
    /// The connection failed, or could not be made.
    Network,
    /// The request could not be sent as it stands.
    Request,
    /// The server's reply could not be followed.
    Reply,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub cause: Cause,
    pub(crate) text: String,
    pub(crate) closed: bool,
    pub(crate) reused: bool,
}

impl Error {
    pub(crate) fn new(cause: Cause, text: impl Into<String>) -> Self {
        Error {
            cause,
            text: text.into(),
            closed: false,
            reused: false,
        }
    }

    pub(crate) fn canceled() -> Self {
        Error::new(Cause::Canceled, "context canceled")
    }

    /// Whether a kept-alive connection turned out to be closed when the
    /// request was sent on it, so sending the request again is safe.
    pub fn closed_underneath(&self) -> bool {
        self.closed && self.reused
    }

    /// A failure while a reply was read.
    pub(crate) fn reading(e: &(dyn StdError + 'static)) -> Self {
        match io_error(e) {
            Some(io) if io.kind() == io::ErrorKind::UnexpectedEof => {
                Error::new(Cause::UnexpectedEof, "unexpected EOF")
            }
            Some(io) if io.raw_os_error().is_some() => {
                Error::new(Cause::Network, format!("read tcp: read: {}", errno(io)))
            }
            _ if incomplete(e) => Error::new(Cause::UnexpectedEof, "unexpected EOF"),
            _ => Error::new(Cause::Reply, last(e)),
        }
    }

    /// A failure before the headers of a reply arrived.
    pub(crate) fn sending(e: &(dyn StdError + 'static), connecting: bool, host: &str) -> Self {
        let io = io_error(e);
        if connecting {
            let text = match io {
                Some(io) if io.raw_os_error().is_some() => {
                    format!("dial tcp {host}: connect: {}", errno(io))
                }
                Some(io) if io.kind() == io::ErrorKind::TimedOut => {
                    format!("dial tcp {host}: i/o timeout")
                }
                _ if chain(e).any(|e| e.to_string() == "dns error") => {
                    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
                    format!("dial tcp: lookup {name}: no such host")
                }
                _ => last(e),
            };
            return Error::new(Cause::Network, text);
        }
        let closed = incomplete(e)
            || io.is_some_and(|io| {
                matches!(
                    io.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                )
            });
        let text = match io {
            Some(io) if io.raw_os_error().is_some() => format!("read tcp: read: {}", errno(io)),
            _ if closed => "EOF".to_owned(),
            _ => last(e),
        };
        Error {
            closed,
            ..Error::new(Cause::Network, text)
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl StdError for Error {}

type Link<'a> = &'a (dyn StdError + 'static);

fn chain(e: Link<'_>) -> impl Iterator<Item = Link<'_>> {
    fn source<'a>(e: &Link<'a>) -> Option<Link<'a>> {
        let e: Link<'a> = *e;
        e.source()
    }
    std::iter::successors(Some(e), source)
}

fn io_error<'a>(e: &'a (dyn StdError + 'static)) -> Option<&'a io::Error> {
    chain(e).filter_map(|e| e.downcast_ref()).last()
}

fn incomplete(e: &(dyn StdError + 'static)) -> bool {
    chain(e)
        .filter_map(|e| e.downcast_ref::<hyper::Error>())
        .any(|e| e.is_incomplete_message() || e.is_canceled() || e.is_closed())
}

fn last(e: &(dyn StdError + 'static)) -> String {
    chain(e).last().unwrap_or(e).to_string()
}
