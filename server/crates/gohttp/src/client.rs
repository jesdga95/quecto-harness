use crate::dial::{Dialer, Uses, authorization};
use crate::error::{Cause, Error};
use crate::proxy::Proxies;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::ext::ReasonPhrase;
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Uri};
use hyper_util::client::legacy::connect::capture_connection;
use hyper_util::client::legacy::{Builder, Client as Pooled};
use hyper_util::rt::{TokioExecutor, TokioTimer};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use url::Url;

const MAX_REDIRECTS: usize = 10;
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// Limits on one client. None waits as long as the system does.
#[derive(Debug, Clone)]
pub struct Options {
    pub connect_timeout: Option<Duration>,
    pub tls_timeout: Option<Duration>,
    /// How long a server may take to send the headers of a reply.
    pub header_timeout: Option<Duration>,
    pub max_idle_per_host: usize,
}

/// Go's default client.
impl Default for Options {
    fn default() -> Self {
        Options {
            connect_timeout: Some(Duration::from_secs(30)),
            tls_timeout: Some(Duration::from_secs(10)),
            header_timeout: None,
            max_idle_per_host: 2,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Bytes,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Self {
        Request {
            method: Method::GET,
            url: url.into(),
            headers: Vec::new(),
            body: Bytes::new(),
        }
    }

    pub fn post(url: impl Into<String>, body: impl Into<Bytes>) -> Self {
        Request {
            method: Method::POST,
            body: body.into(),
            ..Request::get(url)
        }
    }

    pub fn delete(url: impl Into<String>) -> Self {
        Request {
            method: Method::DELETE,
            ..Request::get(url)
        }
    }

    /// Sets a header, replacing one of the same name.
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self.headers.push((name.to_owned(), value.into()));
        self
    }
}

/// A client keeps connections open between requests. Clones share them.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    dialer: Dialer,
    header_timeout: Option<Duration>,
    max_idle_per_host: usize,
    pool: Mutex<Pooled<Dialer, Full<Bytes>>>,
}

impl Default for Client {
    fn default() -> Self {
        Client::new(&Options::default())
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Client")
    }
}

impl Client {
    pub fn new(options: &Options) -> Self {
        Client::with_proxies(options, Proxies::from_env())
    }

    pub(crate) fn with_proxies(options: &Options, proxies: Proxies) -> Self {
        let dialer = Dialer::new(options, Arc::new(proxies));
        Client(Arc::new(Inner {
            header_timeout: options.header_timeout,
            max_idle_per_host: options.max_idle_per_host,
            pool: Mutex::new(pool(&dialer, options.max_idle_per_host)),
            dialer,
        }))
    }

    /// Closes the connections no request is using.
    pub fn close_idle(&self) {
        let fresh = pool(&self.0.dialer, self.0.max_idle_per_host);
        *self.0.pool.lock().unwrap_or_else(PoisonError::into_inner) = fresh;
    }

