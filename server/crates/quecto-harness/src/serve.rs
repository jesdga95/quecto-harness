//! Serving: the order the state is claimed, the parts are built and they are
//! stopped.

use crate::{Exit, VERSION, flags, open_app, paths, say, warn};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use engine_api::{McpServers, Publisher};
use harness_http::{Hub, Parts, Server, System, loopback, split_host};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio_util::sync::CancellationToken;

/// How long running turns have to end, and after them open connections and
/// requests still under way. The last three run side by side with the MCP
/// servers closing, which takes 4 s at most, so that a stop ends well inside
/// the 10 s the app waits before it kills.
const TURNS: Duration = Duration::from_secs(3);
const DRAIN: Duration = Duration::from_secs(3);
const SETTLE: Duration = Duration::from_secs(4);

/// The server answers this machine only: the token in its URL is all that
/// guards it.
pub fn refuse_remote(listen: &str) -> Result<(), Exit> {
    if let Some((_, port)) = split_host(listen)
        && port.parse::<u16>().is_err()
    {
        return Err(Exit::Failed(format!(
            "Listen on {listen}: invalid port {}: use a number from 0 to 65535",
            gostd::quote(port)
        )));
    }
    if loopback(listen) {
        return Ok(());
    }
    Err(Exit::Failed(format!(
        "Listen on {listen}: only this machine is served, use 127.0.0.1 and a port in --listen or in config.json"
    )))
}

/// Reuses the token on disk, so a page left open across a restart keeps
/// working. Deleting the file is how it is changed.
fn load_token(path: &str) -> Result<String, Exit> {
    if let Ok(raw) = std::fs::read(path) {
        let held = gostd::lossy(&raw).trim().to_owned();
        if !held.is_empty() {
            return Ok(held);
        }
    }
    let token = URL_SAFE_NO_PAD.encode(gostd::random::<32>());
    config::write_atomic(path, format!("{token}\n").as_bytes(), 0o600)
        .map_err(|e| e.to_string())?;
    Ok(token)
}

/// The one address a name is bound at: its IPv4 address where it has one, so
/// that "localhost" and 127.0.0.1 contend for the same port.
async fn first_address(listen: &str) -> std::io::Result<SocketAddr> {
    let mut found: Vec<SocketAddr> = tokio::net::lookup_host(listen).await?.collect();
    found.sort_by_key(SocketAddr::is_ipv6);
    let none = || std::io::Error::other("the name has no address");
    found.first().copied().ok_or_else(none)
}

/// Binds the address, and says it back with the port it got.
async fn bind(listen: &str) -> Result<(TcpListener, String), Exit> {
    let failed = |e: std::io::Error| {
        let why = match e.kind() {
            std::io::ErrorKind::AddrInUse => "address already in use".to_owned(),
            _ => e.to_string(),
        };
        format!(
            "Listen on {listen}: listen tcp {listen}: bind: {why}: another process may be using the port, pass --listen to choose another"
        )
    };
    let listener = TcpListener::bind(first_address(listen).await.map_err(failed)?)
        .await
        .map_err(failed)?;
    let address = listener.local_addr().map_err(failed)?;
    if !address.ip().is_loopback() {
        refuse_remote(&address.to_string())?;
    }
    let shown = match split_host(listen) {
        Some((host, "0")) if host.contains(':') => format!("[{host}]:{}", address.port()),
        Some((host, "0")) => format!("{host}:{}", address.port()),
        _ => listen.to_owned(),
    };
    Ok((listener, shown))
}

/// Whether the program that started this one had set a signal to be ignored.
fn ignored(signal: i32) -> bool {
    // SAFETY: a null action only reads, into a struct that may be zeroed.
    unsafe {
        let mut held: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut held) == 0
            && held.sa_sigaction == libc::SIG_IGN
    }
}

/// Waits for a signal that is watched, and for good for one that is not.
async fn received(from: &mut Option<Signal>) {
    match from {
        Some(signal) => drop(signal.recv().await),
        None => std::future::pending().await,
    }
}

pub fn serve(args: &[String]) -> Result<(), Exit> {
    let Some(flags) = flags::parse(args)? else {
        return Ok(());
    };
    let p = paths(&flags.home)?;
    p.ensure_dirs()?;
    // The state has one owner for the life of the process, taken before any
    // store is read, so no two servers write or sweep the same folders.
    let _state = config::lock_state(&p.home)?;
    let _sessions = config::lock_sessions(&p.sessions)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Start the runtime: {e}"))?;
    let out = runtime.block_on(run(p, flags));
    // A thread still blocked on a model or a disk does not hold the exit up.
    runtime.shutdown_timeout(Duration::from_secs(1));
    out
}

