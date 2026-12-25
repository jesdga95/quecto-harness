//! Every settings pane, an MCP server and a routine, and all of it still
//! there after the server and the app start again.

use serde_json::json;

use crate::model::{call, text};
use crate::stage::Stage;
use crate::world::{HELPER, World, write};

/// An MCP server over stdio with one tool.
const MCP: &str = r#"import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    if m["method"] == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "fake", "version": "1"}}
    elif m["method"] == "tools/list":
        r = {"tools": [{"name": "look", "description": "Looks at a pond.", "inputSchema": {"type": "object", "properties": {"pond": {"type": "string"}}}}]}
    elif m["method"] == "tools/call":
        r = {"content": [{"type": "text", "text": "Seen " + m["params"]["arguments"].get("pond", "nothing")}]}
    else:
        r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    write(&world.root.join("mcp.py"), MCP);
    world.serve();
    let mut s = Stage::open(world, "settings");

    s.journey("the general pane", |s| {
        s.click("sidebar.settings");
        s.until_named("settings.detail");
        s.shot("general");
        s.fill("settings.field:shell", "/bin/bash");
        s.fill("settings.timeout", "77");
        s.fill("settings.output", "20000");
        s.click("settings.save");
        s.until_seen("the file", |s| s.world.config()["command_timeout_s"] == 77);
        let config = s.world.config();
        s.same(&config["shell"], json!("/bin/bash"), "the shell");
        s.same(
            &config["output_limit_bytes"],
            json!(20000),
            "the output limit",
        );
    });

    s.journey("memory", |s| {
        s.click("settings.pane:memory");
        s.click("memory.add");
        s.write("Herons are grey");
        s.key("enter");
        s.click("settings.save");
        s.until_seen("the note", |s| {
            s.world.file("home/memory.md").contains("Herons are grey")
        });
        s.shot("memory");
    });

    s.journey("permissions, tools, search and projects", |s| {
        for pane in ["permissions", "tools", "projects", "search"] {
            s.click(&format!("settings.pane:{pane}"));
            s.shot(pane);
        }
        let url = s.world.model.url.clone();
        s.click_text("Off");
        s.shot("providers");
        s.click_text("Exa");
        {
            s.fill("settings.search_url", &url);
            s.fill("settings.search_key", "a-key");
            let before = s.world.model.lines("POST /search");
            s.click("settings.search_test");
            s.wait(500);
            let after = s.world.model.lines("POST /search");
            s.same(after, before + 1, "searches the test made");
            s.shot("search-tested");
            s.click("settings.save");
            s.until_seen("the key", |s| {
                s.world.file("home/config.json").contains("a-key")
            });
            let config = s.world.config();
            s.same(
                &config["search"]["providers"][0]["key"],
                json!("a-key"),
                "the saved key",
            );
            // The dialog knows it is saved once the answer is back.
            s.wait(400);
        }
        s.close();
    });

    s.journey("settings left unsaved are asked about", |s| {
        s.click("sidebar.settings");
        s.fill("settings.timeout", "99");
        s.key("escape");
        s.until_named("confirm.confirm");
        s.shot("unsaved");
        s.click("confirm.cancel");
        s.check(
            s.world.config()["command_timeout_s"] == 77,
            "an unsaved change was written",
        );
        s.key("escape");
        s.click("confirm.confirm");
        s.until_seen("the dialog closes", |s| !s.has("dialog.root"));
        s.check(
            s.world.config()["command_timeout_s"] == 77,
            "a discarded change was written",
        );
    });

    s.journey("an MCP server", |s| {
        s.click("composer.add");
        s.click("popover.item:mcp");
        s.click("mcp.add");
        s.click("mcp.name");
        s.write("pond");
        s.click("mcp.command");
        s.write("python3");
        s.click("mcp.args");
        s.write("-I");
        s.key("enter");
        let script = s.world.root.join("mcp.py").display().to_string();
        s.write(&script);
        let listed = s.has("mcp.filter");
        s.check(!listed, "tools are listed before the server was asked");
        s.click("mcp.test");
        s.until_text("Started fake 1, 1 tool");
        s.until_named("mcp.filter");
        s.shot("mcp-tested");
        s.click("mcp.save");
        s.until_seen("the file", |s| {
            s.world.file("home/mcp.json").contains("pond")
        });
        s.wait(300);
        s.close();
        s.world.model.title("look at the pond", "The pond");
        s.world.model.queue([
            call("mcp__pond__look", json!({"pond": "the small one"})),
            text("It is a small pond."),
        ]);
        s.ask("look at the pond");
        s.check(
            s.world.model.last().contains("Seen the small one"),
            "the tool's answer did not reach the model",
        );
        s.expect_text("It is a small pond.");
        s.check(
            s.world.model.last().contains("Herons are grey"),
            "the memory note did not reach the model",
        );
        s.shot("mcp-used");
    });

    s.journey("agents: add, edit, choose and delete", |s| {
        s.click("composer.agent");
        s.shot("agent-menu");
        s.click("popover.item:manage");
        s.until_named(&format!("agents.row:{HELPER}"));
        s.click(&format!("agents.row:{HELPER}"));
        s.fill("agents.field:name", "Wader");
        s.click("agents.save");
        s.until_seen("the name", |s| {
            s.world.file("home/config.json").contains("Wader")
        });
        let (lists, asked) = (s.world.model.lines("/models"), s.world.model.asked());
        s.click("agents.test");
        s.until_seen("the list is read", |s| {
            s.world.model.lines("/models") > lists
        });
        s.wait(500);
        s.same(s.world.model.asked(), asked, "replies the test asked for");
        s.shot("tested");
        s.click("agents.add");
        s.wait(500);
        s.same(
            s.world.config()["agents"].as_array().map(Vec::len),
            Some(3),
            "agents after adding one",
        );
        let added = s.world.config()["agents"][2]["id"].clone();
        s.click("agents.field:name");
        s.write(" two");
        s.click("agents.save");
        s.until_seen("the new name", |s| {
            s.world.config()["agents"][2]["name"] == "New agent two"
        });
        s.same(&s.world.config()["agents"][2]["id"], &added, "its id");
        s.wait(300);
        s.click("agents.delete");
        s.click("confirm.confirm");
        s.wait(500);
        s.same(
            s.world.config()["agents"].as_array().map(Vec::len),
            Some(2),
            "agents after deleting it",
        );
        let left = s.world.config()["agents"].to_string();
        s.check(
            !left.contains(&added.to_string()),
            "another agent was deleted",
        );
        s.close();
        s.click("composer.agent");
        s.click("popover.item:agent");
        s.click(&format!("popover.item:{HELPER}"));
        s.until_seen("the choice", |s| s.world.config()["agent"] == HELPER);
        // The file is written before the app has the answer.
        s.until_text("Wader");
        s.click("composer.agent");
        s.click("popover.item:effort");
        s.shot("effort");
        s.click("popover.item:high");
        s.world.model.queue([text("With more effort.")]);
        s.ask("think more");
        s.shot("other-agent");
    });

    s.journey("a routine run by hand", |s| {
        s.key("cmd-r");
        s.click("routines.add");
        s.click("routines.name");
        s.write("Morning look");
        s.click("routines.prompt");
        s.write("Look at the morning");
        s.shot("routine");
        s.click("routines.save");
        s.until_seen("the file", |s| {
            s.world.file("home/routines.json").contains("Morning look")
        });
        s.wait(300);
        s.world.model.title("Look at the morning", "Morning");
        s.world
            .model
            .queue([text("A fine morning.").when("Look at the morning")]);
        s.click("routines.run");
        s.until_seen("the run", |s| {
            s.world.file("home/routines.json").contains("\"session\"")
        });
        s.wait(800);
        s.shot("ran");
        s.until_named("routines.run_row:0");
        s.click("routines.run_row:0");
        s.until_text("A fine morning.");
        s.shot("run-opened");
    });

    s.journey("a routine and a server deleted", |s| {
        s.key("cmd-r");
        s.click("routines.add");
        s.click("routines.name");
        s.write("Short lived");
        s.click("routines.prompt");
        s.write("Nothing");
        s.click("routines.save");
        s.until_seen("the file", |s| {
            s.world.file("home/routines.json").contains("Short lived")
        });
        let saved = s.world.file("home/routines.json");
        s.check(
            saved.contains("Nothing") && saved.contains("09:00"),
            &format!("the routine was saved as {saved}"),
        );
        s.wait(300);
        s.click("routines.delete");
        s.until_named("confirm.confirm");
        s.click("confirm.confirm");
        s.until_seen("the file", |s| {
            !s.world.file("home/routines.json").contains("Short lived")
        });
        s.wait(300);
        s.expect_text("Morning look");
        s.close();
        // One left unsaved, then one saved and deleted.
        for save in [false, true] {
            s.click("composer.add");
            s.click("popover.item:mcp");
            s.click("mcp.add");
            s.click("mcp.name");
            s.write("brief");
            s.click("mcp.command");
            s.write("true");
            if !save {
                s.key("escape");
                s.click("confirm.confirm");
                s.until_seen("the dialog closes", |s| !s.has("dialog.root"));
                let kept = s.world.file("home/mcp.json").contains("brief");
                s.check(!kept, "a server left unsaved was written");
                continue;
            }
            s.click("mcp.save");
            s.until_seen("the server", |s| {
                let saved = s.world.file("home/mcp.json");
                saved.contains("\"brief\"") && saved.contains("\"true\"")
            });
            s.wait(300);
            s.click("mcp.delete");
            s.click("confirm.confirm");
            s.until_seen("the server to go", |s| {
                !s.world.file("home/mcp.json").contains("brief")
            });
            let left = s.world.file("home/mcp.json");
            s.check(left.contains("pond"), "the other server went too");
            s.wait(300);
            s.close();
        }
    });

    s.journey("everything after a restart", |s| {
        let before = s.world.config();
        s.quit();
        s.world.signal("TERM");
        s.world.serve();
        s.reopen();
        s.same(s.world.config(), before, "the configuration");
        s.click("sidebar.settings");
        s.until_named("settings.detail");
        s.rest();
        s.shot("general-again");
        s.expect_text("/bin/bash");
        s.click("settings.pane:memory");
        s.until_text("Herons are grey");
        s.close();
        let mcp = s.world.file("home/mcp.json");
        s.check(mcp.contains("pond"), "the MCP server is gone");
        s.click("composer.add");
        s.click("popover.item:mcp");
        s.expect_text("pond");
        s.close();
        s.key("cmd-r");
        s.until_named("routines.add");
        s.expect_text("Morning look");
        s.close();
    });
    s
}
