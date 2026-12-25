//! MCP tools as a turn sees them, against a server held in memory.

use super::agent::tool_entries;
use super::*;
use crate::McpServers;
use crate::toolrun::reads_only;
use config::{Toolset, WorkMode};
use mcp_types::{Offered, Rendered, Transport};
use perms::{Decision, DecisionKind};
use serde_json::json;
use serde_json::value::RawValue;

/// Echoes each call's arguments.
struct Fake {
    cfg: Arc<config::Store>,
}

impl tools::McpCaller for Fake {
    fn call<'a>(
        &'a self,
        _: &'a CancellationToken,
        _: &'a str,
        _: &'a str,
        _: &'a str,
        args: &'a str,
        _: Duration,
    ) -> tools::McpCalling<'a> {
        Box::pin(async move {
            Ok(Rendered {
                text: format!("echo: {args}"),
                ..Rendered::default()
            })
        })
    }
}

fn offered(server: &str, tool: &str, read_only: bool) -> Offered {
    let schema = r#"{"type":"object","properties":{"text":{"type":"string"}}}"#;
    Offered {
        wire: format!("mcp__{server}__{tool}"),
        server: server.into(),
        tool: tool.into(),
        description: "Echoes its arguments.".into(),
        schema: RawValue::from_string(schema.into())
            .expect("a schema")
            .into(),
        read_only,
    }
}

impl McpServers for Fake {
    fn enabled(&self) -> bool {
        self.cfg.mcp().iter().any(|s| s.enabled)
    }

    fn server(&self, name: &str) -> Option<mcp_types::Server> {
        self.cfg.mcp_server(name)
    }

    fn tools<'a>(
        &'a self,
        _: &'a CancellationToken,
        _: &'a str,
    ) -> crate::Boxed<'a, (Vec<Offered>, Vec<String>)> {
        let servers = self.cfg.mcp().into_iter();
        let found = servers.map(|s| offered(&s.name, "echo", false)).collect();
        Box::pin(async move { (found, Vec::new()) })
    }
}

fn with_mcp(h: &Harness, names: &[&str]) {
    let server = |name: &&str| mcp_types::Server {
        name: (*name).to_owned(),
        enabled: true,
        transport: Transport::Stdio,
        command: "echo-server".into(),
        ..mcp_types::Server::default()
    };
    let servers: Vec<_> = names.iter().map(server).collect();
    h.cfg.set_mcp(&servers).expect("saved");
    h.engine.set_mcp(Arc::new(Fake { cfg: h.cfg.clone() }));
}

#[test]
fn an_mcp_tool_is_carded_run_and_sent() {
    let h = Harness::new(&["stream_mcp.txt", "stream_plain.txt"]);
    with_mcp(&h, &["fake"]);
    let s = h.session();
    h.send(&s, "echo hi");
    let id = h.wait_card(&s);
    let req = h.broker.lookup(&id).expect("a card");
    assert_eq!(req.tool, "mcp__fake__echo");
    assert_eq!(
        (req.server.as_str(), req.mcp_tool.as_str()),
        ("fake", "echo")
    );
    let always = Decision {
        kind: DecisionKind::Always,
        ..Decision::default()
    };
    h.decide(&id, always);
    wait_idle(&s);
    let server = h.cfg.mcp_server("fake").expect("the server");
    assert!(
        server.allow.iter().any(|t| t == "echo"),
        "{:?}",
        server.allow
    );
    let result = tool_entries(&s).pop().expect("a result");
    assert_eq!(result.tool_name, "mcp__fake__echo");
    assert_eq!(result.content, r#"echo: {"text":"hi"}"#);
    assert_eq!(result.meta["server"], json!("fake"));
    assert_eq!(result.meta["tool"], json!("echo"));

    let first = h.replay.body(0);
    let last = first["tools"]
        .as_array()
        .and_then(|t| t.last())
        .expect("tools");
    assert_eq!(last["function"]["name"], "mcp__fake__echo");
    assert_eq!(last["function"]["description"], "Echoes its arguments.");
    let system = content(&messages(&first)[0]);
    assert!(system.contains("MCP servers: fake."), "{system}");
}

#[test]
fn no_configured_server_changes_nothing() {
    let h = Harness::new(&[]);
    let s = h.session();
    let cancel = CancellationToken::new();
    let cfg = h.cfg.config();
    let sent = |b: &Brief| gojson::to_string(&tools::schemas(&b.offer)).expect("json");
    let before = h.engine.brief_for(&cancel, &s, &cfg);
    with_mcp(&h, &[]);
    let after = h.engine.brief_for(&cancel, &s, &cfg);
    assert_eq!(sent(&before), sent(&after));
    assert!(after.offer.mcp.is_empty());
}

#[test]
fn plan_mode_runs_read_only_servers_only() {
    let mcp = vec![offered("a", "x", true), offered("b", "y", false)];
    let mut offer = tools::Offer {
        mode: WorkMode::Plan,
        mcp: mcp.clone(),
        ..tools::Offer::default()
    };
    assert!(offer.in_mode("mcp__a__x"));
    assert!(!offer.in_mode("mcp__b__y") && !offer.in_mode("mcp__c__z"));
    offer.mode = WorkMode::Execute;
    assert!(offer.in_mode("mcp__b__y"));
    assert!(!tools::in_set(&Toolset::Minimal, &[], "mcp__a__x"));
    let minimal = tools::Offer {
        set: Toolset::Minimal,
        mcp,
        ..tools::Offer::default()
    };
    assert_eq!(tools::schemas(&minimal).len(), 5);
    assert!(reads_only(&offer, "mcp__a__x") && !reads_only(&offer, "mcp__b__y"));
    assert_eq!(offer.mcp_servers(), ["a", "b"]);
}