    /// Sends a request and follows its redirects. Any status is a reply. An
    /// error names the method and address, as in `Post "http://host/": EOF`.
    pub async fn send(&self, cancel: &CancellationToken, req: &Request) -> Result<Response, Error> {
        let name = title(&req.method.as_str().to_ascii_lowercase());
        let mut at = req.url.clone();
        let sent = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Error::canceled()),
            sent = self.follow(req, &mut at) => sent,
        };
        sent.map_err(|e| Error {
            text: format!("{name} {}: {}", gostd::quote(&at), e.text),
            ..e
        })
    }

    async fn follow(&self, req: &Request, shown: &mut String) -> Result<Response, Error> {
        let mut url = Url::parse(&req.url)
            .map_err(|e| Error::new(Cause::Request, e.to_string()))
            .and_then(supported)?;
        let mut headers = HeaderMap::new();
        for (name, value) in &req.headers {
            let name = HeaderName::try_from(name.as_str()).map_err(|_| {
                Error::new(
                    Cause::Request,
                    format!("net/http: invalid header field name {}", gostd::quote(name)),
                )
            })?;
            let value = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
                Error::new(
                    Cause::Request,
                    format!(
                        "net/http: invalid header field value for {}",
                        gostd::quote(&title(name.as_str()))
                    ),
                )
            })?;
            headers.insert(name, value);
        }
        let first = url.clone();
        let mut method = req.method.clone();
        let mut body = req.body.clone();
        let mut hops = 0;
        loop {
            *shown = without_password(&url);
            let (resp, reused) = self.hop(&method, &url, &headers, body.clone()).await?;
            let status = resp.status().as_u16();
            let keep_body = match status {
                301..=303 => false,
                307 | 308 => true,
                _ => return Ok(Response::new(resp, reused)),
            };
            let Some(to) = resp
                .headers()
                .get("location")
                .map(|v| gostd::lossy(v.as_bytes()).into_owned())
            else {
                return Ok(Response::new(resp, reused));
            };
            hops += 1;
            if hops >= MAX_REDIRECTS {
                *shown = to;
                return Err(Error::new(
                    Cause::Reply,
                    format!("stopped after {MAX_REDIRECTS} redirects"),
                ));
            }
            let next = url
                .join(&to)
                .map_err(|e| {
                    Error::new(
                        Cause::Reply,
                        format!("failed to parse Location header {}: {e}", gostd::quote(&to)),
                    )
                })
                .and_then(supported)?;
            if !keep_body {
                method = Method::GET;
                body = Bytes::new();
                for name in [
                    "content-encoding",
                    "content-language",
                    "content-location",
                    "content-type",
                ] {
                    headers.remove(name);
                }
            }
            if !same_site(&first, &next) {
                for name in [
                    "authorization",
                    "www-authenticate",
                    "cookie",
                    "cookie2",
                    "proxy-authorization",
                    "proxy-authenticate",
                ] {
                    headers.remove(name);
                }
            }
            headers.remove("referer");
            if !(url.scheme() == "https" && next.scheme() == "http")
                && let Ok(from) = HeaderValue::from_str(&without_user(&url))
            {
                headers.insert("referer", from);
            }
            url = next;
        }
    }

    /// One request and the headers of its reply.
    async fn hop(
        &self,
        method: &Method,
        url: &Url,
        headers: &HeaderMap,
        body: Bytes,
    ) -> Result<(hyper::Response<Incoming>, bool), Error> {
        let bad = |e: String| Error::new(Cause::Request, e);
        let mut plain = url.clone();
        // An address with a user is authorised by it, unless the request already is.
        let _ = plain.set_username("");
        let _ = plain.set_password(None);
        plain.set_fragment(None);
        let uri: Uri = plain
            .as_str()
            .parse()
            .map_err(|e: hyper::http::uri::InvalidUri| bad(e.to_string()))?;
        let empty_post = method == Method::POST && body.is_empty();
        let mut req = hyper::Request::builder()
            .method(method)
            .uri(uri)
            .body(Full::new(body))
            .map_err(|e| bad(e.to_string()))?;
        *req.headers_mut() = headers.clone();
        if empty_post {
            req.headers_mut()
                .insert("content-length", HeaderValue::from_static("0"));
        }
        let own = [
            ("user-agent", Some("Go-http-client/1.1".to_owned())),
            ("authorization", authorization(url)),
            (
                "proxy-authorization",
                self.0.dialer.proxy_authorization(url),
            ),
        ];
        for (name, value) in own {
            if let Some(value) = value
                && !req.headers().contains_key(name)
            {
                let value = HeaderValue::from_str(&value).map_err(|e| bad(e.to_string()))?;
                req.headers_mut().insert(name, value);
            }
        }

        let used = capture_connection(&mut req);
        let reply = self
            .0
            .pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .request(req);
        let reply = match self.0.header_timeout {
            Some(limit) => tokio::time::timeout(limit, reply).await.map_err(|_| {
                Error::new(
                    Cause::HeaderTimeout,
                    "net/http: timeout awaiting response headers",
                )
            })?,
            None => reply.await,
        };
        let reused = used.connection_metadata().as_ref().is_some_and(|conn| {
            let mut extras = hyper::http::Extensions::new();
            conn.get_extras(&mut extras);
            extras
                .get::<Uses>()
                .is_some_and(|u| u.0.fetch_add(1, Ordering::Relaxed) > 0)
        });
        match reply {
            Ok(resp) => Ok((resp, reused)),
            Err(e) => {
                let port = url.port_or_known_default().unwrap_or_default();
                let host = format!("{}:{port}", url.host_str().unwrap_or_default());
                Err(Error {
                    reused,
                    ..Error::sending(&e, e.is_connect(), &host)
                })
            }
        }
    }
}

