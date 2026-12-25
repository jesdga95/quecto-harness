//! Owns every running server. A server starts the first time a turn needs it,
//! once per project when its command line names the project, and runs until
//! the harness stops or its record changes.

use crate::stdio::Log;
use crate::{Client, Error, Kind, Offered, Options, Server, ServerInfo, Spec, Tool, render};
use engine_api::McpServers;
use gostd::{Field, Raw, go_struct};
use mcp_types::{Rendered, wire_name};
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::os::unix::fs::OpenOptionsExt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tools::{McpCaller, McpCalling};

/// Limits on starting a server and on what it may put in front of the model.
const START_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_DESCRIPTION: usize = 2000;
const LOG_CAP: u64 = 1 << 20;

/// How long a failed server waits before its next start, by the number of
/// failures in a row.
const BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(30),
];

/// Where one server stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Idle,
    Starting,
    Running,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Starting => "starting",
            State::Running => "running",
            State::Failed => "failed",
        }
    }
}

/// One configured server as the settings page shows it.
#[derive(Debug, Clone, Default)]
pub struct ServerStatus {
    pub name: String,
    pub state: State,
    pub error: String,
    pub tools: Vec<String>,
    pub running: i64,
    /// What the server says each listed tool does.
    pub descriptions: BTreeMap<String, String>,
}

/// Why a call did not return a result.
#[derive(Debug, Clone)]
pub struct CallError {
    /// The server could not be reached at all.
    pub not_running: bool,
    pub message: String,
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CallError {}

fn refused(message: impl Into<String>) -> CallError {
    CallError {
        not_running: false,
        message: message.into(),
    }
}

/// Clones share the servers.
#[derive(Clone)]
pub struct Manager(Arc<Inner>);

struct Inner {
    cache_dir: String,
    log_dir: String,
    version: String,
    backoff: Vec<Duration>,
    registry: Mutex<Registry>,
    /// Ends the starts under way when the harness stops.
    closing: CancellationToken,
    /// Starts and stops under way.
    work: TaskTracker,
}

#[derive(Default)]
struct Registry {
    servers: BTreeMap<String, Server>,
    instances: HashMap<Key, Arc<Instance>>,
    tools: HashMap<String, Arc<Vec<Tool>>>,
    dirty: HashSet<String>,
    closed: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    server: String,
    project: String,
}

struct Instance {
    key: Key,
    server: Server,
    live: Mutex<Live>,
}

#[derive(Default)]
struct Live {
    client: Option<Arc<Client>>,
    state: State,
    error: String,
    failures: usize,
    retry_at: Option<Instant>,
    /// Cancelled when the start under way ends.
    starting: Option<CancellationToken>,
    stopping: bool,
    log: Option<Log>,
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a running instance was started with. A change to anything else, such
/// as the allow list, leaves it running.
fn launch_fields(s: &Server) -> impl PartialEq + '_ {
    (
        &s.transport,
        &s.command,
        &s.args,
        &s.env,
        &s.cwd,
        &s.url,
        &s.headers,
    )
}

go_struct! {
    pub struct CachedTool {
        pub name: String => "name",
        pub title: String => "title",
        pub description: String => "description",
        pub input_schema: Raw => "inputSchema",
    }
    pub struct Cache {
        pub tools: Option<Vec<CachedTool>> => "tools",
    }
}

impl Manager {
    /// Keeps the tool lists in `cache_dir` and each server's stderr in
    /// `log_dir`. Neither is touched until a server starts.
    pub fn new(cache_dir: &str, log_dir: &str, version: &str) -> Manager {
        Manager::with_backoff(cache_dir, log_dir, version, &BACKOFF)
    }

    pub(crate) fn with_backoff(
        cache_dir: &str,
        log_dir: &str,
        version: &str,
        backoff: &[Duration],
    ) -> Manager {
        Manager(Arc::new(Inner {
            cache_dir: cache_dir.to_owned(),
            log_dir: log_dir.to_owned(),
            version: version.to_owned(),
            backoff: backoff.to_vec(),
            registry: Mutex::default(),
            closing: CancellationToken::new(),
            work: TaskTracker::new(),
        }))
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        held(&self.0.registry)
    }

