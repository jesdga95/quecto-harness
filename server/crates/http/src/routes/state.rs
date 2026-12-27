//! What the harness is set to: the state a page opens with, the model server's
//! own account, the tools, the settings and search.

use super::agents::{agents, not_an_address};
use crate::App;
use crate::body::body;
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use config::{Agent, Config, Mode, Search, SearchAccount, Toolset, WorkMode};
use hyper::StatusCode;
use llm::Backend as _;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// How long what an address said is reused.
const CACHE: Duration = Duration::from_secs(15);
const NO_ADDRESS: &str = "The agent has no address: add it in the agents dialog";
const NO_AGENT: &str = "No agent is selected: create one in the agents dialog";
const AGENTS_OFF: &str = "Every agent is disabled: enable one in the agents dialog";

/// What one address last said about itself and what it holds. Keyed by address,
/// key and protocol, so a changed address is another entry.
#[derive(Default)]
pub struct Reading {
    info: Option<(Instant, Result<llm::Info, llm::Error>)>,
    models: Option<(Instant, Result<Vec<llm::Model>, llm::Error>)>,
}

fn no_address() -> llm::Error {
    llm::Error::new(llm::ErrorKind::Other(String::new()), "probe", NO_ADDRESS)
}

/// A token that ends with `gone` or after `limit`.
pub async fn within<T>(
    gone: &CancellationToken,
    limit: Duration,
    work: impl AsyncFnOnce(&CancellationToken) -> T,
) -> T {
    let cancel = gone.child_token();
    let _done = cancel.clone().drop_guard();
    let timer = cancel.clone();
    let work = work(&cancel);
    tokio::pin!(work);
    tokio::select! {
        out = &mut work => out,
        () = tokio::time::sleep(limit) => {
            timer.cancel();
            work.await
        }
    }
}

#[derive(Serialize)]
struct ModelJson {
    id: String,
    status: String,
    ctx_hint: i64,
    ctx_source: String,
    modalities: Vec<String>,
    failed: bool,
    #[serde(skip_serializing_if = "is_zero")]
    exit_code: i64,
    /// Absent when the server does not say which levels it takes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    efforts: Vec<String>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn models_json(models: &[llm::Model]) -> Vec<ModelJson> {
    models
        .iter()
        .map(|m| ModelJson {
            id: m.id.clone(),
            status: m.status.as_str().to_owned(),
            ctx_hint: m.ctx_hint,
            ctx_source: m.ctx_source.clone(),
            modalities: m.modalities.clone(),
            failed: m.failed,
            exit_code: m.exit_code,
            efforts: m
                .efforts
                .iter()
                .flatten()
                .map(|e| e.as_str().to_owned())
                .collect(),
        })
        .collect()
}

#[derive(Serialize)]
struct ProtocolJson {
    name: &'static str,
    label: &'static str,
    hint: &'static str,
    sampling: &'static [&'static str],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    default: bool,
}

#[derive(Serialize)]
pub struct ConfigJson {
    agent: String,
    permissions: String,
    toolset: String,
    tools: Vec<String>,
    compact_at: f64,
    shell: String,
    command_timeout_s: u64,
    background_after_s: u64,
    output_limit_bytes: i64,
    max_tool_calls: i64,
    subagent_wait: bool,
    listen: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    note: String,
}

fn config_json(c: &Config) -> ConfigJson {
    ConfigJson {
        agent: c.agent_id.clone(),
        permissions: c.mode.as_str().to_owned(),
        toolset: c.toolset.as_str().to_owned(),
        tools: c.tools.clone(),
        compact_at: c.compact_at,
        shell: c.shell.clone(),
        command_timeout_s: c.command_timeout.as_secs(),
        background_after_s: c.background_after.as_secs(),
        output_limit_bytes: c.output_limit_bytes,
        max_tool_calls: c.max_tool_calls,
        subagent_wait: c.subagent_wait,
        listen: c.listen.clone(),
        note: String::new(),
    }
}

