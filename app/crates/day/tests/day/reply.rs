//! Reading a long answer: thinking, steps, code, tables, folds, copying, and
//! the same page dark, zoomed and narrow.

use serde_json::json;

use crate::model::{call, reply, text};
use crate::stage::Stage;
use crate::world::{World, write};

const LONG: &str = "## Herons\n\nA heron **waits** and then `strikes`. See [the page](https://example.test/heron).\n\n\
| Bird | Legs | Wades |\n|---|---:|:---:|\n| Heron | 2 | yes |\n| Swift | 2 | no |\n\n\
1. Find water\n2. Stand still\n   - on one leg\n   - or on two\n3. Strike\n\n\
```rust\nfn strike(fish: &Fish) -> bool {\n    // Fast\n    fish.depth < 0.3 && fish.near()\n}\n```\n\n\
> Patience is a tool.\n\n- [x] Watched\n- [ ] Counted\n\nThe work is in `notes.md`.\n\nThe last line.";

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    write(&world.project.join("notes.md"), "# Notes\n\nHerons wade.\n");
    write(&world.project.join("src/lib.rs"), "pub fn wade() {}\n");
    world.serve();
    let mut s = Stage::open(world, "reply");

    s.journey("a long reply with thinking and steps", |s| {
        s.world.model.title("about herons", "About herons");
        s.world.model.queue([
            reply()
                .think("The notes may say something about herons. I will read them first.")
                .text("I will look at the notes.")
                .call("read", json!({"path": "notes.md"}))
                .call("grep", json!({"text": "wade"})),
            reply().call("bash", json!({"command": "echo counted; echo oops >&2; exit 3", "description": "Count the herons"})),
            reply().call("todo_write", json!({"todos": [
                {"content": "Read the notes", "status": "completed"},
                {"content": "Write it up", "status": "in_progress"}]})),
            reply().think("Now the answer.").slow(LONG, 1500).usage(9000, 900, 4000),
        ]);
        s.say("Tell me about herons");
        s.until_text("A heron waits");
        s.shot("streaming");
        s.idle();
        s.shot("done");
        for part in ["fn strike", "Swift", "Stand still", "Patience is a tool", "The last line."] {
            s.expect_text(part);
        }
        s.expect_no_text("**waits**");
        s.expect_no_text("```");
        s.expect_text("Write it up");
        s.check(s.world.model.heard("Herons wade."), "the file's text reached the model");
    });

    s.journey("folds and steps", |s| {
        s.scroll("transcript.scroller", 3000.0);
        s.expect_text("Herons");
        s.click("transcript.fold:*");
        s.rest();
        s.click_text("Show all");
        s.shot("unfolded");
        s.expect_text("I will look at the notes.");
        let bash = s
            .items()
            .iter()
            .filter_map(|i| i.as_tool())
            .find(|t| t.name == "bash")
            .map(|t| t.id.clone())
            .expect("the command's row");
        s.click(&format!("transcript.step:{bash}"));
        s.shot("command");
        s.expect_text("counted");
        s.expect_text("oops");
        s.click("transcript.fold:*");
        s.rest();
        s.expect_no_text("counted");
        s.scroll("transcript.scroller", -9000.0);
    });

    s.journey("copy a message and a reply", |s| {
        let reply = s
            .items()
            .iter()
            .rev()
            .find(|i| i.kind() == "assistant")
            .map(|i| i.id().to_owned())
            .expect("a reply");
        s.click(&format!("transcript.copy:{reply}"));
        let copied = s.clipboard();
        s.check(
            copied.contains("| Heron | 2 | yes |") && copied.contains("The last line."),
            &format!("the reply was copied as {copied:?}"),
        );
    });

    s.journey(
        "scroll up while a reply streams, then back to the end",
        |s| {
            let long: String = (0..60)
                .map(|i| format!("Line {i} of the long one.\n\n"))
                .collect();
            s.world.model.queue([reply()
                .text("Starting.\n\n")
                .hold("scroll")
                .slow(&long, 1500)]);
            s.say("a very long one");
            s.until_text("Starting.");
            s.scroll("transcript.scroller", 900.0);
            s.world.model.open("scroll");
            s.wait(600);
            s.shot("held-place");
            s.expect_no_text("Line 20 of");
            s.click("transcript.to_end");
            s.idle();
            s.until_text("Line 59 of the long one.");
            s.shot("at-end");
            s.expect_text("Line 59 of the long one.");
        },
    );

    s.journey("quote a line and ask about it", |s| {
        let (from, to) = s.line_of("Line 58 of the long one.");
        s.drag(from, to);
        s.key("cmd-c");
        let copied = s.clipboard();
        s.same(
            copied.trim(),
            "Line 58 of the long one.",
            "the copied selection",
        );
        s.click("quote.reply");
        s.write("why this one");
        s.shot("quote");
        s.click("quote.add");
        s.shot("quoted");
        s.world.model.queue([text("Because it is near the end.")]);
        s.ask("say why");
        let last = s.world.model.last();
        // The request may spell the brackets as escapes.
        let quoted = last
            .replace("\\u003c", "<")
            .replace("\\u003e", ">")
            .contains("Line 58 of the long one.</quote>");
        s.check(quoted, "the quote did not reach the model");
        s.check(
            last.contains("why this one"),
            "the note did not reach the model",
        );
        s.until_text("Because it is near the end.");
        s.scroll("transcript.scroller", -9000.0);
    });

    s.journey("dark, zoomed and narrow", |s| {
        for (name, dark) in [("Light", false), ("Dark", true)] {
            s.click("header.theme");
            s.shot("theme-menu");
            s.click_text(name);
            s.shot(name);
            let now = s.window(|_, cx| theme::ActiveTheme::theme(cx).is_dark());
            s.same(now, dark, &format!("whether {name} is dark"));
        }
        s.click("sidebar.settings");
        s.shot("dark-settings");
        s.close();
        for _ in 0..3 {
            s.key("cmd-=");
        }
        s.shot("zoomed");
        s.expect_text("Line 59 of the long one.");
        s.key("cmd-0");
        s.resize(620.0, 700.0);
        s.shot("narrow");
        s.expect_text("Line 59 of the long one.");
        let list = s.has("sidebar.list");
        s.check(!list, "the sidebar is still on a narrow page");
        s.click("sidebar.open");
        s.shot("drawer");
        s.until_named("sidebar.list");
        s.click("sidebar.new_session");
        s.until_seen("the drawer closes", |s| !s.has("sidebar.list"));
        s.click("sidebar.open");
        s.click("sidebar.session:*");
        s.until_seen("the drawer closes", |s| !s.has("sidebar.list"));
        s.idle();
        s.shot("narrow-after");
        s.click("header.section:files");
        s.shot("narrow-files");
        s.click("header.section:files");
        s.key("cmd-r");
        s.shot("narrow-routines");
        s.key("escape");
        s.resize(1280.0, 860.0);
        s.until_named("sidebar.list");
        s.shot("wide-again");
    });

    s.journey("the look is kept", |s| {
        s.key("cmd--");
        let zoom = s.window(|_, cx| theme::ActiveTheme::theme(cx).zoom());
        let theme = s.read(|s, cx| s.prefs.read(cx).theme);
        s.reopen();
        let after = s.window(|_, cx| theme::ActiveTheme::theme(cx).zoom());
        let theme_after = s.read(|s, cx| s.prefs.read(cx).theme);
        s.same(after, zoom, "the zoom after a restart");
        s.same(theme_after, theme, "the theme after a restart");
        s.until_text("Line 59 of the long one.");
        s.shot("reopened");
        s.key("cmd-0");
    });

    s.journey("a reply in many pieces of markup", |s| {
        s.world.model.queue([call("bash", json!({"command": "printf 'a\\033[31mred\\033[0m\\n'"})), text("Math $x^2$ and a very_long_identifier_that_does_not_wrap_anywhere_at_all_in_this_window_because_it_is_so_long_and_goes_on_and_on_and_on_and_on_and_on_and_on_end.\n\n<b>Raw</b> &amp; text 🪿 漢字.\n\n```\nunclosed code\n")]);
        s.ask("odd markup");
        s.shot("odd");
        s.expect_text("漢字");
        s.expect_text("unclosed code");
    });
    s
}
