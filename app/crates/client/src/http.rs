//! HTTP/1.1 over loopback. Each request and each stream has its own connection
//! and thread, so no async runtime is needed.

use crate::ApiError;
use crate::transport::{ConnEvent, Connection, Request, Response, Transport};
use futures::FutureExt;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(5);
/// The largest body read: the server refuses nothing this side of it.
const MAX_BODY: u64 = 1 << 30;

#[derive(Clone)]
pub struct Http {
    address: SocketAddr,
    token: Arc<str>,
}

impl Http {
    /// A harness at a loopback address, such as 127.0.0.1:8765.
    pub fn new(host: &str, token: &str) -> anyhow::Result<Http> {
        let address = host
            .to_socket_addrs()?
            .find(|a| a.ip().is_loopback())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "{host} is not a loopback address: the app talks to this machine only"
                )
            })?;
        if token.chars().any(|c| c.is_control() || c == ' ') {
            anyhow::bail!("The token holds characters no token has: run quecto-harness open");
        }
        Ok(Http {
            address,
            token: token.into(),
        })
    }

    /// Reads the address the harness prints, http://host:port/?token=...
    /// A wildcard host is reached on loopback.
    pub fn from_url(url: &str) -> anyhow::Result<Http> {
        let rest = url
            .trim()
            .strip_prefix("http://")
            .ok_or_else(|| anyhow::anyhow!("Not an http address: {url}"))?;
        let (host, query) = rest.split_once('/').unwrap_or((rest, ""));
        let token = query
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix("token="))
            .unwrap_or("");
        let host = match host.parse::<SocketAddr>() {
            Ok(a) if a.ip().is_unspecified() => {
                SocketAddr::new(IpAddr::from([127, 0, 0, 1]), a.port()).to_string()
            }
            _ => host.to_owned(),
        };
        Http::new(&host, token)
    }

    /// The harness serving a state folder, from the url file it writes.
    pub fn from_home(home: &Path) -> anyhow::Result<Http> {
        let path = home.join("url");
        let url = std::fs::read_to_string(&path).map_err(|e| {
            anyhow::anyhow!("Read {}: {e}. Start quecto-harness first", path.display())
        })?;
        Http::from_url(&url)
    }

    fn send(&self, stream: &mut TcpStream, request: &Request) -> io::Result<()> {
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n",
            request.method, request.path, self.address, self.token
        );
        if let Some(body) = &request.body {
            head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ));
        } else if request.method != "GET" {
            head.push_str("Content-Length: 0\r\n");
        }
        head.push_str("\r\n");
        let mut out = head.into_bytes();
        out.extend_from_slice(request.body.as_deref().unwrap_or_default());
        stream.write_all(&out)
    }

    fn connect_socket(&self) -> io::Result<TcpStream> {
        let stream = TcpStream::connect_timeout(&self.address, CONNECT)?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    fn exchange(&self, request: &Request) -> Result<Response, ApiError> {
        let mut stream = self.connect_socket().map_err(|_| ApiError::unsent())?;
        let run = || -> io::Result<Response> {
            let sent = self.send(&mut stream, request);
            let mut reader = BufReader::new(stream);
            // A server that refuses a large body answers before reading it all.
            let head = read_head(&mut reader);
            if head.is_err() {
                sent?;
            }
            let head = head?;
            let mut body = Vec::new();
            if request.method != "HEAD" && head.status != 204 && head.status != 304 {
                head.body(reader).take(MAX_BODY).read_to_end(&mut body)?;
            }
            Ok(Response {
                status: head.status,
                content_type: head.content_type,
                body,
            })
        };
        run().map_err(|_| ApiError::unreachable())
    }
}

struct Head {
    status: u16,
    content_type: String,
    length: Option<u64>,
    chunked: bool,
}

impl Head {
    fn body<R: BufRead + 'static>(&self, reader: R) -> Box<dyn Read> {
        match (self.chunked, self.length) {
            (true, _) => Box::new(Chunked {
                inner: reader,
                left: 0,
                done: false,
            }),
            (false, Some(n)) => Box::new(Exact {
                inner: reader,
                left: n,
            }),
            (false, None) => Box::new(reader),
        }
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

fn read_line(r: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    if r.take(64 * 1024).read_line(&mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

fn read_head(r: &mut impl BufRead) -> io::Result<Head> {
    let status = read_line(r)?
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("status line"))?;
    let mut head = Head {
        status,
        content_type: String::new(),
        length: None,
        chunked: false,
    };
    loop {
        let line = read_line(r)?;
        if line.is_empty() {
            return Ok(head);
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-type" => head.content_type = value.to_owned(),
            "content-length" => head.length = value.parse().ok(),
            "transfer-encoding" => head.chunked = value.eq_ignore_ascii_case("chunked"),
            _ => {}
        }
    }
}

/// A body of a known length that ends early is an error rather than a short body.
struct Exact<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        if want == 0 {
            return Ok(0);
        }
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= n as u64;
        Ok(n)
    }
}

struct Chunked<R> {
    inner: R,
    left: u64,
    done: bool,
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            let line = read_line(&mut self.inner)?;
            let size = line.split(';').next().unwrap_or("").trim();
            self.left = u64::from_str_radix(size, 16).map_err(|_| bad("chunk size"))?;
            if self.left == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= n as u64;
        if self.left == 0 {
            read_line(&mut self.inner)?;
        }
        Ok(n)
    }
}