    /// Replaces the server list. Instances of a server that was removed,
    /// disabled or launched differently are stopped. Call it inside a runtime.
    pub fn configure(&self, servers: &[Server]) {
        let mut stop = Vec::new();
        {
            let mut reg = self.registry();
            let next: BTreeMap<String, Server> = servers
                .iter()
                .map(|s| (s.name.clone(), s.clone()))
                .collect();
            reg.instances.retain(|key, instance| {
                let keep = next.get(&key.server).is_some_and(|s| {
                    s.usable() && launch_fields(s) == launch_fields(&instance.server)
                });
                if !keep {
                    stop.push(instance.clone());
                }
                keep
            });
            reg.servers = next;
        }
        for instance in stop {
            self.0.work.spawn(async move { instance.stop().await });
        }
    }

    /// The current record of one server.
    pub fn server(&self, name: &str) -> Option<Server> {
        self.registry().servers.get(name).cloned()
    }

    /// Whether any server would be offered to a turn.
    pub fn enabled(&self) -> bool {
        self.registry().servers.values().any(Server::usable)
    }

    /// What a turn in a project offers, by name. A server that will not start keeps
    /// the tools it last listed, so the head of the prompt does not change. One that
    /// never listed any is left out, with a note.
    pub async fn tools(
        &self,
        cancel: &CancellationToken,
        project: &str,
    ) -> (Vec<Offered>, Vec<String>) {
        let usable: Vec<Server> = self
            .registry()
            .servers
            .values()
            .filter(|s| s.usable())
            .cloned()
            .collect();
        let lists: Vec<_> = usable
            .iter()
            .map(|s| {
                let (manager, server, cancel) = (self.clone(), s.clone(), cancel.clone());
                let project = project.to_owned();
                tokio::spawn(async move { manager.list_for(&cancel, &server, &project).await })
            })
            .collect();

        let mut out = Vec::new();
        let mut notes = Vec::new();
        let mut taken: HashMap<String, String> = HashMap::new();
        for (server, list) in usable.iter().zip(lists) {
            let listed = match list.await {
                Ok(listed) => listed,
                Err(e) => Err(Error::other(e.to_string())),
            };
            let tools = match listed {
                Ok(tools) => tools,
                Err(e) => {
                    notes.push(format!("MCP server {} is left out: {e}", server.name));
                    continue;
                }
            };
            let mut sorted: Vec<&Tool> = tools.iter().collect();
            sorted.sort_by(|a, b| a.name.cmp(&b.name));
            for t in sorted {
                if !server.offers(&t.name) {
                    continue;
                }
                let Some(wire) = wire_name(&server.name, &t.name) else {
                    notes.push(format!(
                        "MCP tool {} on {} is left out: its name is too long to send",
                        t.name, server.name
                    ));
                    continue;
                };
                if let Some(first) = taken.get(&wire) {
                    notes.push(format!(
                        "MCP tool {} on {} is left out: it is sent under the same name as {first}",
                        t.name, server.name
                    ));
                    continue;
                }
                taken.insert(wire.clone(), t.name.clone());
                out.push(Offered {
                    wire,
                    server: server.name.clone(),
                    tool: t.name.clone(),
                    description: describe(t),
                    schema: t.input_schema.clone(),
                    read_only: server.read_only,
                });
            }
        }
        (out, notes)
    }