async fn run(p: config::Paths, flags: flags::Flags) -> Result<(), Exit> {
    let cfg = Arc::new(config::Store::open(p.clone())?);
    for note in cfg.notes() {
        warn(&format!("Config.json: {note}"));
    }
    let fail = |e: store::Error| Exit::Failed(e.to_string());
    let sessions = Arc::new(store::Sessions::open(&p.sessions).map_err(fail)?);
    let files = Arc::new(store::Files::open(&p.files).map_err(fail)?);
    let uploads = store::Uploads::open(&p.uploads).map_err(fail)?;
    let token = load_token(&p.token)?;

    let listen = if flags.listen.is_empty() {
        cfg.config().listen
    } else {
        flags.listen.clone()
    };
    refuse_remote(&listen)?;
    let (listener, listen) = bind(&listen).await?;

    // Taken before the URL is printed, so a signal sent on reading it is met.
    let watch = |kind| signal(kind).map_err(|e| format!("Watch for signals: {e}"));
    // Started under nohup, the server goes on when its terminal closes.
    let hangup = (!ignored(libc::SIGHUP)).then(|| watch(SignalKind::hangup()));
    let mut interrupt = watch(SignalKind::interrupt())?;
    let mut terminate = watch(SignalKind::terminate())?;
    let mut hangup = hangup.transpose()?;
    let shutdown = CancellationToken::new();

    let handle = tokio::runtime::Handle::current();
    let pool = Arc::new(llm::Pool::new());
    let searches = Arc::new(search::Providers::new());
    let hub = Hub::new(handle.clone());
    let emit = hub.clone();
    let broker = Arc::new(perms::Broker::new(cfg.clone(), move |session, request| {
        emit.publish(session, agent::permission_event(request));
    }));
    let engine = agent::Engine::new(agent::Services {
        shutdown: shutdown.clone(),
        handle,
        config: cfg.clone(),
        sessions: sessions.clone(),
        files: files.clone(),
        backends: Arc::new(agent::Clients(pool.clone())),
        searches: searches.clone(),
        broker: broker.clone(),
        publisher: Arc::new(hub.clone()),
    });
    // No server starts here: each starts the first time a turn offers it.
    let mcp = mcp::Manager::new(&gostd::path::join(&[&p.home, "mcp"]), &p.log, VERSION);
    mcp.configure(&cfg.mcp());
    engine.set_mcp(Arc::new(mcp.clone()) as Arc<dyn McpServers>);
    let schedule = Arc::new(routines::Store::open(&p.routines).map_err(|e| e.to_string())?);
    engine.set_routines(schedule.clone());

    let server = Server::new(Parts {
        cfg,
        sessions,
        files,
        uploads,
        engine: engine.clone(),
        runner: engine.clone(),
        routines: schedule.clone(),
        broker: broker.clone(),
        pool,
        searches,
        mcp: mcp.clone(),
        hub,
        desktop: Arc::new(System),
        token: token.clone(),
        listen: listen.clone(),
        version: VERSION.to_owned(),
    });
    let watching = tokio::spawn(schedule.watch(shutdown.clone(), engine.clone()));
    let warming = server.clone();
    let stopping = server.clone();
    tokio::spawn(async move { warming.warm().await });

    let url = format!("http://{listen}/?token={token}");
    config::write_atomic(&p.url, format!("{url}\n").as_bytes(), 0o600)
        .map_err(|e| e.to_string())?;
    let stop = CancellationToken::new();
    let serving = tokio::spawn(server.serve(listener, stop.clone(), DRAIN));
    say(&url);
    if !flags.no_open
        && cfg!(target_os = "macos")
        && let Err(e) = open_app(&p.home)
    {
        warn(&e);
    }

    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
        () = received(&mut hangup) => {}
    }
    // Asked again, the process ends without waiting for anything.
    tokio::spawn(async move {
        let status = tokio::select! {
            () = received(&mut hangup) => 129,
            _ = interrupt.recv() => 130,
            _ = terminate.recv() => 143,
        };
        std::process::exit(status);
    });
    shutdown.cancel();
    stopping.abandon();
    broker.cancel_all();
    let turns = engine.clone();
    let _ = tokio::task::spawn_blocking(move || engine_api::Engine::wait(&*turns, TURNS)).await;
    stop.cancel();
    // A probe called off above still has its server to stop.
    let _ = tokio::join!(mcp.close(), serving, stopping.settle(SETTLE));
    let _ = watching.await;
    if let Err(e) = std::fs::remove_file(&p.url)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn(&format!("Remove {}: {e}", p.url));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{bind, refuse_remote};
    use crate::Exit;

    fn said<T>(out: Result<T, Exit>) -> String {
        match out {
            Err(Exit::Failed(message)) => message,
            _ => panic!("not refused"),
        }
    }

    #[tokio::test]
    async fn localhost_means_the_ipv4_address() {
        let Ok((first, shown)) = bind("localhost:0").await else {
            panic!("refused");
        };
        let address = first.local_addr().unwrap();
        assert!(address.is_ipv4(), "bound {address}");
        assert_eq!(shown, format!("localhost:{}", address.port()));
        let taken = said(bind(&format!("127.0.0.1:{}", address.port())).await);
        assert!(taken.contains("address already in use"), "{taken}");
    }

    #[test]
    fn a_port_out_of_range_is_named() {
        for listen in ["127.0.0.1:99999", "127.0.0.1:x", "localhost:-1"] {
            let message = said(refuse_remote(listen));
            assert!(message.contains("invalid port"), "{listen}: {message}");
        }
    }
}