#[derive(Serialize)]
struct SearchJson {
    provider: String,
    paused: bool,
    max_hits: i64,
    max_chars: i64,
    timeout_s: u64,
    providers: Vec<AccountJson>,
    /// Every provider name there is.
    known: &'static [&'static str],
    /// Whether a turn is offered the tool.
    ready: bool,
}

#[derive(Serialize)]
struct AccountJson {
    name: String,
    url: String,
    key: String,
}

fn search_json(s: &Search) -> SearchJson {
    SearchJson {
        provider: s.provider.clone(),
        paused: s.paused,
        max_hits: s.max_hits,
        max_chars: s.max_chars,
        timeout_s: s.timeout.as_secs(),
        providers: s
            .accounts
            .iter()
            .map(|a| AccountJson {
                name: a.name.clone(),
                url: a.url.clone(),
                key: a.key.clone(),
            })
            .collect(),
        known: search::NAMES,
        ready: s.enabled(),
    }
}

fn text(e: Option<&llm::Error>) -> &str {
    e.map_or("", |e| &e.message)
}

fn kind(e: Option<&llm::Error>) -> &str {
    e.map_or("", |e| e.kind.as_str())
}

fn mode(info: &Result<llm::Info, llm::Error>) -> String {
    match info {
        Ok(info) if !info.mode.as_str().is_empty() => info.mode.as_str().to_owned(),
        _ => "unknown".to_owned(),
    }
}

fn reading_json(
    info: &Result<llm::Info, llm::Error>,
    models: &Result<Vec<llm::Model>, llm::Error>,
) -> Obj {
    let shown = info.clone().unwrap_or_default();
    Obj::new()
        .put("mode", &mode(info))
        .put("build", &shown.build)
        .put("autoload", &shown.autoload)
        .put("detect_error", text(info.as_ref().err()))
        .put("detect_kind", kind(info.as_ref().err()))
        .put(
            "models",
            &models_json(models.as_deref().unwrap_or_default()),
        )
        .put("models_error", text(models.as_ref().err()))
        .put("models_kind", kind(models.as_ref().err()))
}

fn client(app: &App, a: &Agent) -> Arc<llm::Client> {
    app.pool.get(&a.url, &a.key, &a.protocol)
}

impl App {
    fn reading_of<R>(&self, a: &Agent, f: impl FnOnce(&mut Reading) -> R) -> R {
        let key = llm::key(&a.url, &a.key, &a.protocol);
        let mut probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
        f(probes.entry(key).or_default())
    }

    /// Drops what was read at an agent's address and the clients no agent
    /// points at.
    pub(crate) fn forget(&self, a: &Agent) {
        let key = llm::key(&a.url, &a.key, &a.protocol);
        self.probes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        self.pool.retain(&self.cfg.agent_keys());
    }

    /// What an address says it is. A failure is retried once it is old, so a
    /// server that came up is noticed.
    async fn info(&self, a: &Agent, gone: &CancellationToken) -> Result<llm::Info, llm::Error> {
        let held = self.reading_of(a, |r| {
            r.info
                .as_ref()
                .filter(|(at, _)| at.elapsed() < CACHE)
                .map(|(_, v)| v.clone())
        });
        if let Some(v) = held {
            return v;
        }
        let v = if a.url.is_empty() {
            Err(no_address())
        } else {
            let client = client(self, a);
            within(gone, Duration::from_secs(5), async |cancel| {
                client.detect(cancel).await
            })
            .await
        };
        // A read that was called off says nothing about the address.
        if !gone.is_cancelled() {
            self.reading_of(a, |r| r.info = Some((Instant::now(), v.clone())));
        }
        v
    }

