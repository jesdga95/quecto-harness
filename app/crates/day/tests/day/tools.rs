//! Being asked: allow once, always, deny with a reason, by mouse and by key,
//! questions, and full auto.

use client::TranscriptItem as Item;
use serde_json::json;

use crate::model::{call, reply, text};
use crate::stage::Stage;
use crate::world::World;

fn asked(s: &mut Stage) {
    s.until("a card that waits", |s, cx| {
        s.session
            .read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::Permission(p) if p.outcome.is_none()))
    });
    s.rest();
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({"permissions": "ask"}));
    world.serve();
    let mut s = Stage::open(world, "tools");

    s.journey("allow once", |s| {
        s.world.model.title("make a file", "Make a file");
        s.world.model.queue([
            reply().text("I will make it.").call(
                "bash",
                json!({"command": "touch once.txt", "description": "Make once.txt"}),
            ),
            text("It is made."),
        ]);
        s.say("make a file");
        asked(s);
        s.shot("card");
        s.expect_text("Wants to run a command");
        s.expect_text("touch once.txt");
        s.check(
            !s.world.project.join("once.txt").exists(),
            "the command ran before it was allowed",
        );
        s.click("permission.allow:*");
        s.idle();
        s.expect_text("It is made.");
        s.check(
            s.world.project.join("once.txt").exists(),
            "the allowed command did not run",
        );
    });

    s.journey("allow with Enter and deny with Escape", |s| {
        s.world.model.queue([
            call("bash", json!({"command": "touch enter.txt"})),
            call("bash", json!({"command": "touch escape.txt"})),
            text("One of two."),
        ]);
        s.say("two more");
        asked(s);
        s.expect_text("Enter allows once, Escape denies");
        s.key("enter");
        s.until_seen("the second card", |s| {
            s.sees("touch escape.txt") && s.has("permission.allow:*")
        });
        // A key too close to the last one is held back from the next card.
        s.wait(300);
        s.key("escape");
        s.idle();
        s.shot("keys");
        s.expect_text("One of two.");
        s.check(
            s.world.project.join("enter.txt").exists(),
            "Enter did not allow",
        );
        s.check(
            !s.world.project.join("escape.txt").exists(),
            "Escape did not deny",
        );
    });

    s.journey("deny with a reason", |s| {
        s.world.model.queue([
            call("write", json!({"path": "no.txt", "content": "no\n"})),
            text("Then I will not."),
        ]);
        s.say("write one");
        asked(s);
        s.expect_text("Wants to change a file");
        s.shot("write-card");
        s.click("permission.deny:*");
        s.click("permission.reason:*");
        s.write("Not in this folder");
        s.shot("reason");
        s.key("enter");
        s.idle();
        s.check(
            s.world.model.last().contains("Not in this folder"),
            "the reason did not reach the model",
        );
        s.check(
            !s.world.project.join("no.txt").exists(),
            "a denied write was made",
        );
        s.expect_text("Then I will not.");
    });

    s.journey("allow always", |s| {
        s.click("composer.permissions");
        s.shot("modes");
        s.click("popover.item:allowlist");
        s.world.model.queue([
            call("bash", json!({"command": "mkdir -p birds/heron"})),
            call("bash", json!({"command": "mkdir -p birds/swift"})),
            text("Two folders."),
        ]);
        s.say("make folders");
        asked(s);
        s.shot("always");
        s.click("permission.always:*");
        s.idle();
        s.expect_text("Two folders.");
        s.check(
            s.world.project.join("birds/swift").exists(),
            "the second command did not run without asking",
        );
        let held = s.read(|s, cx| s.app.read(cx).allowlist.clone());
        s.check(
            held.iter().any(|p| p.starts_with("mkdir")),
            &format!("the allowlist holds {held:?}"),
        );
        let id = s.session();
        s.reopen();
        let now = s.session();
        s.same(now, id, "the session opened again");
        s.world.model.queue([
            call("bash", json!({"command": "mkdir -p birds/crane"})),
            text("And a third."),
        ]);
        s.ask("one more folder");
        s.check(
            s.world.project.join("birds/crane").exists(),
            "the rule was not kept over a restart",
        );
    });

    s.journey("a question with one answer", |s| {
        s.world.model.queue([
            call("ask_user_question", json!({"questions": [{"question": "Which bird?", "options": [
                {"label": "Heron", "description": "Tall"}, {"label": "Swift", "description": "Fast"}]}]})),
            text("Swift it is."),
        ]);
        s.say("ask me");
        s.until_named("question.card");
        s.rest();
        s.shot("question");
        s.expect_text("Which bird?");
        s.click("question.option:1");
        s.idle();
        s.check(s.world.model.last().contains("Swift"), "the answer did not reach the model");
        s.expect_text("Swift it is.");
        let card = s.has("question.card");
        s.check(!card, "the question stays after its answer");
    });

    s.journey("two questions, several answers and words", |s| {
        s.world.model.queue([
            call("ask_user_question", json!({"questions": [
                {"question": "Which ones?", "multi_select": true, "options": [{"label": "Reeds"}, {"label": "Fish"}, {"label": "Mud"}]},
                {"question": "What else?", "options": [{"label": "Nothing"}, {"label": "Rain"}]}]})),
            text("Noted all of it."),
        ]);
        s.say("ask me twice");
        s.until_named("question.card");
        s.rest();
        s.expect_text("Question 1 of 2");
        s.click("question.option:0");
        s.click("question.option:2");
        s.shot("several");
        s.click("question.send");
        s.until_text("What else?");
        s.rest();
        s.click("question.input");
        s.write("A quiet pond");
        s.key("enter");
        s.idle();
        let last = s.world.model.last();
        s.check(last.contains("Reeds") && last.contains("Mud") && last.contains("A quiet pond"), "the answers did not reach the model");
        s.expect_text("Noted all of it.");
    });

    s.journey("a card outlives a restart of the app", |s| {
        s.click("composer.permissions");
        s.click("popover.item:ask");
        s.world.model.queue([
            call("bash", json!({"command": "touch later.txt"})),
            text("Later it was."),
        ]);
        s.say("one for later");
        asked(s);
        s.reopen();
        asked(s);
        s.shot("card-after-reopen");
        s.click("permission.allow:*");
        s.idle();
        s.check(
            s.world.project.join("later.txt").exists(),
            "the command did not run",
        );
        s.expect_text("Later it was.");
    });

    s.journey("full auto", |s| {
        s.click("composer.permissions");
        s.click("popover.item:full");
        s.shot("full-question");
        s.expect_text("Turn on full auto?");
        s.click("confirm.cancel");
        s.same(
            s.world.config()["permissions"].clone(),
            json!("ask"),
            "the mode after Cancel",
        );
        s.click("composer.permissions");
        s.click("popover.item:full");
        s.click("confirm.confirm");
        s.world.model.queue([
            call("bash", json!({"command": "touch auto.txt"})),
            text("No question asked."),
        ]);
        s.ask("do it all");
        s.check(
            s.world.project.join("auto.txt").exists(),
            "full auto did not run the command",
        );
        s.same(
            s.world.config()["permissions"].clone(),
            json!("full"),
            "the saved mode",
        );
        s.expect_text("No question asked.");
    });
    s
}
