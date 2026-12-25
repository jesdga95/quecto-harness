//! MCP servers as a user meets them, against the strict mock in `tools/mock-mcp`:
//! one over HTTP with a key and one over stdio, then what the mock made of it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use client::TranscriptItem as Item;
use gpui::{MouseButton, point, px};
use serde_json::{Value, json};

use crate::model::{call, text};
use crate::stage::Stage;
use crate::world::World;

const KEY: &str = "k-day";

/// The HTTP mock, ended with the part.
struct Mock {
    child: Child,
    url: String,
}

impl Mock {
    fn start(script: &Path, log: &Path) -> Mock {
        let mut child = Command::new("python3")
            .arg("-I")
            .arg(script)
            .args(["http", "--stream", "--token", KEY, "--log"])
            .arg(log)
            .stdout(Stdio::piped())
            .spawn()
            .expect("the mock starts");
        let mut url = String::new();
        BufReader::new(child.stdout.take().expect("piped"))
            .read_line(&mut url)
            .expect("its address");
        Mock {
            child,
            url: url.trim().to_owned(),
        }
    }

    /// Drops its sessions, as a server that restarted would.
    fn forget(&self) {
        let host = self.url.trim_start_matches("http://");
        let host = host.split('/').next().unwrap_or_default();
        let mut stream = TcpStream::connect(host).expect("the mock listens");
        write!(
            stream,
            "POST /control/forget HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .expect("asked");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("answered");
        assert!(answer.contains(" 204 "), "{answer}");
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn lines(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn of_kind(log: &Path, kind: &str) -> Vec<Value> {
    lines(log)
        .into_iter()
        .filter(|l| l["kind"] == kind)
        .collect()
}

/// How often the mock was asked to run a tool.
fn ran(log: &Path, tool: &str) -> usize {
    of_kind(log, "got")
        .iter()
        .filter(|l| l["method"] == "tools/call" && l["params"]["name"] == tool)
        .count()
}

fn waits(s: &mut Stage) {
    s.until("a card that waits", |s, cx| {
        let items = &s.session.read(cx).items;
        items
            .iter()
            .any(|i| matches!(i, Item::Permission(p) if p.outcome.is_none()))
    });
    s.rest();
}

/// Has the model call one tool, allows it on its card and waits for the reply.
fn use_tool(s: &mut Stage, name: &str, args: Value, reply: &str) {
    s.world.model.queue([call(name, args), text(reply)]);
    s.say(&format!("use {name}"));
    waits(s);
    s.click("permission.allow:*");
    s.idle();
    s.expect_text(reply);
}

/// The output of the newest tool call.
fn output(s: &mut Stage) -> String {
    let items = s.items();
    let last = items.iter().rev().find_map(Item::as_tool);
    last.map(|t| t.output.clone()).unwrap_or_default()
}

/// The names of the tools the model was last offered.
fn offered(s: &mut Stage) -> Vec<String> {
    let sent: Value = serde_json::from_str(&s.world.model.last()).unwrap_or_default();
    let tools = sent["tools"].as_array().cloned().unwrap_or_default();
    tools
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
        .collect()
}

/// Opens the newest run of steps and the row of its tool call.
fn open_step(s: &mut Stage) {
    s.click("transcript.fold:**");
    let items = s.items();
    let id = items
        .iter()
        .rev()
        .find_map(Item::as_tool)
        .map(|t| t.id.clone());
    s.click(&format!("transcript.step:{}", id.expect("a tool call")));
    s.wait(800);
}

fn open_servers(s: &mut Stage) {
    s.click("sidebar.settings");
    s.click("settings.pane:tools");
    s.click_text("Manage servers");
    s.until_named("mcp.add");
}

/// Leaves the servers dialog and the settings it was reached from.
fn leave(s: &mut Stage) {
    for _ in 0..2 {
        if s.has("dialog.root") {
            s.close();
        }
    }
    s.until_seen("the dialogs close", |s| !s.has("dialog.root"));
}

pub fn play(mut world: World) -> Stage {
    let script = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tools/mock-mcp"
    ));
    let log = world.root.join("mock-http.log");
    let local = world.root.join("mock-stdio.log");
    let mock = Mock::start(&script, &log);
    world.configure(json!({"permissions": "ask"}));
    world.serve();
    let mut s = Stage::open(world, "mcp");

    s.journey("an HTTP server with a wrong key, then the right one", |s| {
        open_servers(s);
        s.click("mcp.add");
        s.click("mcp.name");
        s.write("notebook");
        s.click_text("Stdio");
        s.click_text("HTTP");
        s.fill("mcp.url", &mock.url);
        s.click("mcp.headers");
        s.write("Authorization: Bearer wrong");
        s.click("mcp.test");
        s.until_seen("the test ends", |s| {
            !of_kind(&log, "refused").is_empty() && !s.sees("Testing")
        });
        s.wait(400);
        s.shot("wrong-key");
        s.expect_no_text("Started mock-notebook");
        s.expect_text("401");
        let listed = s.has("mcp.filter");
        s.check(!listed, "tools are listed after a refusal");
        s.fill("mcp.headers", &format!("Authorization: Bearer {KEY}"));
        s.click("mcp.test");
        s.until_text("Started mock-notebook 1.0, 11 tools.");
        s.until_named("mcp.filter");
        s.shot("tested");
        s.click("mcp.filter");
        s.shot("tools-head");
        s.expect_text("11 of 11 offered");
        s.scroll("mcp.body", -900.0);
        s.shot("tools");
        s.expect_text("crash");
        s.click("mcp.save");
        s.until_seen("the file", |s| {
            s.world.file("home/mcp.json").contains("notebook")
        });
        s.wait(400);
        s.shot("saved");
        leave(s);
    });

    s.journey("a call allowed on its card", |s| {
        s.world
            .model
            .title("use mcp__notebook__add_note", "Notebook");
        s.world.model.queue([
            call("mcp__notebook__add_note", json!({"text": "herons at dusk"})),
            text("Noted."),
        ]);
        s.say("use mcp__notebook__add_note");
        waits(s);
        s.shot("card");
        s.expect_text("add_note");
        s.expect_text("herons at dusk");
        s.same(ran(&log, "add_note"), 0, "calls made before it was allowed");
        s.click("permission.allow:*");
        s.idle();
        s.same(ran(&log, "add_note"), 1, "calls made once allowed");
        s.check(
            s.world.model.last().contains("Saved as note 1."),
            "the tool's answer did not reach the model",
        );
        s.expect_text("Noted.");
    });

    s.journey("a result with a picture", |s| {
        use_tool(s, "mcp__notebook__draw", json!({}), "Drawn.");
        open_step(s);
        s.shot("picture");
        s.expect_text("Here is the picture.");
    });

    s.journey("a tool that fails", |s| {
        use_tool(s, "mcp__notebook__fail", json!({}), "It failed.");
        s.check(
            s.world.model.last().contains("The notebook is on fire."),
            "the error did not reach the model",
        );
        open_step(s);
        s.shot("failed");
        s.expect_text("Failed");
        s.expect_text("The notebook is on fire.");
    });

    s.journey("a call stopped while it waits", |s| {
        use_tool(
            s,
            "mcp__notebook__wait",
            json!({"seconds": 2}),
            "It waited.",
        );
        let waited = output(s).contains("Waited 2 seconds.");
        s.check(waited, "the wait did not end by itself");
        s.world
            .model
            .queue([call("mcp__notebook__wait", json!({"seconds": 60}))]);
        s.say("wait a minute");
        waits(s);
        s.click("permission.allow:*");
        s.until_seen("the call to arrive", |_| ran(&log, "wait") == 2);
        s.wait(600);
        s.shot("waiting");
        let asked = s.world.model.asked();
        s.click("composer.stop");
        s.idle();
        s.shot("stopped");
        s.until_seen("the server is told", |_| {
            !of_kind(&log, "cancelled").is_empty()
        });
        s.same(s.world.model.asked(), asked, "replies after the stop");
        s.world.model.queue([text("Carrying on.")]);
        s.ask("carry on");
        s.expect_text("Carrying on.");
    });

    s.journey("a tool switched off", |s| {
        open_servers(s);
        s.until_named("mcp.filter");
        s.scroll("mcp.body", -900.0);
        s.fill("mcp.filter", "add_numbers");
        s.wait(200);
        // The switch ends the row, under the card's right edge.
        let (_, edge) = s.find("mcp.headers").expect("the headers field");
        let (row, _) = s.line_of("add_numbers");
        s.press_at(
            point(edge.right() - px(16.0), row.y + px(8.0)),
            MouseButton::Left,
        );
        s.shot("switched-off");
        s.expect_text("10 of 11 offered");
        s.click("mcp.save");
        s.until_seen("the file", |s| {
            s.world.file("home/mcp.json").contains("add_numbers")
        });
        s.wait(400);
        leave(s);
        s.world.model.queue([text("Without it.")]);
        s.ask("what can you use");
        let sent = offered(s);
        s.check(
            sent.iter().any(|t| t == "mcp__notebook__add_note"),
            "the other tools are not offered",
        );
        s.check(
            !sent.iter().any(|t| t == "mcp__notebook__add_numbers"),
            "the tool switched off is still offered",
        );
    });

    s.journey("a call after the server forgot its session", |s| {
        mock.forget();
        use_tool(s, "mcp__notebook__list_notes", json!({}), "Listed.");
        let said = output(s);
        s.shot("forgot");
        // The Go server keeps the dead session, a known defect of it.
        if s.world.go() {
            s.check(!said.contains("herons at dusk"), "Go found a new session");
        } else {
            s.check(
                said.contains("herons at dusk"),
                &format!("no new session was made: {said:?}"),
            );
        }
        s.check(
            !of_kind(&log, "expired").is_empty(),
            "no session was forgotten",
        );
    });

    s.journey("a stdio server with a variable, and its removal", |s| {
        open_servers(s);
        s.click("mcp.add");
        s.click("mcp.name");
        s.write("local");
        s.click("mcp.command");
        s.write("python3");
        s.click("mcp.args");
        let args = [
            "-I",
            &script.display().to_string(),
            "stdio",
            "--log",
            &local.display().to_string(),
        ]
        .map(str::to_owned);
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                s.key("enter");
            }
            s.write(arg);
        }
        s.click("mcp.env");
        s.write("MOCK_NAME=heron");
        s.click("mcp.test");
        s.until_text("Started mock-notebook 1.0, 11 tools.");
        s.shot("stdio-tested");
        s.click("mcp.save");
        s.until_seen("the file", |s| {
            s.world.file("home/mcp.json").contains("MOCK_NAME")
        });
        s.wait(400);
        leave(s);
        use_tool(s, "mcp__local__where", json!({}), "Found.");
        let said = output(s);
        s.check(said.ends_with(" heron"), &format!("where said {said:?}"));
        open_servers(s);
        s.click("mcp.row:local");
        s.wait(300);
        s.shot("stdio-saved");
        s.click("mcp.delete");
        s.click("confirm.confirm");
        s.until_seen("the server to go", |s| {
            !s.world.file("home/mcp.json").contains("\"local\"")
        });
        s.check(
            s.world.file("home/mcp.json").contains("notebook"),
            "the other server went too",
        );
        s.wait(400);
        s.shot("stdio-removed");
        leave(s);
        s.world.model.queue([text("It is gone.")]);
        s.ask("and now");
        let sent = offered(s);
        s.check(
            !sent.is_empty() && !sent.iter().any(|t| t.starts_with("mcp__local__")),
            "the removed server's tools are still offered",
        );
        let pids: Vec<u64> = of_kind(&local, "start")
            .iter()
            .filter_map(|l| l["pid"].as_u64())
            .collect();
        s.until_seen("its processes end", |_| {
            pids.iter().all(|pid| {
                !Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            })
        });
    });

    s.journey("the mock saw no rule broken", |s| {
        for file in [&log, &local] {
            let broken = of_kind(file, "breach");
            s.check(!lines(file).is_empty(), "the mock wrote no log");
            s.check(broken.is_empty(), &format!("{broken:?}"));
        }
    });
    s
}
