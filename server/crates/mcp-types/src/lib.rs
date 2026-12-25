//! An MCP server as it is configured, the names its tools are sent under, and
//! what a turn is offered and gets back.

use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Starts the name of every tool that comes from a server, which keeps one
/// from colliding with a built-in tool.
pub const WIRE_PREFIX: &str = "mcp__";

/// The longest tool name the OpenAI protocols accept.
const MAX_WIRE_NAME: usize = 64;

/// The name a server's tool is sent under, or None when it does not fit.
/// Characters a tool name may not carry become underscores.
pub fn wire_name(server: &str, tool: &str) -> Option<String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let tool: String = tool
        .chars()
        .map(|c| if allowed(c) { c } else { '_' })
        .collect();
    let name = format!("{WIRE_PREFIX}{server}__{tool}");
    (!server.is_empty() && !tool.is_empty() && name.len() <= MAX_WIRE_NAME).then_some(name)
}

/// Whether a tool name is one a server's tool is sent under.
pub fn is_wire(name: &str) -> bool {
    name.starts_with(WIRE_PREFIX)
}

/// How a server is reached, as its record states it. Any other text is kept as
/// written, so that a save does not turn it into another type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    Stdio,
    Http,
    Other(String),
}

impl Transport {
    pub fn as_str(&self) -> &str {
        match self {
            Transport::Stdio => "stdio",
            Transport::Http => "http",
            Transport::Other(s) => s,
        }
    }
}

impl From<&str> for Transport {
    fn from(s: &str) -> Self {
        match s {
            "stdio" => Transport::Stdio,
            "http" => Transport::Http,
            other => Transport::Other(other.to_owned()),
        }
    }
}

impl Default for Transport {
    fn default() -> Self {
        Transport::Other(String::new())
    }
}

/// One configured server, resolved. The problem is set when the record cannot
/// run as written; it is kept so that a save does not lose the record.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Server {
    pub name: String,
    pub enabled: bool,
    pub transport: Transport,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// Bounds one tool call. Zero takes the command timeout.
    pub timeout: Duration,
    /// The user's word that no tool on this server changes anything. It is
    /// never taken from the server's own annotations.
    pub read_only: bool,
    /// The tools that run without a card in allowlist mode.
    pub allow: Vec<String>,
    /// The tools never offered to a turn.
    pub disabled: Vec<String>,
    pub problem: String,
}

/// Replaced by the session's project root. A server whose command line or
/// environment names it runs once per project.
const PROJECT: &str = "{project}";

impl Server {
    /// Whether the server is offered to a turn.
    pub fn usable(&self) -> bool {
        self.enabled && self.problem.is_empty()
    }

    /// Whether a tool runs without a card in allowlist mode.
    pub fn allows(&self, tool: &str) -> bool {
        self.allow.iter().any(|t| t == tool)
    }

    /// Whether a tool is offered to a turn.
    pub fn offers(&self, tool: &str) -> bool {
        !self.disabled.iter().any(|t| t == tool)
    }

    /// Whether the server runs once per project.
    pub fn per_project(&self) -> bool {
        self.transport == Transport::Stdio
            && self
                .args
                .iter()
                .chain(self.env.values())
                .chain([&self.cwd])
                .any(|v| v.contains(PROJECT))
    }

    /// How to reach the server for one project. An empty project leaves the
    /// token as written.
    pub fn spec(&self, project: &str) -> Spec {
        let fill = |v: &str| {
            if project.is_empty() {
                v.to_owned()
            } else {
                v.replace(PROJECT, project)
            }
        };
        if self.transport == Transport::Http {
            return Spec::Http(HttpSpec {
                url: self.url.clone(),
                headers: self.headers.clone(),
            });
        }
        let mut env: Vec<String> = self
            .env
            .iter()
            .map(|(k, v)| format!("{k}={}", fill(v)))
            .collect();
        env.sort_unstable();
        Spec::Stdio(StdioSpec {
            command: self.command.clone(),
            args: self.args.iter().map(|a| fill(a)).collect(),
            env,
            dir: fill(&self.cwd),
        })
    }
}

/// How one server is reached.
#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    Stdio(StdioSpec),
    Http(HttpSpec),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StdioSpec {
    pub command: String,
    pub args: Vec<String>,
    /// Added to the harness's own environment, as KEY=value.
    pub env: Vec<String>,
    /// The working directory. Empty is the harness's own.
    pub dir: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HttpSpec {
    pub url: String,
    /// Sent with every request, which is where a static credential lives.
    pub headers: BTreeMap<String, String>,
}

/// One tool as a turn offers it: the name it is sent under, where it comes
/// from, and the schema as the server listed it.
#[derive(Debug, Clone)]
pub struct Offered {
    pub wire: String,
    pub server: String,
    pub tool: String,
    pub description: String,
    pub schema: Arc<RawValue>,
    pub read_only: bool,
}

/// One decoded picture from a result.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub mime: String,
    pub data: Vec<u8>,
}

/// A result as the model reads it: text, the pictures that go with it, and
/// whether the tool said it failed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rendered {
    pub text: String,
    pub images: Vec<Image>,
    pub is_error: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_fit_the_protocol() {
        for (server, tool, want) in [
            ("figma", "get_code", "mcp__figma__get_code"),
            ("gh", "list.issues v2", "mcp__gh__list_issues_v2"),
        ] {
            assert_eq!(wire_name(server, tool).as_deref(), Some(want));
        }
        assert_eq!(
            wire_name("fs", "read.it é/x").as_deref(),
            Some("mcp__fs__read_it___x")
        );
        assert_eq!((wire_name("", "x"), wire_name("fs", "")), (None, None));
        assert_eq!(wire_name("s", &"x".repeat(56)).map(|n| n.len()), Some(64));
        assert_eq!(wire_name("s", &"x".repeat(57)), None);
        assert!(is_wire("mcp__fs__x") && !is_wire("mcp_fs"));
    }

    #[test]
    fn the_project_goes_into_the_spec() {
        let map = |v: &[(&str, &str)]| {
            v.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let mut s = Server {
            transport: Transport::Stdio,
            command: "srv".into(),
            args: vec!["{project}/x".into()],
            env: map(&[("B", "2"), ("A", "{project}")]),
            cwd: "{project}".into(),
            ..Server::default()
        };
        assert!(s.per_project());
        let Spec::Stdio(spec) = s.spec("/p") else {
            panic!("not stdio")
        };
        assert_eq!(
            (spec.args, spec.dir),
            (vec!["/p/x".to_owned()], "/p".to_owned())
        );
        assert_eq!(spec.env, ["A=/p", "B=2"]);
        let Spec::Stdio(spec) = s.spec("") else {
            panic!("not stdio")
        };
        assert_eq!(spec.dir, "{project}");
        s.transport = Transport::Http;
        assert!(!s.per_project() && matches!(s.spec("/p"), Spec::Http(_)));
    }
}
