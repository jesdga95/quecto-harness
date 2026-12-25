//! A scripted MCP server: the JSON-RPC answers for both transports, and the
//! stdio transport, which the runner serves as its own `mcp` command.

use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::time::Duration;

/// A 1x1 PNG.
pub const ONE_PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// A schema whose keys are deliberately out of order.
const SCHEMA: &str = r#"{"type":"object","properties":{"zeta":{"type":"string"},"alpha":{"type":"string","description":"a \u003cb\u003e \u0026 c"}},"required":["zeta"]}"#;

pub fn js(v: &Value) -> String {
    gojson::to_string(v).expect("a value is valid JSON")
}

/// The answer to one message, or None for a notification. `version` replaces
/// the protocol version offered back.
pub fn reply(req: &Value, version: &str) -> Option<String> {
    let method = req["method"].as_str().unwrap_or_default();
    let id = req.get("id").filter(|_| !method.is_empty())?;
    let params = &req["params"];
    let error = |code: i32, message: &str| {
        Some(js(
            &json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        ))
    };
    let text = |t: &str| json!({"type": "text", "text": t});
    let object = json!({"type": "object"});
    let result = match method {
        "initialize" => {
            let version = match version {
                "" => params["protocolVersion"].as_str().unwrap_or_default(),
                v => v,
            };
            json!({"protocolVersion": version, "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "fake", "version": "1"}})
        }
        "ping" => json!({}),
        "tools/list" if params["cursor"].as_str().unwrap_or_default().is_empty() => {
            json!({"tools": [
                {"name": "echo", "description": "Echo the arguments.", "inputSchema": "SCHEMA",
                    "annotations": {"readOnlyHint": true}},
                {"name": "fail", "description": "Always fails.", "inputSchema": object},
            ], "nextCursor": "page2"})
        }
        "tools/list" => json!({"tools": [
            {"name": "big", "description": "long ".repeat(500), "inputSchema": object},
            {"name": "picture", "inputSchema": object},
            {"name": "bad name!", "description": "Unusable name.", "inputSchema": object},
        ]}),
        "tools/call" => match params["name"].as_str().unwrap_or_default() {
            "echo" => json!({"content": [text(&js(&params["arguments"]))]}),
            "fail" => json!({"content": [text("it broke")], "isError": true}),
            "big" => json!({"content": [text(&"0123456789 line\n".repeat(3000))]}),
            "picture" => json!({"content": [text("a picture"),
                {"type": "image", "mimeType": "image/png", "data": ONE_PIXEL},
                {"type": "resource_link", "uri": "file:///x", "name": "x"}],
                "structuredContent": {"k": 1}}),
            _ => return error(-32602, "Unknown tool"),
        },
        _ => return error(-32601, "Method not found"),
    };
    let out = js(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    Some(out.replace("\"SCHEMA\"", SCHEMA))
}

/// The stdio server. It logs each line it reads to the file named.
pub fn stdio(log: &str) -> std::io::Result<()> {
    // The server ends on the end of its input, so that the log says so however
    // soon the signal that follows arrives.
    // SAFETY: ignoring a signal installs no handler.
    unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    let mut log = OpenOptions::new().create(true).append(true).open(log)?;
    let cwd = std::env::current_dir()?;
    let env = std::env::var("FAKE_ENV").unwrap_or_default();
    writeln!(log, "start cwd={} FAKE_ENV={env}", cwd.display())?;
    eprintln!("fake mcp started");
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        writeln!(log, "{line}")?;
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(out) = reply(&req, "") {
            println!("{out}");
        }
    }
    writeln!(log, "stdin closed")?;
    std::thread::sleep(Duration::from_millis(10));
    Ok(())
}
