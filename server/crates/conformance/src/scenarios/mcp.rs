use super::*;
use crate::mcp::js;
use crate::reply::{Reply, call, text};

/// Writes mcp.json, filling the run's variables into it.
fn write_mcp(r: &mut Run, servers: Value) {
    let file = json!({"mcpServers": servers});
    let file = gojson::to_string_pretty(&file).expect("valid JSON");
    r.file(r.home.join("mcp.json"), r.expand(&file) + "\n");
}

fn stdio() -> Value {
    json!({"type": "stdio", "command": "{self}", "args": ["mcp", "{root}/mcp-stdio.log"],
        "env": {"FAKE_ENV": "yes"}})
}

fn web() -> Value {
    json!({"type": "http", "url": "{model}/mcp", "headers": {"X-Key": "k<1>"}})
}

fn with(mut base: Value, extra: Value) -> Value {
    merge(&mut base, &extra);
    base
}

fn use_tools(r: &mut Run) {
    r.session();
    let tool = |name: &str, args: &str| call(&format!("mcp__fake__{name}"), args);
    r.fake.queue([
        Reply::default().and_calls(vec![tool("echo", r#"{"zeta":"z <&>","alpha":"a"}"#)]),
        Reply::default().and_calls(vec![
            tool("fail", "{}"),
            tool("big", "{}"),
            tool("picture", ""),
        ]),
        Reply::default().and_calls(vec![tool("absent", "{}"), tool("echo", "[1]")]),
        text("Done."),
    ]);
    let n = r.ends();
    r.send("use the server");
    for i in 1..=6 {
        let asked = || r.count("permission", r#""type":"permission""#) >= i;
        if !r.until_or_end("a permission or the end", n, asked) {
            break;
        }
        r.call("POST", "/api/permissions/{perm}", r#"{"decision":"once"}"#);
    }
    r.ended(n);
    r.entries();
    r.call("GET", "/api/mcp", "");
    r.call("GET", "/api/tools", "");
    r.fake.queue([text("Again.")]);
    r.say("once more");
}

/// One server named fake, under a permission mode.
fn using(name: &str, server: fn() -> Value, stream: bool, permissions: &'static str) -> Scenario {
    Scenario::new(name, use_tools)
        .setup(set(json!({"permissions": permissions})))
        .setup(move |r| {
            write_mcp(r, json!({"fake": server()}));
            r.fake.state().mcp_stream = stream;
        })
}

fn settings_api(r: &mut Run) {
    r.call("GET", "/api/mcp", "");
    let probe = js(&with(web(), json!({"name": "fake"})));
    r.call("POST", "/api/mcp/probe", &r.expand(&probe));
    r.call(
        "POST",
        "/api/mcp/probe",
        r#"{"name":"x","type":"stdio","command":""}"#,
    );
    r.call(
        "POST",
        "/api/mcp/probe",
        r#"{"name":"x","type":"carrier-pigeon"}"#,
    );
    let save = js(&json!({"servers": [with(web(), json!({"name": "fake"}))]}));
    r.call("PUT", "/api/mcp", &r.expand(&save));
    r.quiet(500);
    r.call("GET", "/api/mcp", "");
    r.call(
        "PUT",
        "/api/mcp",
        r#"{"servers":[{"name":"a b","type":"http","url":"x"}]}"#,
    );
    r.call(
        "PUT",
        "/api/mcp",
        r#"{"servers":[{"name":"a","type":"stdio"}]}"#,
    );
    r.call("PUT", "/api/mcp", r#"{"servers":[]}"#);
    r.call("GET", "/api/mcp", "");
}

pub fn scenarios() -> Vec<Scenario> {
    let allowlisted = || {
        with(
            stdio(),
            json!({"allow": ["echo"], "disabled_tools": ["picture"]}),
        )
    };
    let disabled = || with(web(), json!({"enabled": false}));
    let plan = Scenario::new("mcp_plan_mode", |r| {
        r.session();
        r.call("PUT", "/api/sessions/{s}/mode", r#"{"mode":"plan"}"#);
        let echo = |server: &str| call(&format!("mcp__{server}__echo"), r#"{"zeta":"1"}"#);
        r.fake.queue([
            Reply::default().and_calls(vec![echo("ro"), echo("rw")]),
            text("Done."),
        ]);
        r.say("plan");
        r.entries();
    })
    .full()
    .setup(|r| {
        write_mcp(
            r,
            json!({"ro": with(web(), json!({"read_only": true})), "rw": web()}),
        )
    })
    .sort_posts();
    let mut failures = Scenario::new("mcp_failures", |r| {
        r.session();
        r.fake.queue([text("No tools.")]);
        r.say("hi");
        r.call("GET", "/api/mcp", "");
    })
    .full()
    .setup(|r| {
        let servers = json!({"gone": {"type": "stdio", "command": "{root}/no-such-program"},
            "quits": {"type": "stdio", "command": "/bin/sh", "args": ["-c", "read line; echo dying >&2; exit 1"]},
            "down": {"type": "http", "url": "http://127.0.0.1:1/mcp"}, "old": web(), "bad__name": web()});
        write_mcp(r, servers);
    })
    .setup(|r| r.fake.state().mcp_version = "1999-01-01".into())
    .sort_posts();
    failures.omit = vec!["status_entry"];
    vec![
        using("mcp_stdio", stdio, false, "full"),
        using("mcp_stdio_ask", stdio, false, "ask"),
        using("mcp_stdio_allowlist", allowlisted, false, "allowlist"),
        using("mcp_http", web, false, "full"),
        using("mcp_http_stream", web, true, "full"),
        using("mcp_disabled", disabled, false, "full"),
        plan,
        failures,
        Scenario::new("mcp_settings_api", settings_api),
    ]
}