    /// A server's tools: the list in memory while it is current, a fresh one
    /// from a running instance when the server said it changed, and the file
    /// kept on disk when the server cannot be reached.
    async fn list_for(
        &self,
        cancel: &CancellationToken,
        server: &Server,
        project: &str,
    ) -> Result<Arc<Vec<Tool>>, Error> {
        let (known, dirty) = {
            let reg = self.registry();
            (
                reg.tools.get(&server.name).cloned(),
                reg.dirty.contains(&server.name),
            )
        };
        if let Some(tools) = &known
            && !dirty
        {
            return Ok(tools.clone());
        }
        let instance = self.instance_for(server, project);
        let fresh = match self.ensure(cancel, &instance).await {
            Ok(client) => match client.list_tools(cancel, None).await {
                Err(e) if e.session_expired() => {
                    match self.renew(cancel, &instance, &client).await {
                        Ok(client) => client.list_tools(cancel, None).await,
                        Err(e) => Err(e),
                    }
                }
                listed => listed,
            },
            Err(e) => Err(e),
        };
        let error = match fresh {
            Ok((tools, _)) => return Ok(self.keep_tools(&server.name, tools)),
            Err(e) => e,
        };
        if let Some(tools) = known {
            return Ok(tools);
        }
        match self.read_cache(&server.name) {
            Some(cached) => Ok(self
                .registry()
                .tools
                .entry(server.name.clone())
                .or_insert_with(|| Arc::new(cached))
                .clone()),
            None => Err(error),
        }
    }

    fn keep_tools(&self, server: &str, tools: Vec<Tool>) -> Arc<Vec<Tool>> {
        let tools = Arc::new(tools);
        {
            let mut reg = self.registry();
            reg.tools.insert(server.to_owned(), tools.clone());
            reg.dirty.remove(server);
        }
        self.write_cache(server, &tools);
        tools
    }

    pub(crate) fn cache_path(&self, server: &str) -> String {
        gostd::path::join(&[&self.0.cache_dir, &format!("{server}.json")])
    }

    fn read_cache(&self, server: &str) -> Option<Vec<Tool>> {
        let raw = std::fs::read(self.cache_path(server)).ok()?;
        let cache: Cache = gostd::from_slice(&raw).ok()?;
        let tools = cache.tools?.into_iter().filter_map(|t| {
            let schema = if t.input_schema.is_empty() {
                "null"
            } else {
                t.input_schema.get()
            };
            Some(Tool {
                name: t.name,
                title: t.title,
                description: t.description,
                input_schema: RawValue::from_string(schema.to_owned()).ok()?.into(),
            })
        });
        Some(tools.collect())
    }

    fn write_cache(&self, server: &str, tools: &[Tool]) {
        #[derive(Serialize)]
        struct File<'a> {
            tools: &'a [Tool],
        }
        if self.0.cache_dir.is_empty() || gostd::fs::make_private_dir(&self.0.cache_dir).is_err() {
            return;
        }
        let Ok(text) = gojson::to_string_pretty(&File { tools }) else {
            return;
        };
        let path = self.cache_path(server);
        let tmp = format!("{path}.tmp");
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
        if written.is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    fn instance_for(&self, server: &Server, project: &str) -> Arc<Instance> {
        let key = Key {
            server: server.name.clone(),
            project: if server.per_project() {
                project.to_owned()
            } else {
                String::new()
            },
        };
        let mut reg = self.registry();
        if let Some(found) = reg.instances.get(&key) {
            return found.clone();
        }
        let instance = Arc::new(Instance {
            key: key.clone(),
            server: server.clone(),
            live: Mutex::default(),
        });
        if !reg.closed {
            reg.instances.insert(key, instance.clone());
        }
        instance
    }

    /// Runs one tool on a server for a project, within the server's own time
    /// limit or the fallback.
    pub async fn call_tool(
        &self,
        cancel: &CancellationToken,
        project: &str,
        server: &str,
        tool: &str,
        args: &str,
        fallback: Duration,
    ) -> Result<Rendered, CallError> {
        let record = self.callable(server, tool)?;
        let instance = self.instance_for(&record, project);
        let not_running = |e: Error| CallError {
            not_running: true,
            message: format!("MCP server {server} is not running: {e}"),
        };
        let client = self.ensure(cancel, &instance).await.map_err(not_running)?;
        // A save can land while the server starts, so the choice is read again.
        let record = self.callable(server, tool)?;
        let timeout = if record.timeout.is_zero() {
            fallback
        } else {
            record.timeout
        };
        let limit = (!timeout.is_zero()).then_some(timeout);
        let mut called = client.call_tool(cancel, limit, tool, args).await;
        if called.as_ref().is_err_and(Error::session_expired) {
            let client = self
                .renew(cancel, &instance, &client)
                .await
                .map_err(not_running)?;
            called = client.call_tool(cancel, limit, tool, args).await;
        }
        match called {
            Ok(result) => Ok(render(&result)),
            Err(e) => Err(refused(match e.kind {
                Kind::Closed => format!("MCP server {server} stopped during the call: {e}"),
                _ if cancel.is_cancelled() => "context canceled".to_owned(),
                Kind::Deadline => format!(
                    "{tool} on {server} did not answer within {}",
                    gostd::time::duration_text(timeout)
                ),
                _ => format!("{tool} on {server} failed: {e}"),
            })),
        }
    }