    async fn models(
        &self,
        a: &Agent,
        refresh: bool,
        gone: &CancellationToken,
    ) -> Result<Vec<llm::Model>, llm::Error> {
        let held = self.reading_of(a, |r| {
            r.models
                .as_ref()
                .filter(|(at, _)| !refresh && at.elapsed() < CACHE)
                .map(|(_, v)| v.clone())
        });
        if let Some(v) = held {
            return v;
        }
        let v = if a.url.is_empty() {
            Err(no_address())
        } else {
            let client = client(self, a);
            within(gone, Duration::from_secs(10), async |cancel| {
                client.models(cancel).await
            })
            .await
        };
        if !gone.is_cancelled() {
            self.reading_of(a, |r| r.models = Some((Instant::now(), v.clone())));
        }
        v
    }

    /// Warms the reading of the active agent, so a page does not wait.
    pub(crate) async fn warm(&self) {
        let Some(a) = self.cfg.config().agent().cloned() else {
            return;
        };
        let _ = self.info(&a, &self.closing).await;
        let _ = self.models(&a, false, &self.closing).await;
    }

    /// What one address answers, as the agents dialog draws it.
    pub(crate) async fn reading(&self, a: &Agent, refresh: bool, gone: &CancellationToken) -> Obj {
        let info = self.info(a, gone).await;
        let models = self.models(a, refresh, gone).await;
        reading_json(&info, &models)
    }

    /// What the address last answered, however old, without asking it. Nothing
    /// is known of one not read yet, which is not an error.
    fn held(&self, a: &Agent) -> Obj {
        let (info, models) = self.reading_of(a, |r| {
            (
                r.info.as_ref().map(|(_, v)| v.clone()),
                r.models.as_ref().map(|(_, v)| v.clone()),
            )
        });
        reading_json(
            &info.unwrap_or_else(|| Ok(llm::Info::default())),
            &models.unwrap_or_else(|| Ok(Vec::new())),
        )
    }
}

/// With `held=1` the reply waits for no model server.
pub async fn state(app: &Arc<App>, req: Req) -> Reply {
    let cfg = app.cfg.config();
    // Only the active agent is read: the rest are asked for one at a time.
    let mut out = match cfg.agent() {
        Some(a) if req.query("held") == "1" => app.held(a),
        Some(a) => app.reading(a, false, &req.gone).await,
        None => {
            let why = if cfg.agents.is_empty() {
                NO_AGENT
            } else {
                AGENTS_OFF
            };
            Obj::new()
                .put("mode", "unknown")
                .put("build", "")
                .put("autoload", &false)
                .put("detect_error", why)
                .put("detect_kind", "")
                .put("models", &[(); 0])
                .put("models_error", "")
                .put("models_kind", "")
        }
    };
    let protocols: Vec<ProtocolJson> = llm::protocols()
        .into_iter()
        .map(|s| ProtocolJson {
            name: s.name,
            label: s.label,
            hint: s.hint,
            sampling: s.sampling,
            default: s.name == llm::default_protocol(),
        })
        .collect();
    out.set("agents", &agents(&cfg.agents));
    out.set("agent", &cfg.agent_id);
    out.set("config", &config_json(&cfg));
    out.set("config_notes", &app.cfg.notes());
    out.set("search", &search_json(&cfg.search));
    out.set("projects", &cfg.projects);
    out.set("protocols", &protocols);
    out.set("os", app.os());
    out.set("version", &app.version);
    reply::ok(&out)
}

/// The models of the active agent's address, which every status event redraws.
pub async fn models(app: &Arc<App>, req: Req) -> Reply {
    let Some(a) = app.cfg.config().agent().cloned() else {
        return reply::error(StatusCode::CONFLICT, NO_AGENT);
    };
    match app.models(&a, req.query("refresh") == "1", &req.gone).await {
        Ok(models) => reply::ok(&Obj::new().put("models", &models_json(&models))),
        Err(e) => reply::error(StatusCode::BAD_GATEWAY, e.message),
    }
}

