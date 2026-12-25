//! The HTTP server: requests become calls on the engine, the stores, the
//! configuration and the model client, and events go out as streams.

mod body;
mod content;
mod desktop;
mod guard;
pub mod hub;
mod reply;
mod request;
mod routes;
mod sse;

pub use desktop::{Desktop, PickError, System};
pub use guard::split_host;
pub use hub::Hub;

use crate::reply::{Body, Reply};
use crate::request::Req;
use engine_api::Engine;
use hyper::body::Incoming;
use hyper::header;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::io::Write as _;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Whether "host:port" names this machine only.
pub fn loopback(listen: &str) -> bool {
    split_host(listen).is_some_and(|(host, port)| {
        port.parse::<u16>().is_ok()
            && (host.eq_ignore_ascii_case("localhost")
                || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
    })
}

/// What the server is made of.
pub struct Parts {
    pub cfg: Arc<config::Store>,
    pub sessions: Arc<store::Sessions>,
    pub files: Arc<store::Files>,
    pub uploads: store::Uploads,
    pub engine: Arc<dyn Engine>,
    pub runner: Arc<dyn routines::Runner>,
    pub routines: Arc<routines::Store>,
    pub broker: Arc<perms::Broker>,
    pub pool: Arc<llm::Pool>,
    pub searches: Arc<search::Providers>,
    pub mcp: mcp::Manager,
    pub hub: Hub,
    pub desktop: Arc<dyn Desktop>,
    pub token: String,
    /// The "host:port" listened on.
    pub listen: String,
    pub version: String,
}

pub(crate) struct App {
    cfg: Arc<config::Store>,
    sessions: Arc<store::Sessions>,
    files: Arc<store::Files>,
    uploads: store::Uploads,
    engine: Arc<dyn Engine>,
    runner: Arc<dyn routines::Runner>,
    routines: Arc<routines::Store>,
    perms: Arc<perms::Broker>,
    pool: Arc<llm::Pool>,
    searches: Arc<search::Providers>,
    mcp: mcp::Manager,
    hub: Hub,
    desktop: Arc<dyn Desktop>,
    token: String,
    listen: String,
    version: String,
    probes: Mutex<HashMap<String, routes::Reading>>,
    picked: Mutex<Vec<String>>,
    /// Held while a save of the MCP servers reaches the running ones.
    saving_mcp: tokio::sync::Mutex<()>,
    runtime: tokio::runtime::Handle,
    /// Requests under way, which outlive their connections.
    work: TaskTracker,
    /// Cancelled when the server is stopping.
    closing: CancellationToken,
}

impl App {
    /// Runs on a thread that may block, which the engine's methods need.
    pub(crate) async fn blocking<R: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Arc<App>) -> R + Send + 'static,
    ) -> R {
        let app = self.clone();
        match tokio::task::spawn_blocking(move || f(&app)).await {
            Ok(out) => out,
            Err(e) => match e.try_into_panic() {
                Ok(panic) => std::panic::resume_unwind(panic),
                Err(e) => panic!("the runtime is stopping: {e}"),
            },
        }
    }

    /// Reads the active agent's address in the background.
    pub(crate) fn detect(self: &Arc<Self>) {
        let app = self.clone();
        self.runtime.spawn(async move { app.warm().await });
    }

    pub(crate) fn os(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        }
    }
}

/// The server. Clones share it.
#[derive(Clone)]
pub struct Server(Arc<App>);

/// A duration to the millisecond, as the log writes it.
fn elapsed(d: Duration) -> String {
    let ms = (d.as_micros() + 500) / 1000;
    match ms {
        0 => "0s".to_owned(),
        1..1000 => format!("{ms}ms"),
        _ => format!("{}s", ms as f64 / 1000.0),
    }
}

fn log(method: &Method, path: &str, status: StatusCode, took: Duration) {
    let now = gostd::Time::now().to_string();
    let when = now
        .get(..19)
        .unwrap_or(&now)
        .replace('-', "/")
        .replace('T', " ");
    // A path is logged on one line whatever it holds.
    let path: String = path.chars().filter(|c| !c.is_control()).collect();
    // A reader of the log that has gone is not an error.
    let _ = writeln!(
        std::io::stderr(),
        "{when} {method} {path} {} {}",
        status.as_u16(),
        elapsed(took)
    );
}

/// The shortest way to write a path, keeping a trailing slash.
fn cleaned(path: &str) -> String {
    let mut out = gostd::path::clean(&format!("/{path}"));
    if path.ends_with('/') && out != "/" {
        out.push('/');
    }
    out
}

/// What `/` says: the pages are in the desktop app.
fn front(app: &App, req: &Req) -> Reply {
    let text = if guard::authorised(&app.token, req) {
        "Quecto Harness is running.\n\nThis server has no web page: open the Quecto Harness app, or run quecto-harness open\n"
    } else {
        "Open the URL printed by quecto-harness, or run quecto-harness open\n"
    };
    let mut out = reply::respond(StatusCode::OK, text);
    reply::set(&mut out, header::CONTENT_TYPE, "text/plain; charset=utf-8");
    reply::set(&mut out, header::CACHE_CONTROL, "no-store");
    out
}

