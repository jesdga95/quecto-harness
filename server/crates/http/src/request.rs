//! A request as the handlers read it.

use crate::body::{self, Read};
use crate::reply::{self, Reply};
use hyper::body::{Body as _, Bytes, Incoming};
use hyper::header::{self, HeaderName};
use hyper::{Method, Request, StatusCode, Version};
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

/// The most a JSON request may be.
pub const BUDGET: usize = 1 << 20;

/// Decodes percent escapes. One that is not two hex digits stays as written.
pub fn unescape(s: &str, plus: bool) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = bytes.get(i + 1..i + 3)?;
                if !hex.iter().all(u8::is_ascii_hexdigit) {
                    return None;
                }
                let text = std::str::from_utf8(hex).ok()?;
                out.push(u8::from_str_radix(text, 16).ok()?);
                i += 3;
                continue;
            }
            b'+' if plus => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    Some(gostd::lossy(&out).into_owned())
}

pub struct Req {
    pub method: Method,
    /// The path as sent.
    pub raw_path: String,
    pub path: String,
    /// The path's parts, each decoded on its own, so an escaped slash stays
    /// inside its part. None when an escape cannot be decoded.
    pub segments: Option<Vec<String>>,
    /// Cancelled when the reader has gone or the server is stopping.
    pub gone: CancellationToken,
    query: String,
    head: hyper::http::request::Parts,
    body: Incoming,
}

impl Req {
    pub fn new(request: Request<Incoming>, gone: CancellationToken) -> Req {
        let (head, body) = request.into_parts();
        let raw_path = head.uri.path().to_owned();
        Req {
            method: head.method.clone(),
            path: unescape(&raw_path, false).unwrap_or_else(|| raw_path.clone()),
            segments: raw_path
                .split('/')
                .skip(1)
                .map(|s| unescape(s, false))
                .collect(),
            gone,
            query: head.uri.query().unwrap_or_default().to_owned(),
            raw_path,
            head,
            body,
        }
    }

    /// The first value of a header, empty when there is none.
    pub fn header(&self, name: HeaderName) -> &str {
        self.head
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    }

    /// Whether the path leads into the API, which the router answers.
    pub fn is_api(&self) -> bool {
        matches!(self.segments.as_deref(), Some([first, _, ..]) if first == "api")
    }

    /// The status that refuses the Host header, if it has to be refused: none
    /// on HTTP/1.1, more than one, or one holding what no host name can.
    pub fn bad_host(&self) -> bool {
        let mut hosts = self.head.headers.get_all(header::HOST).iter();
        match (hosts.next(), hosts.next()) {
            (None, _) => self.head.version == Version::HTTP_11,
            (Some(host), None) => !host
                .as_bytes()
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"!$%&'()*+,-./:;=@[]_~".contains(b)),
            _ => true,
        }
    }

    /// The server the request names.
    pub fn host(&self) -> &str {
        match self.head.uri.authority() {
            Some(a) => a.as_str(),
            None => self.header(header::HOST),
        }
    }

    /// The Origin header as sent, which need not be text.
    pub fn origin(&self) -> &[u8] {
        self.head
            .headers
            .get(header::ORIGIN)
            .map_or(b"", |v| v.as_bytes())
    }

    /// The first value of a query parameter. A pair that cannot be decoded is
    /// left out.
    pub fn query(&self, name: &str) -> String {
        self.query
            .split('&')
            .filter(|pair| !pair.is_empty() && !pair.contains(';'))
            .find_map(|pair| {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                let value = unescape(v, true)?;
                (unescape(k, true)? == name).then_some(value)
            })
            .unwrap_or_default()
    }

    pub fn raw_query(&self) -> &str {
        &self.query
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.head
            .headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|line| line.split(';'))
            .find_map(|part| {
                let (k, v) = part.trim().split_once('=')?;
                let quoted = v.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
                (k == name).then_some(quoted.unwrap_or(v))
            })
    }

    /// The body up to a limit, and whether that was all of it. A body that
    /// stops early is an error.
    pub async fn bytes(&mut self, limit: usize) -> Result<(Vec<u8>, bool), String> {
        let mut out = Vec::new();
        loop {
            let frame = std::future::poll_fn(|cx| Pin::new(&mut self.body).poll_frame(cx)).await;
            let data: Bytes = match frame {
                None => return Ok((out, true)),
                Some(Err(_)) => return Err("unexpected EOF".to_owned()),
                Some(Ok(frame)) => match frame.into_data() {
                    Ok(data) => data,
                    Err(_) => continue,
                },
            };
            let room = limit - out.len();
            if data.len() > room {
                out.extend_from_slice(&data[..room]);
                return Ok((out, false));
            }
            out.extend_from_slice(&data);
        }
    }

    /// The body as a value, or the reply that refuses it.
    pub async fn json<T: Read + Default>(&mut self) -> Result<T, Reply> {
        let read = self.bytes(BUDGET).await;
        read.and_then(|(raw, whole)| body::decode(&raw, whole))
            .map_err(|e| {
                reply::error(
                    StatusCode::BAD_REQUEST,
                    format!("The request body is not valid JSON: {e}"),
                )
            })
    }
}