fn pool(dialer: &Dialer, max_idle: usize) -> Pooled<Dialer, Full<Bytes>> {
    Builder::new(TokioExecutor::new())
        .pool_timer(TokioTimer::new())
        .pool_idle_timeout(IDLE_TIMEOUT)
        .pool_max_idle_per_host(max_idle)
        .http1_title_case_headers(true)
        .build(dialer.clone())
}

fn supported(url: Url) -> Result<Url, Error> {
    match url.scheme() {
        "http" | "https" if url.has_host() => Ok(url),
        other => {
            let text = format!("unsupported protocol scheme {}", gostd::quote(other));
            Err(Error::new(Cause::Request, text))
        }
    }
}

/// Whether credentials for one address may follow a redirect to another: the
/// same host or a name below it.
fn same_site(first: &Url, next: &Url) -> bool {
    let (Some(parent), Some(host)) = (first.host_str(), next.host_str()) else {
        return false;
    };
    host == parent
        || (!host.contains([':', '%'])
            && host
                .strip_suffix(parent)
                .is_some_and(|sub| sub.ends_with('.')))
}

fn without_user(url: &Url) -> String {
    let mut url = url.clone();
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.into()
}

fn without_password(url: &Url) -> String {
    let mut url = url.clone();
    if url.password().is_some() {
        let _ = url.set_password(Some("***"));
    }
    url.into()
}

/// A header name as it goes on the wire.
fn title(name: &str) -> String {
    let parts = name.split('-').map(|part| {
        let mut out = part.to_ascii_lowercase();
        if let Some(first) = out.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        out
    });
    parts.collect::<Vec<_>>().join("-")
}

/// A reply whose headers have arrived. Dropping one that was not read to its
/// end closes its connection.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    /// The status as the server wrote it, "404 Not Found".
    pub status_line: String,
    pub reused: bool,
    headers: HeaderMap,
    pub body: Body,
}

impl Response {
    fn new(resp: hyper::Response<Incoming>, reused: bool) -> Self {
        let (parts, body) = resp.into_parts();
        let said = parts.extensions.get::<ReasonPhrase>();
        let reason = match said {
            Some(r) => gostd::lossy(r.as_bytes()).into_owned(),
            None => parts
                .status
                .canonical_reason()
                .unwrap_or_default()
                .to_owned(),
        };
        Response {
            status: parts.status.as_u16(),
            status_line: format!("{} {reason}", parts.status.as_u16()),
            reused,
            headers: parts.headers,
            body: Body(body),
        }
    }

    /// A header's value, or empty when it is absent.
    pub fn header(&self, name: &str) -> String {
        let value = self.headers.get(name).map(HeaderValue::as_bytes);
        gostd::lossy(value.unwrap_or_default()).into_owned()
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

#[derive(Debug)]
pub struct Body(Incoming);

impl Body {
    /// The next bytes, or None at the end.
    pub async fn chunk(&mut self, cancel: &CancellationToken) -> Result<Option<Bytes>, Error> {
        loop {
            let frame = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(Error::canceled()),
                frame = self.0.frame() => frame,
            };
            match frame {
                None => return Ok(None),
                Some(Err(e)) => return Err(Error::reading(&e)),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        return Ok(Some(data));
                    }
                }
            }
        }
    }

    /// Everything up to a limit, and what stopped the reading early.
    pub async fn read(
        &mut self,
        cancel: &CancellationToken,
        limit: usize,
    ) -> (Vec<u8>, Option<Error>) {
        let mut out = Vec::new();
        while out.len() < limit {
            match self.chunk(cancel).await {
                Ok(Some(data)) => out.extend_from_slice(&data[..data.len().min(limit - out.len())]),
                Ok(None) => break,
                Err(e) => return (out, Some(e)),
            }
        }
        (out, None)
    }
}