    /// A server's current record, refusing a tool it no longer offers. A turn
    /// keeps the tools it was offered, so one switched off since is refused.
    fn callable(&self, server: &str, tool: &str) -> Result<Server, CallError> {
        let Some(s) = self.server(server).filter(Server::usable) else {
            return Err(refused(format!(
                "MCP server {server} is not configured or is turned off"
            )));
        };
        if !s.offers(tool) {
            return Err(refused(format!(
                "MCP tool {tool} on {server} is turned off"
            )));
        }
        Ok(s)
    }

    /// A running client, starting one when there is none. A start already under
    /// way is waited on rather than repeated, and a server that failed recently
    /// answers with its failure until its backoff has passed.
    async fn ensure(
        &self,
        cancel: &CancellationToken,
        instance: &Arc<Instance>,
    ) -> Result<Arc<Client>, Error> {
        loop {
            let wait = {
                let mut live = held(&instance.live);
                if let Some(c) = &live.client
                    && live.state == State::Running
                {
                    return Ok(c.clone());
                }
                if live.stopping {
                    return Err(Error::other("it is being stopped"));
                }
                live.starting.clone().map_or_else(
                    || {
                        if self.registry().closed {
                            return Err(Error::other("the harness is stopping"));
                        }
                        if live.state == State::Failed
                            && live.retry_at.is_some_and(|at| Instant::now() < at)
                        {
                            return Err(Error::other(live.error.clone()));
                        }
                        let done = CancellationToken::new();
                        live.starting = Some(done.clone());
                        live.state = State::Starting;
                        Ok((done, true))
                    },
                    |wait| Ok((wait, false)),
                )?
            };
            let (token, ours) = wait;
            if ours {
                // On a task of its own, so that a caller that goes away does
                // not leave the instance starting for ever.
                let start = self.clone().start(cancel.clone(), instance.clone(), token);
                return match self.0.work.spawn(start).await {
                    Ok(started) => started,
                    Err(e) => Err(Error::other(e.to_string())),
                };
            }
            tokio::select! {
                () = token.cancelled() => {}
                () = cancel.cancelled() => return Err(Error::canceled()),
            }
        }
    }

