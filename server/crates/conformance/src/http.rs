//! The HTTP client of the runner. It follows no redirects, sends the headers it
//! is given and reads an event stream as it arrives.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

pub struct Reply {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body: Body,
}

impl Reply {
    /// The first value of a header, or empty.
    pub fn header(&self, name: &str) -> &str {
        let mut all = self.headers.iter();
        all.find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v)
    }
}

enum Length {
    Fixed(usize),
    /// Bytes left of the current chunk, and whether the last one was seen.
    Chunked(usize, bool),
    Close,
}

pub struct Body {
    conn: BufReader<TcpStream>,
    length: Length,
    /// When reading gives up, however much is still arriving.
    deadline: Option<Instant>,
}

impl Read for Body {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.conn.get_ref().set_read_timeout(Some(left))?;
        }
        let limit = match &mut self.length {
            Length::Close => out.len(),
            Length::Fixed(left) => out.len().min(*left),
            Length::Chunked(_, true) => return Ok(0),
            Length::Chunked(left, done) => {
                if *left == 0 {
                    let mut line = String::new();
                    while line.trim().is_empty() {
                        line.clear();
                        if self.conn.read_line(&mut line)? == 0 {
                            return Err(io::ErrorKind::UnexpectedEof.into());
                        }
                    }
                    let size = line.trim().split(';').next().unwrap_or_default();
                    *left = usize::from_str_radix(size, 16).map_err(io::Error::other)?;
                    if *left == 0 {
                        *done = true;
                        return Ok(0);
                    }
                }
                out.len().min(*left)
            }
        };
        if limit == 0 {
            return Ok(0);
        }
        let n = self.conn.read(&mut out[..limit])?;
        match &mut self.length {
            Length::Close => {}
            _ if n == 0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            Length::Fixed(left) | Length::Chunked(left, _) => *left -= n,
        }
        Ok(n)
    }
}

/// Sends one request on a connection of its own. A Host among the headers
/// replaces the address. `open` is handed the socket, for another thread to
/// close.
pub fn send(
    addr: &str,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Option<Duration>,
    open: impl FnOnce(TcpStream),
) -> io::Result<Reply> {
    let conn = TcpStream::connect(addr)?;
    conn.set_read_timeout(timeout)?;
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut head = format!("{method} {target} HTTP/1.1\r\n");
    let host = headers.iter().find(|(n, _)| *n == "Host");
    head += &format!("Host: {}\r\n", host.map_or(addr, |(_, v)| v));
    head += "User-Agent: Go-http-client/1.1\r\n";
    for (name, value) in headers.iter().filter(|(n, _)| *n != "Host") {
        head += &format!("{name}: {value}\r\n");
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT") {
        head += &format!("Content-Length: {}\r\n", body.len());
    }
    head += "\r\n";
    let mut out = conn.try_clone()?;
    // A refusal may be sent before the body has been read.
    let _ = out
        .write_all(head.as_bytes())
        .and_then(|()| out.write_all(body));
    open(out);
    let mut conn = BufReader::new(conn);
    let mut line = String::new();
    conn.read_line(&mut line)?;
    let status = line.split_whitespace().nth(1).and_then(|s| s.parse().ok());
    let status = status.ok_or_else(|| io::Error::other("no status line"))?;
    let mut headers = Vec::new();
    loop {
        line.clear();
        conn.read_line(&mut line)?;
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    let mut reply = Reply {
        status,
        headers,
        body: Body {
            conn,
            length: Length::Close,
            deadline,
        },
    };
    let length = reply.header("content-length").parse();
    reply.body.length = if status == 204 || status == 304 {
        Length::Fixed(0)
    } else if reply.header("transfer-encoding") == "chunked" {
        Length::Chunked(0, false)
    } else {
        length.map_or(Length::Close, Length::Fixed)
    };
    Ok(reply)
}
