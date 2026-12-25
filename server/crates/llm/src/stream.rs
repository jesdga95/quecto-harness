use crate::client::MAX_BODY;
use crate::{Error, OnEvent, Timings, ToolCall, Usage};
use gohttp::Response;
use gostd::Raw;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// The largest event payload. A larger one is dropped and reading goes on at
/// the next blank line.
const MAX_FRAME: usize = 1 << 20;
/// An unfinished line this long is discarded as it arrives.
const MAX_PENDING: usize = MAX_FRAME + (64 << 10);

/// The finish reasons a protocol reports. One that names them otherwise
/// translates to these, and a reason none of them covers is passed on.
pub const FINISH_STOP: &str = "stop";
pub const FINISH_LENGTH: &str = "length";
pub const FINISH_TOOL_CALLS: &str = "tool_calls";

/// Whether a finish reason says the reply hit its token limit.
pub fn cut_off(reason: &str) -> bool {
    reason == FINISH_LENGTH
}

/// Whether text carries a tool call the server left in the content. The list
/// is fixed: a syntax not named here reads as ordinary text.
pub fn unparsed_tool_call(text: &str) -> bool {
    [
        "<tool_call>",
        "<function=",
        "[TOOL_CALLS]",
        "<|python_tag|>",
    ]
    .iter()
    .any(|m| text.contains(m))
}

/// One decoded piece of a reply.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Content(String),
    Reasoning(String),
    /// The id and name as gathered so far, and the arguments of this piece alone.
    ToolCall {
        index: i64,
        id: String,
        name: String,
        arguments: String,
    },
    Finish(String),
    Usage(Usage),
    Timings(Timings),
}

impl Event {
    /// Whether the event is part of the generation, as opposed to one that
    /// opens or closes the reply.
    pub fn carries_output(&self) -> bool {
        matches!(
            self,
            Event::Content(_) | Event::Reasoning(_) | Event::ToolCall { .. }
        )
    }
}

/// The assembled reply. `chunks` and `dropped` count the frames that could be
/// read and those that could not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reply {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: String,
    pub usage: Option<Usage>,
    pub timings: Option<Timings>,
    pub chunks: usize,
    pub dropped: usize,
    /// The protocol's own record of the reply, for one that must be sent the
    /// reply back as it came.
    pub replay: Raw,
}

/// Folds the frames of one reply. Each protocol brings its own, since each
/// shapes its frames differently.
pub(crate) trait Sink: Send {
    /// Decodes one payload and reports whether the stream is over.
    fn dispatch(&mut self, payload: &[u8], on: OnEvent<'_>) -> Result<bool, Error>;
    /// Reads a reply from a server that did not stream.
    fn whole(&mut self, raw: &[u8], on: OnEvent<'_>) -> Result<(), Error>;
    /// Counts a frame that could not be read.
    fn drop_frame(&mut self);
    /// The error the server sent inside the stream.
    fn failure(&mut self) -> Option<Error>;
    fn reply(&self) -> Reply;
}

/// Reads a reply to its end.
pub(crate) async fn read<S: Sink>(
    cancel: &CancellationToken,
    resp: Response,
    (first, rest): (Duration, Duration),
    mut sink: S,
    on: OnEvent<'_>,
) -> (Reply, Result<(), Error>) {
    let streamed = resp.header("content-type").contains("text/event-stream");
    let mut body = Watched {
        cancel,
        resp,
        limit: first,
        rest,
        deadline: Instant::now() + first,
    };
    let end = if streamed {
        read_stream(&mut body, &mut sink, on).await
    } else {
        read_whole(&mut body, &mut sink, on).await
    };
    (sink.reply(), end)
}

/// A reply that ends when it stops arriving. Every read that brings bytes
/// starts the wait again, and the wait shortens once the reply carries output.
struct Watched<'a> {
    cancel: &'a CancellationToken,
    resp: Response,
    limit: Duration,
    rest: Duration,
    deadline: Instant,
}

enum Stop {
    Stalled(Duration),
    Failed(gohttp::Error),
}

impl Watched<'_> {
    async fn chunk(&mut self) -> Result<Option<impl AsRef<[u8]> + use<>>, Stop> {
        let read = tokio::select! {
            biased;
            () = tokio::time::sleep_until(self.deadline), if !self.cancel.is_cancelled() => {
                return Err(Stop::Stalled(self.limit));
            }
            read = self.resp.body.chunk(self.cancel) => read.map_err(Stop::Failed)?,
        };
        self.deadline = Instant::now() + self.limit;
        Ok(read)
    }

