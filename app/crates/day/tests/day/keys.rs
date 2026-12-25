//! The window's shortcuts after every way a dialog comes and goes. A shortcut
//! that stops answering looks like an app that has hung.

use serde_json::json;

use crate::model::text;
use crate::stage::Stage;
use crate::world::World;

const WAYS: &[(&str, &[&str])] = &[
    ("Settings", &["sidebar.settings"]),
    ("Routines", &["sidebar.routines"]),
    (
        "MCP servers from the add menu",
        &["composer.add", "popover.item:mcp"],
    ),
    (
        "Agents from the chip",
        &["composer.agent", "popover.item:manage"],
    ),
];

/// Each shortcut that has to answer wherever the caret is.
fn answers(s: &mut Stage, after: &str) {
    s.key("cmd-r");
    let opened = s.has("routines.add");
    s.check(opened, &format!("Cmd+R does nothing after {after}"));
    if opened {
        s.key("escape");
    }
    s.key("cmd-k");
    let opened = s.has("sidebar.search_field");
    s.check(opened, &format!("Cmd+K does nothing after {after}"));
    if opened {
        s.key("escape");
    }
    if s.has("sidebar.search_field") {
        s.click("sidebar.search_close");
    }
}

fn round(s: &mut Stage) {
    for (name, path) in WAYS {
        for by in ["the cross", "Escape"] {
            for step in *path {
                s.click(step);
            }
            s.until_named("dialog.root");
            if by == "Escape" {
                s.key("escape");
                s.until_seen("the dialog closes", |s| !s.has("dialog.root"));
            } else {
                s.close();
            }
            answers(s, &format!("{name} was closed with {by}"));
        }
    }
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    world.serve();
    let mut s = Stage::open(world, "keys");

    s.journey("shortcuts on the empty screen", |s| {
        answers(s, "the app opened");
        round(s);
    });

    s.journey("shortcuts in a session", |s| {
        s.world.model.title("hello", "Hello");
        s.world.model.queue([text("Hello.")]);
        s.ask("hello");
        round(s);
        s.key("cmd-n");
        s.until("the empty screen", |s, cx| s.session.read(cx).id.is_empty());
        s.write("typed at once");
        s.expect_text("typed at once");
        s.key("cmd-a");
        s.key("backspace");
    });

    s.journey("shortcuts after a menu and a card", |s| {
        s.click("sidebar.session:*");
        s.until("the session", |s, cx| !s.session.read(cx).items.is_empty());
        s.click("composer.permissions");
        s.key("escape");
        answers(s, "a menu was closed with Escape");
        s.click("header.section:git");
        s.click("header.section:git");
        answers(s, "a panel was closed");
        s.hover("sidebar.session:*");
        s.click("sidebar.session_menu:*");
        s.key("escape");
        answers(s, "a session's menu was closed");
        s.hover("sidebar.session:*");
        s.click("sidebar.session_menu:*");
        s.click_text("Delete");
        s.click("confirm.cancel");
        answers(s, "a question was cancelled");
    });
    s
}