fn redirect(req: &Req, to: String) -> Reply {
    let to = match req.raw_query() {
        "" => to,
        query => format!("{to}?{query}"),
    };
    let mut out = reply::empty(StatusCode::TEMPORARY_REDIRECT);
    reply::set(&mut out, header::LOCATION, &to);
    out
}

async fn answer(app: Arc<App>, req: Req) -> Reply {
    // A path that cannot be decoded is refused before anything reads it.
    if req.bad_host() || req.segments.is_none() || !req.raw_path.starts_with('/') {
        return reply::error(StatusCode::BAD_REQUEST, "Bad request");
    }
    if let Some(refused) = guard::cross_site(&app.listen, &req) {
        return refused;
    }
    // Whatever the router would answer needs the token.
    if req.is_api() || req.path.starts_with("/api/") {
        if !guard::authorised(&app.token, &req) {
            return reply::error(
                StatusCode::UNAUTHORIZED,
                "Not authorized: open the URL printed by quecto-harness",
            );
        }
    } else if let Some(signed_in) = guard::sign_in(&app.token, &req) {
        return signed_in;
    }
    if req.raw_path == "/api" {
        return redirect(&req, "/api/".to_owned());
    }
    let clean = cleaned(&req.raw_path);
    if clean != req.raw_path {
        return redirect(&req, clean);
    }
    if req.is_api() {
        routes::route(&app, req).await
    } else {
        front(&app, &req)
    }
}

/// Runs a request in a task of its own, so a change finishes even when the
/// reader goes, and a panic costs that request alone.
fn handle(
    app: Arc<App>,
    request: Request<Incoming>,
) -> impl Future<Output = Result<Response<Body>, Infallible>> {
    let start = Instant::now();
    // The task starts here and not on the first poll: a connection whose reader
    // has gone drops the future, at times before polling it. The guard goes
    // with the future and calls off what only that reader wants.
    let gone = app.closing.child_token();
    let guard = gone.clone().drop_guard();
    let req = Req::new(request, gone);
    let (method, path) = (req.method.clone(), req.path.clone());
    let task = app.work.spawn(answer(app.clone(), req));
    async move {
        let _gone = guard;
        let out = task.await.unwrap_or_else(|_| {
            let _ = writeln!(std::io::stderr(), "Panic serving {method} {path}");
            reply::error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error")
        });
        log(&method, &path, out.status(), start.elapsed());
        Ok(out)
    }
}

impl Server {
    /// Call it inside a runtime.
    pub fn new(parts: Parts) -> Server {
        Server(Arc::new(App {
            cfg: parts.cfg,
            sessions: parts.sessions,
            files: parts.files,
            uploads: parts.uploads,
            engine: parts.engine,
            runner: parts.runner,
            routines: parts.routines,
            perms: parts.broker,
            pool: parts.pool,
            searches: parts.searches,
            mcp: parts.mcp,
            hub: parts.hub,
            desktop: parts.desktop,
            token: parts.token,
            listen: parts.listen,
            version: parts.version,
            probes: Mutex::default(),
            picked: Mutex::default(),
            saving_mcp: tokio::sync::Mutex::new(()),
            runtime: tokio::runtime::Handle::current(),
            work: TaskTracker::new(),
            closing: CancellationToken::new(),
        }))
    }

    /// Calls off what only its reader wants: probes, dialogs and reads.
    pub fn abandon(&self) {
        self.0.closing.cancel();
    }

    /// Waits for the requests under way, up to a limit.
    pub async fn settle(&self, limit: Duration) {
        self.0.work.close();
        let _ = tokio::time::timeout(limit, self.0.work.wait()).await;
    }

    /// Reads the active agent's address, so the first page does not wait.
    pub async fn warm(&self) {
        self.0.warm().await;
    }

    /// Serves until `stop` is cancelled, then gives the connections under way
    /// until `drain` has passed.
    pub fn serve(
        &self,
        listener: TcpListener,
        stop: CancellationToken,
        drain: Duration,
    ) -> impl Future<Output = ()> + Send + 'static {
        let app = self.0.clone();
        async move {
            let open = TaskTracker::new();
            let cut = CancellationToken::new();
            loop {
                let accepted = tokio::select! {
                    () = stop.cancelled() => break,
                    accepted = listener.accept() => accepted,
                };
                let stream = match accepted {
                    Ok((stream, _)) => stream,
                    Err(e) => {
                        // Out of descriptors, most likely: wait for some.
                        let _ = writeln!(std::io::stderr(), "Accept a connection: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let (app, stop, cut) = (app.clone(), stop.clone(), cut.clone());
                open.spawn(async move {
                    let service = service_fn(move |req| handle(app.clone(), req));
                    let connection = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(None)
                        .serve_connection(TokioIo::new(stream), service);
                    tokio::pin!(connection);
                    tokio::select! {
                        _ = connection.as_mut() => return,
                        () = stop.cancelled() => connection.as_mut().graceful_shutdown(),
                    }
                    tokio::select! {
                        _ = connection.as_mut() => {}
                        () = cut.cancelled() => {}
                    }
                });
            }
            drop(listener);
            open.close();
            if tokio::time::timeout(drain, open.wait()).await.is_err() {
                cut.cancel();
                open.wait().await;
            }
        }
    }
}
