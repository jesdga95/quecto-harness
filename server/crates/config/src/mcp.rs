//! mcp.json: the mcpServers object that MCP servers publish in their READMEs,
//! with the harness's own fields beside the published ones.

use crate::{Error, McpServer, Store, Transport, fail, write_atomic};
use gostd::fs::op_error;
use gostd::go_struct;
use gostd::text::quote;
use mcp_types::{WIRE_PREFIX, wire_name};
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::time::Duration;

/// The longest a tool call may be given, in seconds.
pub const MAX_MCP_TIMEOUT_S: i64 = 3600;

go_struct! {
    pub struct FileMcp {
        pub servers: BTreeMap<String, FileMcpServer> => "mcpServers",
    }

    pub struct FileMcpServer {
        pub kind: Option<String> => "type" omitempty,
        pub command: Option<String> => "command" omitempty,
        pub args: Vec<String> => "args" omitempty,
        pub env: BTreeMap<String, String> => "env" omitempty,
        pub cwd: Option<String> => "cwd" omitempty,
        pub url: Option<String> => "url" omitempty,
        pub headers: BTreeMap<String, String> => "headers" omitempty,
        pub enabled: Option<bool> => "enabled" omitempty,
        pub timeout_s: Option<i64> => "timeout_s" omitempty,
        pub read_only: Option<bool> => "read_only" omitempty,
        pub allow: Vec<String> => "allow" omitempty,
        pub disabled: Vec<String> => "disabled_tools" omitempty,
    }
}

/// The servers sorted by name, so the same file always gives the same tool
/// order. A record that cannot run is kept with its problem, which is also a note.
pub fn resolve_mcp(f: &FileMcp) -> (Vec<McpServer>, Vec<String>) {
    let servers: Vec<McpServer> = f
        .servers
        .iter()
        .map(|(n, s)| resolve_server(n, s))
        .collect();
    let notes = servers
        .iter()
        .filter(|s| !s.problem.is_empty())
        .map(|s| format!("MCP server {} cannot run. {}", quote(&s.name), s.problem))
        .collect();
    (servers, notes)
}

/// Strict, so that the server part of a tool's wire name is the name itself.
fn valid_server_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn resolve_server(name: &str, f: &FileMcpServer) -> McpServer {
    let text = |v: &Option<String>| v.clone().unwrap_or_default();
    let mut s = McpServer {
        name: name.to_owned(),
        enabled: f.enabled.unwrap_or(true),
        transport: Transport::default(),
        command: text(&f.command),
        args: f.args.clone(),
        env: f.env.clone(),
        cwd: text(&f.cwd),
        url: text(&f.url),
        headers: f.headers.clone(),
        timeout: Duration::ZERO,
        read_only: f.read_only.unwrap_or_default(),
        allow: normalise_tools(&f.allow),
        disabled: normalise_tools(&f.disabled),
        problem: String::new(),
    };
    // The first problem found is the one shown.
    let mut problems = Vec::new();
    if !valid_server_name(name) {
        problems.push("The name may hold only letters, digits, - and _, up to 32.".to_owned());
    }
    match f.kind.as_deref() {
        // The aliases are the spellings other clients write in the same file.
        Some("http" | "streamable-http" | "streamableHttp") => s.transport = Transport::Http,
        Some(kind) => {
            s.transport = kind.into();
            if s.transport != Transport::Stdio {
                problems.push(format!("Type {} is not stdio or http.", quote(kind)));
            }
        }
        None if !s.command.is_empty() => s.transport = Transport::Stdio,
        // A legacy SSE server is not supported, so an address alone can only
        // mean Streamable HTTP.
        None if !s.url.is_empty() => s.transport = Transport::Http,
        None => problems.push("Set a command or a url.".to_owned()),
    }
    if s.transport == Transport::Stdio && s.command.is_empty() {
        problems.push("A stdio server needs a command.".to_owned());
    }
    if s.transport == Transport::Http
        && !s.url.starts_with("http://")
        && !s.url.starts_with("https://")
    {
        problems.push("An http server needs a url starting http:// or https://.".to_owned());
    }
    match f.timeout_s {
        Some(n) if (1..=MAX_MCP_TIMEOUT_S).contains(&n) => {
            s.timeout = Duration::from_secs(n as u64)
        }
        Some(n) => problems.push(format!(
            "Timeout {n} is outside 1 to {MAX_MCP_TIMEOUT_S} seconds."
        )),
        None => {}
    }
    s.problem = problems.into_iter().next().unwrap_or_default();
    s
}

