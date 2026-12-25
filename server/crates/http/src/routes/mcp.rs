//! The MCP servers: the records, where each stands, and the Test button.

use crate::App;
use crate::body::body;
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use config::{McpServer, Transport};
use hyper::StatusCode;
use mcp::ServerStatus;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

body! {
    struct ServerBody("mcpServerBody", "server.mcpServerBody") {
        name: String => "name",
        enabled: Option<bool> => "enabled",
        transport: String => "transport",
        command: String => "command",
        args: Vec<String> => "args",
        env: BTreeMap<String, String> => "env",
        cwd: String => "cwd",
        url: String => "url",
        headers: BTreeMap<String, String> => "headers",
        timeout_s: i64 => "timeout_s",
        read_only: bool => "read_only",
        allow: Vec<String> => "allow",
        disabled: Vec<String> => "disabled_tools",
    }
    struct Servers("", "struct { Servers []server.mcpServerBody \"json:\\\"servers\\\"\" }") {
        servers: Vec<ServerBody> => "servers",
    }
}

/// One server as the settings dialog draws it: the record as configured, then
/// where it stands.
#[derive(Serialize)]
struct ServerJson<'a> {
    name: &'a str,
    enabled: bool,
    transport: &'a str,
    command: &'a str,
    args: &'a [String],
    env: &'a BTreeMap<String, String>,
    cwd: &'a str,
    url: &'a str,
    headers: &'a BTreeMap<String, String>,
    timeout_s: u64,
    read_only: bool,
    allow: &'a [String],
    disabled_tools: &'a [String],
    problem: &'a str,
    state: &'a str,
    error: String,
    tools: &'a [String],
    running: i64,
    descriptions: &'a BTreeMap<String, String>,
}

fn listed(app: &App) -> Reply {
    let status: BTreeMap<String, ServerStatus> = app
        .mcp
        .status()
        .into_iter()
        .map(|s| (s.name.clone(), s))
        .collect();
    let servers = app.cfg.mcp();
    let absent = ServerStatus::default();
    let rows: Vec<ServerJson> = servers
        .iter()
        .map(|s| {
            let st = status.get(&s.name).unwrap_or(&absent);
            ServerJson {
                name: &s.name,
                enabled: s.enabled,
                transport: s.transport.as_str(),
                command: &s.command,
                args: &s.args,
                env: &s.env,
                cwd: &s.cwd,
                url: &s.url,
                headers: &s.headers,
                timeout_s: s.timeout.as_secs(),
                read_only: s.read_only,
                allow: &s.allow,
                disabled_tools: &s.disabled,
                problem: &s.problem,
                state: st.state.as_str(),
                error: if st.error.is_empty() {
                    String::new()
                } else {
                    format!("The last start failed: {}", st.error)
                },
                tools: &st.tools,
                running: st.running,
                descriptions: &st.descriptions,
            }
        })
        .collect();
    reply::ok(&Obj::new().put("servers", &rows))
}

impl ServerBody {
    /// Checks what the dialog cannot leave wrong. A record that is complete
    /// but cannot run is kept, and drawn with its problem.
    fn record(self) -> Result<McpServer, String> {
        let name = gostd::text::trim(&self.name).to_owned();
        let letter = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if !(1..=32).contains(&name.len()) || !name.chars().all(letter) {
            return Err(format!(
                "Server name \"{}\" may hold only letters, digits, - and _, up to 32",
                self.name
            ));
        }
        if !(0..=config::MAX_MCP_TIMEOUT_S).contains(&self.timeout_s) {
            return Err(format!(
                "The timeout for {name} is outside 1 to 3600 seconds"
            ));
        }
        // A row with no name is an empty row of the dialog's list.
        let clean = |map: BTreeMap<String, String>| {
            map.into_iter()
                .filter_map(|(k, v)| {
                    let k = gostd::text::trim(&k).to_owned();
                    (!k.is_empty()).then_some((k, v))
                })
                .collect()
        };
        let trim = |s: &str| gostd::text::trim(s).to_owned();
        Ok(McpServer {
            name,
            enabled: self.enabled.unwrap_or(true),
            transport: Transport::from(trim(&self.transport).as_str()),
            command: trim(&self.command),
            args: self.args,
            env: clean(self.env),
            cwd: trim(&self.cwd),
            url: trim(&self.url),
            headers: clean(self.headers),
            timeout: Duration::from_secs(u64::try_from(self.timeout_s).unwrap_or(0)),
            read_only: self.read_only,
            allow: self.allow,
            disabled: self.disabled,
            problem: String::new(),
        })
    }
}

fn bad(message: String) -> Reply {
    reply::error(StatusCode::BAD_REQUEST, message)
}

pub async fn list(app: &Arc<App>) -> Reply {
    app.blocking(|app| listed(app)).await
}

/// Replaces every server and hands the list to the running ones, which restart
/// where their launch changed.
pub async fn save(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Servers = req.json().await?;
    let records: Result<Vec<McpServer>, String> =
        body.servers.into_iter().map(ServerBody::record).collect();
    let records = records.map_err(bad)?;
    // Two saves reach the running servers in the order they were written.
    let saving = app.saving_mcp.lock().await;
    let saved = app
        .blocking(move |app| app.cfg.set_mcp(&records))
        .await
        .map_err(|e| bad(e.to_string()))?;
    app.mcp.configure(&saved);
    drop(saving);
    Ok(list(app).await)
}

fn not_started(error: String) -> Reply {
    reply::ok(&Obj::new().put("ok", &false).put("error", &error))
}

/// Starts the server as drawn, which may not be saved, lists its tools and
/// stops it. It answers 200 even on a failure.
pub async fn probe(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: ServerBody = req.json().await?;
    let srv = body.record().map_err(bad)?;
    let (resolved, _) = config::resolve_mcp(&config::FileMcp::from_servers(&[srv]));
    let Some(srv) = resolved.into_iter().next() else {
        return Ok(not_started(
            "The server record could not be read".to_owned(),
        ));
    };
    if !srv.problem.is_empty() {
        return Ok(not_started(srv.problem));
    }
    let project = if srv.per_project() {
        app.cfg
            .config()
            .projects
            .first()
            .cloned()
            .unwrap_or_default()
    } else {
        String::new()
    };
    let cancel = req.gone.child_token();
    let _done = cancel.clone().drop_guard();
    #[derive(Serialize)]
    struct Found<'a> {
        name: &'a str,
        description: &'a str,
    }
    Ok(match app.mcp.probe(&cancel, &srv, &project).await {
        Err(e) => not_started(format!("The server did not start: {e}")),
        Ok((info, tools, notes)) => {
            let found: Vec<Found> = tools
                .iter()
                .map(|t| Found {
                    name: &t.name,
                    description: &t.description,
                })
                .collect();
            let server = Obj::new()
                .put("name", &info.name)
                .put("protocol", &info.protocol)
                .put("version", &info.version);
            reply::ok(
                &Obj::new()
                    .put("ok", &true)
                    .put("server", &server)
                    .put("tools", &found)
                    .put("notes", &notes),
            )
        }
    })
}
