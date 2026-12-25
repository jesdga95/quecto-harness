//! One conversation that moves between agents of every protocol, and the
//! answer Basalt can be asked for early.

use serde_json::{Value, json};

use crate::model::{reply, text};
use crate::stage::Stage;
use crate::world::World;

const ANSWERS: &[(&str, &str, &str)] = &[
    ("chat", "/chat/v1/chat/completions", "Chat"),
    ("responses", "/responses/v1/responses", "Responses"),
    ("anthropic", "/anthropic/v1/messages", "Anthropic"),
    ("llamacpp", "/llamacpp/v1/chat/completions", "Llama"),
    ("basalt", "/basalt/v1/chat/completions", "Basalt"),
];

fn id(protocol: &str) -> String {
    format!("agt_{protocol:a<16}")
}

fn agents(world: &World) -> Value {
    ANSWERS
        .iter()
        .map(|(protocol, _, name)| {
            json!({"id": id(protocol), "name": name, "enabled": true,
                "url": format!("{}/{protocol}", world.model.url), "key": "sk-day",
                "protocol": protocol, "model": "test-model", "concurrency": 4, "calls": []})
        })
        .collect()
}

fn choose(s: &mut Stage, protocol: &str) {
    let id = id(protocol);
    s.click("composer.agent");
    s.click("popover.item:agent");
    s.click(&format!("popover.item:{id}"));
    s.until_seen("the choice", |s| s.world.config()["agent"] == id.as_str());
    s.rest();
}

pub fn play(mut world: World) -> Stage {
    let agents = agents(&world);
    world.configure(json!({"agents": agents, "agent": id("basalt"), "permissions": "ask"}));
    world.serve();
    let mut s = Stage::open(world, "protocols");
    let mut said: Vec<String> = Vec::new();

    for (protocol, path, name) in ANSWERS {
        s.journey(&format!("a turn, a stop and an error over {protocol}"), |s| {
            choose(s, protocol);
            s.expect_text(name);
            let file = format!("{protocol}.txt");
            s.world.model.queue([
                reply()
                    .think(&format!("Weighing {protocol}. "))
                    .think("Then a file.")
                    .text(&format!("Making it over {protocol}."))
                    .call("bash", json!({"command": format!("echo made > {file}; echo ran-{protocol}"),
                        "description": "Make a file"}))
                    .usage(2000, 50, 900),
                reply()
                    .think("It worked.")
                    .text(&format!("Done over **{protocol}**."))
                    .usage(2100, 20, 2000),
            ]);
            let first = format!("work over {protocol}");
            s.say(&first);
            s.until_named("permission.allow:*");
            s.rest();
            s.shot(&format!("{protocol}-asks"));
            let early = s.world.project.join(&file).exists();
            s.check(!early, "the command ran before it was allowed");
            s.click("permission.allow:*");
            s.idle();
            s.shot(&format!("{protocol}-done"));
            s.expect_text(&format!("Done over {protocol}."));
            let made = s.world.project.join(&file).exists();
            s.check(made, "the allowed command did not run");
            let (at, last) = (s.world.model.path(), s.world.model.last());
            s.same(at, *path, "where the request went");
            s.check(
                last.contains(&format!("ran-{protocol}\\n")),
                "the tool's output did not reach the model",
            );
            for earlier in said.iter() {
                s.check(last.contains(earlier), &format!("{earlier:?} was not sent along"));
            }
            s.click("transcript.fold:**");
            s.expect_text("Making it over");
            s.shot(&format!("{protocol}-steps"));
            s.click("transcript.fold:**");

            let dropped = s.world.model.dropped();
            s.world
                .model
                .queue([reply().think("Hm. ").text("Half of it").hold("never")]);
            s.say(&format!("go on over {protocol}"));
            s.until_text("Half of it");
            s.click("composer.stop");
            s.idle();
            s.same(s.world.model.dropped(), dropped + 1, "requests cut off");

            let refusal = format!("The {protocol} heron flew off");
            let body = json!({"type": "error", "error": {"type": "invalid_request_error", "message": refusal}});
            s.world.model.queue([reply().status(400, &body.to_string())]);
            s.say("and fail");
            s.until_text(&refusal);
            s.idle();
            s.shot(&format!("{protocol}-error"));
            s.world.model.queue([text(&format!("Fine again over {protocol}."))]);
            s.ask("carry on");
            s.expect_text(&format!("Fine again over {protocol}."));
            said.push(first);
        });
    }

    s.journey("two tools at once, over each protocol", |s| {
        for (protocol, ..) in ANSWERS {
            choose(s, protocol);
            s.world.model.queue([
                reply()
                    .call("read", json!({"path": "chat.txt"}))
                    .call("grep", json!({"text": "made"})),
                text(&format!("Both read over {protocol}.")),
            ]);
            s.ask("read two ways");
            s.expect_text(&format!("Both read over {protocol}."));
        }
    });

    s.journey("answer now", |s| {
        choose(s, "basalt");
        s.world.model.queue([reply()
            .think("A long thought. ")
            .hold("answer now")
            .text("The short answer.")]);
        s.say("think it over");
        s.until_named("composer.answer_now");
        s.rest();
        s.shot("answer-now");
        s.click("composer.answer_now");
        s.until_text("The short answer.");
        s.idle();
        s.shot("answered");
        let left = s.has("composer.answer_now");
        s.check(!left, "Answer now is still offered");
        // No other protocol offers it.
        choose(s, "llamacpp");
        s.world.model.queue([reply()
            .think("Another thought. ")
            .hold("on")
            .text("Slowly.")]);
        s.say("think again");
        s.until_named("composer.stop");
        s.wait(600);
        let offered = s.has("composer.answer_now");
        s.check(!offered, "llama.cpp offers Answer now");
        s.world.model.open("on");
        s.until_text("Slowly.");
        s.idle();
    });
    s
}
