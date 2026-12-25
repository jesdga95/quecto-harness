//! First launch: the setup form, the first project and message, and the
//! agents dialog.

use serde_json::json;

use crate::model::text;
use crate::stage::Stage;
use crate::world::World;

pub fn play(mut world: World) -> Stage {
    world.serve();
    let mut s = Stage::open(world, "first");

    s.journey("first launch and setup", |s| {
        s.until_named("onboarding.root");
        s.shot("setup");
        s.expect_text("Create your first agent");
        s.fill("agents.field:name", "Heron");
        let url = s.world.model.url.clone();
        s.fill("agents.field:url", &url);
        s.wait(800);
        s.click_text("The model this agent answers with");
        s.write("test");
        s.until_text("test-model");
        s.shot("models");
        s.click_text("test-model");
        s.shot("filled");
        s.click("onboarding.add_agent");
        s.until_seen("setup ends", |s| !s.has("onboarding.root"));
        s.rest();
        s.shot("no-project");
        let config = s.world.config();
        s.same(
            &config["agents"][0]["name"],
            json!("Heron"),
            "the saved name",
        );
        s.same(&config["agents"][0]["url"], json!(url), "the saved address");
    });

    s.journey("first project and message", |s| {
        let project = s.world.project.clone();
        s.world.pick(&[&project]);
        s.click("sidebar.add_project");
        s.until("the project is added", |s, cx| {
            s.app.read(cx).projects.len() == 1
        });
        s.rest();
        s.shot("project");
        s.world.model.title("hello", "Saying hello");
        s.world.model.queue([text("Hello. I am **ready**.")]);
        s.ask("hello there");
        s.expect_text("Hello. I am ready.");
        s.until_text("Saying hello");
        s.shot("replied");
    });

    s.journey("a message to an agent with no model", |s| {
        s.click("composer.agent");
        s.click("popover.item:manage");
        s.until_named("agents.save");
        s.scroll("agents.body", -260.0);
        s.click_text("test-model");
        s.key("cmd-a");
        s.key("backspace");
        s.shot("no-model");
        s.click("agents.save");
        s.until_seen("the change", |s| {
            s.world.config()["agents"][0]["model"] == ""
        });
        s.close();
        s.key("cmd-n");
        s.say("do not lose this");
        s.wait(500);
        s.shot("refused");
        s.expect_toast("has no model");
        s.expect_no_text("Working on it");
        let kept = s.sees("do not lose this") && s.items().is_empty();
        s.check(kept, "the refused message is not back in the composer");
    });
    s
}