    /// A client with a new session, in place of one whose session the server
    /// no longer knows. Calls that find the same loss share the new one.
    async fn renew(
        &self,
        cancel: &CancellationToken,
        instance: &Arc<Instance>,
        lost: &Arc<Client>,
    ) -> Result<Arc<Client>, Error> {
        let ours = {
            let mut live = held(&instance.live);
            let ours = live.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, lost));
            if ours {
                live.client = None;
                live.state = State::Idle;
            }
            ours
        };
        if ours {
            let (lost, closing) = (lost.clone(), self.0.closing.clone());
            // Closing cancels what is in flight, so the calls holding the client
            // end first. This task and `watch` hold it as well.
            self.0.work.spawn(async move {
                while Arc::strong_count(&lost) > 2 && !closing.is_cancelled() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                lost.close().await;
            });
        }
        self.ensure(cancel, instance).await
    }

    async fn start(
        self,
        cancel: CancellationToken,
        instance: Arc<Instance>,
        done: CancellationToken,
    ) -> Result<Arc<Client>, Error> {
        let _done = done.drop_guard();
        let started = self.connect(&cancel, &instance).await;
        let unwanted = {
            let mut live = held(&instance.live);
            live.starting = None;
            let client = match started {
                Ok(client) => Arc::new(client),
                Err(e) => {
                    live.state = State::Failed;
                    live.error = e.message.clone();
                    self.back_off(&mut live);
                    return Err(e);
                }
            };
            if !live.stopping {
                live.client = Some(client.clone());
                live.state = State::Running;
                live.error.clear();
                live.failures = 0;
                drop(live);
                tokio::spawn(self.clone().watch(instance.clone(), client.clone()));
                return Ok(client);
            }
            client
        };
        unwanted.close().await;
        Err(Error::other("it is being stopped"))
    }

    fn back_off(&self, live: &mut Live) {
        let wait = self
            .0
            .backoff
            .get(live.failures)
            .or(self.0.backoff.last())
            .copied()
            .unwrap_or_default();
        live.retry_at = Some(Instant::now() + wait);
        live.failures += 1;
    }

    async fn connect(
        &self,
        cancel: &CancellationToken,
        instance: &Arc<Instance>,
    ) -> Result<Client, Error> {
        let spec = instance.server.spec(&instance.key.project);
        let log = matches!(spec, Spec::Stdio(_))
            .then(|| self.open_log(instance))
            .flatten();
        let manager = Arc::downgrade(&self.0);
        let name = instance.key.server.clone();
        let options = Options {
            version: self.0.version.clone(),
            on_notify: Some(Box::new(move |method| {
                if method == "notifications/tools/list_changed"
                    && let Some(inner) = manager.upgrade()
                {
                    held(&inner.registry).dirty.insert(name.clone());
                }
            })),
            log,
        };
        let stop = CancellationToken::new();
        let started = Client::start(&stop, Some(START_TIMEOUT), &spec, options);
        tokio::pin!(started);
        let result = tokio::select! {
            r = &mut started => r,
            () = cancel.cancelled() => { stop.cancel(); started.await }
            () = self.0.closing.cancelled() => { stop.cancel(); started.await }
        };
        result.map_err(slow_start)
    }

    /// Marks the instance failed when its connection ends without being asked
    /// to, so that the next call starts it again after the backoff.
    async fn watch(self, instance: Arc<Instance>, client: Arc<Client>) {
        client.done().cancelled().await;
        let mut live = held(&instance.live);
        let current = live
            .client
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, &client));
        if live.stopping || !current {
            return;
        }
        live.client = None;
        live.state = State::Failed;
        live.error = client
            .error()
            .map_or_else(|| "it stopped".to_owned(), |e| e.reason().to_owned());
        self.back_off(&mut live);
    }

    /// The server's stderr log, a full one moved aside first so that one
    /// earlier generation is kept.
    fn open_log(&self, instance: &Instance) -> Option<Log> {
        let mut live = held(&instance.live);
        if live.log.is_none() && !self.0.log_dir.is_empty() {
            let name = format!("mcp-{}.log", instance.key.server);
            let path = gostd::path::join(&[&self.0.log_dir, &name]);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_CAP) {
                let _ = std::fs::rename(&path, format!("{path}.1"));
            }
            let opened = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .mode(0o600)
                .open(&path);
            live.log = opened.ok().map(|f| Arc::new(Mutex::new(f)));
        }
        live.log.clone()
    }

    /// Every configured server. One running in several projects reads as
    /// running when any instance is, and failed when one failed and none runs.
    pub fn status(&self) -> Vec<ServerStatus> {
        let (names, instances, known) = {
            let reg = self.registry();
            let names: Vec<String> = reg.servers.keys().cloned().collect();
            let instances: Vec<Arc<Instance>> = reg.instances.values().cloned().collect();
            (names, instances, reg.tools.clone())
        };
        names
            .into_iter()
            .map(|name| {
                let mut st = ServerStatus {
                    name,
                    ..ServerStatus::default()
                };
                let tools = known
                    .get(&st.name)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(self.read_cache(&st.name).unwrap_or_default()));
                for t in tools.iter() {
                    st.tools.push(t.name.clone());
                    st.descriptions.insert(t.name.clone(), describe(t));
                }
                st.tools.sort();
                for instance in instances.iter().filter(|i| i.key.server == st.name) {
                    let live = held(&instance.live);
                    match live.state {
                        State::Running => {
                            st.running += 1;
                            st.state = State::Running;
                        }
                        State::Starting if st.state != State::Running => st.state = State::Starting,
                        State::Failed if st.state == State::Idle => {
                            st.state = State::Failed;
                            st.error.clone_from(&live.error);
                        }
                        _ => {}
                    }
                }
                st
            })
            .collect()
    }

    /// Starts a server that may not be saved, lists its tools and stops it. It
    /// shares nothing with the running instances.
    pub async fn probe(
        &self,
        cancel: &CancellationToken,
        server: &Server,
        project: &str,
    ) -> Result<(ServerInfo, Vec<Tool>, Vec<String>), Error> {
        let began = Instant::now();
        let options = Options {
            version: self.0.version.clone(),
            ..Options::default()
        };
        let client = Client::start(cancel, Some(START_TIMEOUT), &server.spec(project), options)
            .await
            .map_err(slow_start)?;
        let left = START_TIMEOUT.saturating_sub(began.elapsed());
        let listed = client.list_tools(cancel, Some(left)).await;
        client.close().await;
        let (tools, notes) = listed?;
        if !server.name.is_empty()
            && self
                .server(&server.name)
                .is_some_and(|cur| launch_fields(&cur) == launch_fields(server))
        {
            self.keep_tools(&server.name, tools.clone());
        }
        Ok((client.info().clone(), tools, notes))
    }

    /// Stops every server and refuses new ones.
    pub async fn close(&self) {
        let all: Vec<Arc<Instance>> = {
            let mut reg = self.registry();
            reg.closed = true;
            reg.instances.drain().map(|(_, i)| i).collect()
        };
        for instance in all {
            self.0.work.spawn(async move { instance.stop().await });
        }
        self.0.closing.cancel();
        self.0.work.close();
        self.0.work.wait().await;
    }

    #[cfg(test)]
    pub(crate) fn put_tools(&self, server: &str, tools: Vec<Tool>) {
        self.registry()
            .tools
            .insert(server.to_owned(), Arc::new(tools));
    }

    #[cfg(test)]
    pub(crate) fn is_dirty(&self, server: &str) -> bool {
        self.registry().dirty.contains(server)
    }
}