    fn output(&mut self) {
        if self.limit != self.rest {
            self.limit = self.rest;
            self.deadline = Instant::now() + self.rest;
        }
    }
}

async fn read_whole<S: Sink>(
    body: &mut Watched<'_>,
    sink: &mut S,
    on: OnEvent<'_>,
) -> Result<(), Error> {
    let mut raw = Vec::new();
    while raw.len() < MAX_BODY {
        match body.chunk().await {
            Ok(Some(data)) => raw.extend_from_slice(data.as_ref()),
            Ok(None) => break,
            Err(Stop::Stalled(waited)) => return Err(Error::stalled(waited)),
            Err(Stop::Failed(e)) => return Err(Error::unread(&e)),
        }
    }
    raw.truncate(MAX_BODY);
    sink.whole(&raw, on)?;
    match sink.reply() {
        r if r.chunks == 0 => Err(Error::malformed(r.dropped)),
        _ => Ok(()),
    }
}

#[derive(PartialEq)]
enum State {
    Idle,
    Event,
    Skip,
}

/// Reads the frames of an event stream. One that cannot be read is counted
/// and skipped, and never ends the stream.
async fn read_stream<S: Sink>(
    body: &mut Watched<'_>,
    sink: &mut S,
    on: OnEvent<'_>,
) -> Result<(), Error> {
    let mut lines = Lines::default();
    let mut state = State::Idle;
    let mut frame: Vec<u8> = Vec::new();
    loop {
        if body.cancel.is_cancelled() {
            return Err(Error::cancelled("chat"));
        }
        let line = match lines.next() {
            Some(line) => line,
            None if lines.ended => break,
            None => {
                match body.chunk().await {
                    Ok(Some(data)) => lines.push(data.as_ref()),
                    Ok(None) => lines.ended = true,
                    Err(Stop::Stalled(waited)) => return Err(Error::stalled(waited)),
                    Err(Stop::Failed(_)) if body.cancel.is_cancelled() => {
                        return Err(Error::cancelled("chat"));
                    }
                    Err(Stop::Failed(_)) => {
                        return Err(match sink.reply() {
                            r if r.chunks == 0 => Error::malformed(r.dropped),
                            _ => Error::early_close(),
                        });
                    }
                }
                continue;
            }
        };
        let Line::Text(line) = line else {
            sink.drop_frame();
            state = State::Skip;
            continue;
        };
        match state {
            State::Idle => {
                if line.is_empty() || line[0] == b':' {
                } else if let Some(data) = field(&line, b"data") {
                    frame.clear();
                    frame.extend_from_slice(data);
                    state = State::Event;
                } else if [&b"event"[..], b"id", b"retry"]
                    .iter()
                    .all(|n| field(&line, n).is_none())
                {
                    sink.drop_frame();
                }
            }
            State::Event if line.is_empty() => {
                state = State::Idle;
                if dispatch(body, sink, &frame, on)? {
                    return sink.failure().map_or(Ok(()), Err);
                }
            }
            State::Event => {
                if let Some(data) = field(&line, b"data") {
                    frame.push(b'\n');
                    frame.extend_from_slice(data);
                    if frame.len() > MAX_FRAME {
                        sink.drop_frame();
                        state = State::Skip;
                    }
                }
            }
            State::Skip => {
                if line.is_empty() {
                    state = State::Idle;
                }
            }
        }
    }

    if state == State::Event && !frame.is_empty() {
        dispatch(body, sink, &frame, on)?;
    }
    if let Some(e) = sink.failure() {
        return Err(e);
    }
    match sink.reply() {
        r if r.chunks == 0 => Err(Error::malformed(r.dropped)),
        r if r.finish_reason.is_empty() => Err(Error::early_close()),
        _ => Ok(()),
    }
}

/// Hands one payload to the sink. The first event that carries output moves
/// the reply onto the shorter wait.
fn dispatch<S: Sink>(
    body: &mut Watched<'_>,
    sink: &mut S,
    frame: &[u8],
    on: OnEvent<'_>,
) -> Result<bool, Error> {
    let mut output = false;
    let stop = sink.dispatch(frame, &mut |event| {
        output |= event.carries_output();
        on(event)
    });
    if output {
        body.output();
    }
    stop
}

/// The value of a line that is this event stream field.
fn field<'a>(line: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    match line.strip_prefix(name)? {
        [] => Some(&[]),
        [b':', b' ', rest @ ..] | [b':', rest @ ..] => Some(rest),
        _ => None,
    }
}