pub async fn props(app: &Arc<App>, req: Req) -> Reply {
    let id = req.query("id");
    if id.is_empty() {
        return reply::error(StatusCode::BAD_REQUEST, "No model id: pass ?id=<model>");
    }
    let Some(a) = app.cfg.config().agent().cloned() else {
        return reply::error(StatusCode::CONFLICT, NO_AGENT);
    };
    let client = client(app, &a);
    let props = within(&req.gone, Duration::from_secs(10), async |cancel| {
        client.props(cancel, &id).await
    })
    .await;
    match props {
        Ok(p) => reply::ok(
            &Obj::new()
                .put("model", &p.model)
                .put("n_ctx", &p.n_ctx)
                .put("total_slots", &p.total_slots)
                .put("sleeping", &p.sleeping)
                .put("caps", &p.caps),
        ),
        Err(e) if (400..500).contains(&e.status) => reply::error(
            StatusCode::CONFLICT,
            format!("Model \"{id}\" is not loaded: it loads on the first message"),
        ),
        Err(e) => reply::error(StatusCode::BAD_GATEWAY, e.message),
    }
}

/// The tools each toolset sends and the system prompt each renders, with the
/// first project and today's date and without rules or instructions.
pub async fn tool_view(app: &Arc<App>) -> Reply {
    app.blocking(|app| {
        let cfg = app.cfg.config();
        let project = cfg
            .projects
            .first()
            .cloned()
            .unwrap_or_else(|| "(no project)".to_owned());
        let date: String = gostd::Time::now().to_string().chars().take(10).collect();
        let offer = |set| tools::Offer {
            set,
            custom: Vec::new(),
            mode: WorkMode::Execute,
            ask: true,
            agents: true,
            message: true,
            search: true,
            schedule: true,
            mcp: Vec::new(),
        };
        let mut sent = BTreeMap::new();
        let mut prompted = BTreeMap::new();
        for set in [Toolset::Full, Toolset::Minimal, Toolset::ReadOnly] {
            let name = set.as_str().to_owned();
            let names = tools::names(&offer(set));
            prompted.insert(
                name.clone(),
                prompts::system(&prompts::SystemVars {
                    project: project.clone(),
                    os: app.os().to_owned(),
                    date: date.clone(),
                    not_all_tools: names.len() < tools::all_count(),
                    tools: names.iter().map(|n| (*n).to_owned()).collect(),
                    ..Default::default()
                }),
            );
            sent.insert(name, names);
        }
        #[derive(Serialize)]
        struct View {
            tools: Vec<protocol::ToolSpec>,
            sent: BTreeMap<String, Vec<&'static str>>,
            prompts: BTreeMap<String, String>,
            linked: &'static [&'static [&'static str]],
        }
        reply::ok(&View {
            tools: tools::debug_tools(&offer(Toolset::Full)),
            sent,
            prompts: prompted,
            linked: tools::linked(),
        })
    })
    .await
}

body! {
    struct Settings("", "struct { Permissions *string \"json:\\\"permissions\\\"\" }") {
        permissions: Option<String> => "permissions",
        toolset: Option<String> => "toolset",
        tools: Option<Vec<String>> => "tools",
        compact_at: Option<f64> => "compact_at",
        shell: Option<String> => "shell",
        command_timeout_s: Option<i64> => "command_timeout_s",
        background_after_s: Option<i64> => "background_after_s",
        output_limit_bytes: Option<i64> => "output_limit_bytes",
        max_tool_calls: Option<i64> => "max_tool_calls",
        subagent_wait: Option<bool> => "subagent_wait",
        listen: Option<String> => "listen",
    }
    struct SearchBody("searchBody", "server.searchBody") {
        provider: Option<String> => "provider",
        paused: Option<bool> => "paused",
        max_hits: Option<i64> => "max_hits",
        max_chars: Option<i64> => "max_chars",
        timeout_s: Option<i64> => "timeout_s",
        providers: Option<Vec<AccountBody>> => "providers",
    }
    struct AccountBody("searchAccountBody", "server.searchAccountBody") {
        name: Option<String> => "name",
        url: Option<String> => "url",
        key: Option<String> => "key",
    }
    struct SearchProbe("", "struct { Provider string \"json:\\\"provider\\\"\"; URL *string \"json:\\\"url\\\"\"; Key *string \"json:\\\"key\\\"\" }") {
        provider: String => "provider",
        url: Option<String> => "url",
        key: Option<String> => "key",
    }
}

fn seconds(s: i64) -> Duration {
    Duration::from_secs(u64::try_from(s).unwrap_or(0))
}

impl Settings {
    fn check(&self, before: &Config) -> Result<Vec<String>, String> {
        if self
            .max_tool_calls
            .is_some_and(|v| !(0..=1000).contains(&v))
        {
            return Err("Max tool calls is outside 0 to 1000: 0 is no limit".to_owned());
        }
        if self
            .background_after_s
            .is_some_and(|v| !(0..=3600).contains(&v))
        {
            return Err(
                "Background after is outside 0 to 3600 seconds: 0 waits for the timeout".to_owned(),
            );
        }
        if let Some(p) = &self.permissions
            && !config::valid_mode(p)
        {
            return Err(format!("Permissions \"{p}\" is not ask, allowlist or full"));
        }
        if let Some(t) = &self.toolset
            && !config::valid_toolset(t)
        {
            return Err(format!("Toolset \"{t}\" is not {}", config::TOOLSET_NAMES));
        }
        if let Some(listen) = &self.listen
            && *listen != before.listen
            && crate::split_host(listen).is_some()
            && !crate::loopback(listen)
        {
            return Err(format!(
                "Listen \"{listen}\" is not a loopback address: use 127.0.0.1 and a port"
            ));
        }
        let picked = match &self.tools {
            Some(wanted) => tools::pick(wanted)?,
            None => Vec::new(),
        };
        if self.toolset.as_deref() == Some("custom")
            && picked.is_empty()
            && (self.tools.is_some() || before.tools.is_empty())
        {
            return Err("Turn on at least one tool".to_owned());
        }
        Ok(picked)
    }
}

pub async fn put_config(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Settings = req.json().await?;
    Ok(app
        .blocking(move |app| {
            let before = app.cfg.config();
            let picked = match body.check(&before) {
                Ok(picked) => picked,
                Err(e) => return reply::error(StatusCode::BAD_REQUEST, e),
            };
            let saved = app.cfg.update(|c| {
                if let Some(v) = &body.permissions {
                    c.mode = Mode::from(v.as_str());
                }
                if let Some(v) = &body.toolset {
                    c.toolset = Toolset::from(v.as_str());
                }
                if !picked.is_empty() {
                    c.tools = picked.clone();
                }
                if let Some(v) = body.compact_at {
                    c.compact_at = v;
                }
                if let Some(v) = &body.shell {
                    c.shell.clone_from(v);
                }
                if let Some(v) = body.command_timeout_s {
                    c.command_timeout = seconds(v);
                }
                if let Some(v) = body.background_after_s {
                    c.background_after = seconds(v);
                }
                if let Some(v) = body.output_limit_bytes {
                    c.output_limit_bytes = v;
                }
                if let Some(v) = body.max_tool_calls {
                    c.max_tool_calls = v;
                }
                if let Some(v) = body.subagent_wait {
                    c.subagent_wait = v;
                }
                if let Some(v) = &body.listen {
                    c.listen.clone_from(v);
                }
            });
            match saved {
                Ok(cfg) => {
                    let mut out = config_json(&cfg);
                    if body.listen.is_some() && cfg.listen != before.listen {
                        out.note = "Listen changes take effect on restart".to_owned();
                    }
                    reply::ok(&out)
                }
                Err(e) => reply::error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        })
        .await)
}

impl SearchBody {
    /// Refuses a value the block cannot hold, before anything is written.
    fn check(&self) -> Result<(), String> {
        if let Some(p) = &self.provider
            && !p.is_empty()
            && !search::valid_name(p)
        {
            return Err(format!(
                "Provider \"{p}\" is not in the list of allowed providers: leave it empty to turn search off"
            ));
        }
        let outside = |v: Option<i64>, least, most| v.is_some_and(|v| v < least || v > most);
        if outside(self.max_hits, 1, config::MAX_SEARCH_MAX_HITS) {
            return Err(format!(
                "Results is outside 1 to {}",
                config::MAX_SEARCH_MAX_HITS
            ));
        }
        let (least, most) = (config::MIN_SEARCH_MAX_CHARS, config::MAX_SEARCH_MAX_CHARS);
        if outside(self.max_chars, least, most) {
            return Err(format!("Characters is outside {least} to {most}"));
        }
        if outside(self.timeout_s, 1, config::MAX_SEARCH_TIMEOUT_S) {
            return Err(format!(
                "Timeout is outside 1 to {} seconds",
                config::MAX_SEARCH_TIMEOUT_S
            ));
        }
        for url in self
            .providers
            .iter()
            .flatten()
            .filter_map(|a| a.url.as_ref())
        {
            let trimmed = gostd::text::trim(url);
            if !trimmed.is_empty() && config::valid_address(trimmed).is_none() {
                return Err(not_an_address(url));
            }
        }
        Ok(())
    }

    /// Folds the body over the block. The accounts it carries replace the old
    /// ones whole.
    fn apply(&self, s: &mut Search) {
        if let Some(p) = &self.provider {
            s.provider = gostd::text::trim(p).to_owned();
        }
        if let Some(v) = self.paused {
            s.paused = v;
        }
        if let Some(v) = self.max_hits {
            s.max_hits = v;
        }
        if let Some(v) = self.max_chars {
            s.max_chars = v;
        }
        if let Some(v) = self.timeout_s {
            s.timeout = seconds(v);
        }
        if let Some(accounts) = &self.providers {
            let named = |a: &AccountBody| {
                let name = gostd::text::trim(a.name.as_deref().unwrap_or_default());
                (!name.is_empty()).then(|| SearchAccount {
                    name: name.to_owned(),
                    url: gostd::text::trim(a.url.as_deref().unwrap_or_default()).to_owned(),
                    key: a.key.clone().unwrap_or_default(),
                })
            };
            s.accounts = accounts.iter().filter_map(named).collect();
        }
    }
}

pub async fn put_search(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: SearchBody = req.json().await?;
    if let Err(e) = body.check() {
        return Err(reply::error(StatusCode::BAD_REQUEST, e));
    }
    Ok(app
        .blocking(
            move |app| match app.cfg.update(|c| body.apply(&mut c.search)) {
                Ok(cfg) => reply::ok(&Obj::new().put("search", &search_json(&cfg.search))),
                Err(e) => reply::error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            },
        )
        .await)
}

/// The Test button. It spends one billed request and answers 200 even on a
/// failure, which the pane draws inside the form.
pub async fn probe_search(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: SearchProbe = req.json().await?;
    let refuse = |message: String| Err(reply::error(StatusCode::BAD_REQUEST, message));
    if body.provider.is_empty() {
        return refuse("Pick a provider first".to_owned());
    }
    if !search::valid_name(&body.provider) {
        return refuse(format!(
            "Provider \"{}\" is not in the list of allowed providers",
            body.provider
        ));
    }
    let url = gostd::text::trim(body.url.as_deref().unwrap_or_default()).to_owned();
    if !url.is_empty() && config::valid_address(&url).is_none() {
        return refuse(not_an_address(&url));
    }
    let key = body.key.unwrap_or_default();
    let provider = match app.searches.get(&body.provider, &url, &key) {
        Ok(p) => p,
        Err(e) => return refuse(e.to_string()),
    };
    let mut limit = app.cfg.config().search.timeout;
    if limit.is_zero() {
        limit = config::DEFAULT_SEARCH_TIMEOUT;
    }
    let checked = within(&req.gone, limit, async |cancel| {
        provider.check(cancel).await
    })
    .await;
    Ok(match checked {
        Ok(()) => reply::done(),
        Err(e) => reply::ok(&Obj::new().put("ok", &false).put("error", &e.to_string())),
    })
}