impl Instance {
    async fn stop(&self) {
        let client = {
            let mut live = held(&self.live);
            live.stopping = true;
            live.state = State::Idle;
            live.client.take()
        };
        if let Some(client) = client {
            client.close().await;
        }
        held(&self.live).log = None;
    }
}

impl McpCaller for Manager {
    fn call<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        project: &'a str,
        server: &'a str,
        tool: &'a str,
        args: &'a str,
        fallback: Duration,
    ) -> McpCalling<'a> {
        Box::pin(async move {
            self.call_tool(cancel, project, server, tool, args, fallback)
                .await
                .map_err(|e| e.message)
        })
    }
}

impl McpServers for Manager {
    fn enabled(&self) -> bool {
        Manager::enabled(self)
    }

    fn server(&self, name: &str) -> Option<Server> {
        Manager::server(self, name)
    }

    fn tools<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        project: &'a str,
    ) -> Pin<Box<dyn Future<Output = (Vec<Offered>, Vec<String>)> + Send + 'a>> {
        Box::pin(Manager::tools(self, cancel, project))
    }
}

fn slow_start(e: Error) -> Error {
    if e.kind != Kind::Deadline {
        return e;
    }
    Error::other(format!(
        "it did not finish starting within {}",
        gostd::time::duration_text(START_TIMEOUT)
    ))
}

/// The description the model reads, capped so that one server cannot fill the
/// head of the prompt.
fn describe(t: &Tool) -> String {
    let mut d = gostd::trim(&t.description);
    if d.is_empty() {
        d = &t.title;
    }
    match d.char_indices().nth(MAX_DESCRIPTION) {
        Some((at, _)) => format!("{}…", &d[..at]),
        None => d.to_owned(),
    }
}