enum Line {
    Text(Vec<u8>),
    /// It was longer than a frame may be, and is gone.
    TooLong,
}

/// Splits what arrives into lines without their endings.
#[derive(Default)]
struct Lines {
    pending: Vec<u8>,
    /// Where the unread part starts, and how much of it holds no newline.
    from: usize,
    seen: usize,
    over: bool,
    ended: bool,
}

impl Lines {
    fn push(&mut self, data: &[u8]) {
        self.pending.drain(..self.from);
        self.from = 0;
        self.pending.extend_from_slice(data);
    }

    fn next(&mut self) -> Option<Line> {
        let unread = &self.pending[self.from..];
        let newline = unread[self.seen..].iter().position(|b| *b == b'\n');
        let Some(at) = newline.map(|i| self.seen + i) else {
            self.seen = unread.len();
            if self.over || self.seen >= MAX_PENDING {
                self.over = true;
                self.from = self.pending.len();
                self.seen = 0;
            } else if self.ended && self.seen > 0 {
                let line = unread.strip_suffix(b"\r").unwrap_or(unread).to_vec();
                self.from = self.pending.len();
                self.seen = 0;
                return Some(Line::Text(line));
            }
            return None;
        };
        let line = &unread[..at];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let long = std::mem::take(&mut self.over) || at + 1 > MAX_FRAME;
        let line = if long {
            Line::TooLong
        } else {
            Line::Text(line.to_vec())
        };
        self.from += at + 1;
        self.seen = 0;
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(chunks: &[&[u8]]) -> Vec<Option<Vec<u8>>> {
        let mut lines = Lines::default();
        let mut out = Vec::new();
        let mut take = |lines: &mut Lines| {
            while let Some(line) = lines.next() {
                out.push(match line {
                    Line::Text(t) => Some(t),
                    Line::TooLong => None,
                });
            }
        };
        for c in chunks {
            lines.push(c);
            take(&mut lines);
        }
        lines.ended = true;
        take(&mut lines);
        out
    }

    #[test]
    fn lines_split_anywhere() {
        let want: Vec<_> = [&b"a"[..], b"", b"bc", b"d\r", b"e"]
            .iter()
            .map(|l| Some(l.to_vec()))
            .collect();
        let text = b"a\r\n\nbc\nd\r\r\ne\r";
        for size in 1..=text.len() {
            let chunks: Vec<&[u8]> = text.chunks(size).collect();
            assert_eq!(split(&chunks), want, "{size}");
        }
    }

    #[test]
    fn long_lines_are_dropped() {
        let line = |n: usize| [vec![b'x'; n], b"\n".to_vec()].concat();
        let sizes = |raw: &[u8]| -> Vec<Option<usize>> {
            split(&raw.chunks(9000).collect::<Vec<_>>())
                .into_iter()
                .map(|l| l.map(|l| l.len()))
                .collect()
        };
        assert_eq!(sizes(&line(MAX_FRAME - 1)), [Some(MAX_FRAME - 1)]);
        assert_eq!(sizes(&[line(MAX_FRAME), line(2)].concat()), [None, Some(2)]);
        assert_eq!(
            sizes(&[line(3 * MAX_FRAME), line(2)].concat()),
            [None, Some(2)]
        );
        assert_eq!(sizes(&vec![b'x'; 2 * MAX_FRAME]), []);
    }

    #[test]
    fn fields_read_with_and_without_the_space() {
        assert_eq!(field(b"data: a", b"data"), Some(&b"a"[..]));
        assert_eq!(field(b"data:  a", b"data"), Some(&b" a"[..]));
        assert_eq!(field(b"data:a", b"data"), Some(&b"a"[..]));
        assert_eq!(field(b"data", b"data"), Some(&b""[..]));
        assert_eq!(field(b"database: a", b"data"), None);
    }

    #[test]
    fn unparsed_tool_calls_are_found() {
        for s in [
            "Now the tests:\n\n<tool_call>\n<function=edit>\n</function>\n</tool_call>",
            "<function=read>",
            "[TOOL_CALLS]",
            "<|python_tag|>",
        ] {
            assert!(unparsed_tool_call(s), "{s}");
        }
        for s in [
            "",
            "The repository has cmd, internal and web.",
            "Use <b>bold</b> here.",
        ] {
            assert!(!unparsed_tool_call(s), "{s}");
        }
    }
}