/// Splits an event stream into its messages, as a browser does.
pub struct SseParser {
    name: String,
    data: String,
    has_data: bool,
}

impl SseParser {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        SseParser {
            name: String::new(),
            data: String::new(),
            has_data: false,
        }
    }

    /// Takes one line without its ending, and answers a message on a blank one.
    pub fn line(&mut self, line: &str) -> Option<(String, String)> {
        if line.is_empty() {
            let name = std::mem::take(&mut self.name);
            let data = std::mem::take(&mut self.data);
            return std::mem::take(&mut self.has_data).then_some((name, data));
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => value.clone_into(&mut self.name),
            "data" => {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            _ => {}
        }
        None
    }
}

#[derive(Default)]
struct Socket {
    stream: Option<TcpStream>,
    closed: bool,
}

struct Guard(Arc<Mutex<Socket>>);

impl Drop for Guard {
    fn drop(&mut self) {
        let mut socket = self.0.lock().unwrap_or_else(|e| e.into_inner());
        socket.closed = true;
        if let Some(stream) = socket.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Transport for Http {
    fn request(&self, request: Request) -> BoxFuture<'static, Result<Response, ApiError>> {
        let (tx, rx) = oneshot::channel();
        let http = self.clone();
        let spawned = std::thread::Builder::new()
            .name("harness-request".into())
            .spawn(move || {
                let _ = tx.send(http.exchange(&request));
            });
        async move {
            spawned.map_err(|_| ApiError::unsent())?;
            rx.await.unwrap_or_else(|_| Err(ApiError::unreachable()))
        }
        .boxed()
    }

    fn connect(&self, path: String) -> Connection {
        let (tx, events) = mpsc::unbounded();
        let socket = Arc::new(Mutex::new(Socket::default()));
        let (http, shared) = (self.clone(), socket.clone());
        let fail = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("harness-events".into())
            .spawn(move || {
                let run = || -> io::Result<Option<u16>> {
                    let mut stream = http.connect_socket()?;
                    {
                        let mut held = shared.lock().unwrap_or_else(|e| e.into_inner());
                        if held.closed {
                            return Ok(None);
                        }
                        held.stream = Some(stream.try_clone()?);
                    }
                    http.send(
                        &mut stream,
                        &Request {
                            method: "GET",
                            path,
                            body: None,
                        },
                    )?;
                    let mut reader = BufReader::new(stream);
                    let head = read_head(&mut reader)?;
                    if head.status != 200 {
                        return Ok(Some(head.status));
                    }
                    let _ = tx.unbounded_send(ConnEvent::Open);
                    let mut body = BufReader::new(head.body(reader));
                    let mut parser = SseParser::new();
                    let mut line = Vec::new();
                    loop {
                        line.clear();
                        if body.read_until(b'\n', &mut line)? == 0 || line.last() != Some(&b'\n') {
                            return Ok(None);
                        }
                        let text = String::from_utf8_lossy(&line);
                        if let Some((name, data)) = parser.line(text.trim_end_matches(['\r', '\n']))
                            && tx
                                .unbounded_send(ConnEvent::Message { name, data })
                                .is_err()
                        {
                            return Ok(None);
                        }
                    }
                };
                let status = run().unwrap_or(None);
                let _ = tx.unbounded_send(ConnEvent::Closed(status));
            });
        if spawned.is_err() {
            let _ = fail.unbounded_send(ConnEvent::Closed(None));
        }
        Connection {
            events,
            guard: Box::new(Guard(socket)),
        }
    }

    fn sleep(&self, time: Duration) -> BoxFuture<'static, ()> {
        let (tx, rx) = oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(time);
            let _ = tx.send(());
        });
        async move {
            let _ = rx.await;
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_and_short_bodies() {
        let mut body = Chunked {
            inner: &b"4;x=1\r\nabcd\r\n2\r\nef\r\n0\r\n\r\n"[..],
            left: 0,
            done: false,
        };
        let mut out = String::new();
        body.read_to_string(&mut out).unwrap();
        assert_eq!(out, "abcdef");
        let mut short = Exact {
            inner: &b"ab"[..],
            left: 3,
        };
        assert!(short.read_to_end(&mut Vec::new()).is_err());
        let mut cut = Chunked {
            inner: &b"4\r\nab"[..],
            left: 0,
            done: false,
        };
        assert!(cut.read_to_end(&mut Vec::new()).is_err());
    }

    #[test]
    fn sse_lines() {
        let mut p = SseParser::new();
        assert_eq!(p.line(":ping"), None);
        assert_eq!(p.line(""), None);
        p.line("id: 3");
        p.line("event: delta");
        p.line("data: {\"a\":1}");
        assert_eq!(p.line(""), Some(("delta".into(), "{\"a\":1}".into())));
        p.line("data:x");
        p.line("data: y");
        assert_eq!(p.line(""), Some((String::new(), "x\ny".into())));
    }

    #[test]
    fn only_loopback() {
        assert!(Http::new("192.0.2.1:80", "t").is_err());
        assert!(Http::from_url("http://0.0.0.0:8765/?token=abc").is_ok());
        assert!(Http::from_url("https://127.0.0.1:1/?token=a").is_err());
    }
}