impl FileMcp {
    /// The servers in the file's shape. A field at its default is left out, so
    /// a written file stays close to a pasted one.
    pub fn from_servers(servers: &[McpServer]) -> FileMcp {
        let text = |v: &str| (!v.is_empty()).then(|| v.to_owned());
        let file = |s: &McpServer| FileMcpServer {
            kind: text(s.transport.as_str()),
            command: text(&s.command),
            args: s.args.clone(),
            env: s.env.clone(),
            cwd: text(&s.cwd),
            url: text(&s.url),
            headers: s.headers.clone(),
            enabled: (!s.enabled).then_some(false),
            timeout_s: (!s.timeout.is_zero()).then_some(s.timeout.as_secs() as i64),
            read_only: s.read_only.then_some(true),
            allow: s.allow.clone(),
            disabled: s.disabled.clone(),
        };
        FileMcp {
            servers: servers.iter().map(|s| (s.name.clone(), file(s))).collect(),
        }
    }
}

/// Trimmed, sorted and without empties or repeats.
fn normalise_tools(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = list
        .iter()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Reads mcp.json. A missing file is no servers, which is MCP off.
pub(crate) fn read_mcp(path: &str) -> Result<FileMcp, Error> {
    match std::fs::read(path) {
        Ok(raw) => gostd::from_slice(&raw).or_else(|e| {
            fail(format!(
                "Read {path}: {e}: fix the JSON or delete the file to turn MCP off"
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(FileMcp::default()),
        Err(e) => fail(format!("Read {path}: {}", op_error("open", path, &e))),
    }
}

impl Store {
    /// The configured servers, sorted by name.
    pub fn mcp(&self) -> Vec<McpServer> {
        self.read().mcp.clone()
    }

    pub fn mcp_server(&self, name: &str) -> Option<McpServer> {
        self.read().mcp.iter().find(|s| s.name == name).cloned()
    }

    /// Replaces every server and writes mcp.json. Answers the servers as
    /// resolved, problems included.
    pub fn set_mcp(&self, servers: &[McpServer]) -> Result<Vec<McpServer>, Error> {
        let mut seen = HashSet::new();
        if let Some(s) = servers.iter().find(|s| !seen.insert(&s.name)) {
            return fail(format!(
                "Two servers are named {}: give each its own name",
                s.name
            ));
        }
        let (resolved, notes) = resolve_mcp(&FileMcp::from_servers(servers));
        let mut state = self.write();
        (state.mcp, state.mcp_notes) = (resolved, notes);
        self.persist_mcp(&state.mcp)?;
        Ok(state.mcp.clone())
    }

    /// Whether the tool sent under a wire name is on its server's allow list.
    /// The wire name is rebuilt, since it cannot be read back.
    pub fn mcp_allows(&self, wire: &str) -> bool {
        self.read().mcp.iter().any(|s| {
            wire.starts_with(&format!("{WIRE_PREFIX}{}__", s.name))
                && s.allow
                    .iter()
                    .any(|t| wire_name(&s.name, t).as_deref() == Some(wire))
        })
    }

    /// Adds a tool to a server's allow list.
    pub fn allow_mcp(&self, server: &str, tool: &str) -> Result<(), Error> {
        let mut state = self.write();
        let Some(s) = state.mcp.iter_mut().find(|s| s.name == server) else {
            return fail(format!(
                "No MCP server is named {server}: it may have been removed"
            ));
        };
        if s.allows(tool) {
            return Ok(());
        }
        s.allow.push(tool.to_owned());
        s.allow = normalise_tools(&s.allow);
        self.persist_mcp(&state.mcp)
    }

    fn persist_mcp(&self, servers: &[McpServer]) -> Result<(), Error> {
        let text = crate::store::pretty(&FileMcp::from_servers(servers))?;
        write_atomic(&self.paths().mcp, text.as_bytes(), 0o600)
    }
}
