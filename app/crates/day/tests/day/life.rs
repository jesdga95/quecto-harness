//! Things ending at a bad time: a full context, the server killed in the
//! middle of a reply, and the app closed in the middle of a turn.

use client::{TranscriptItem as Item, TurnStatus};
use serde_json::json;

use crate::model::{call, reply, text};
use crate::stage::Stage;
use crate::world::World;

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    world.serve();
    let mut s = Stage::open(world, "life");

    s.journey("compact by hand", |s| {
        s.world.model.title("long talk", "Long talk");
        let filler = "Herons wade in the shallows and wait. ".repeat(500);
        s.world.model.queue([
            text(&filler).usage(9000, 5000, 0),
            text(&filler).usage(18000, 5000, 9000),
        ]);
        s.ask("long talk");
        s.ask("and more of it");
        s.click("header.section:context");
        s.until_named("context.compact");
        s.shot("context");
        s.until("a context that can be compacted", |s, cx| {
            let session = s.session.read(cx);
            session.usage.compactable == Some(true)
        });
        s.world
            .model
            .queue([text("Summary: herons wade.\n\nThey also wait.").usage(20000, 30, 0)]);
        s.click("context.compact");
        s.until("the compaction", |s, cx| {
            s.session
                .read(cx)
                .items
                .iter()
                .any(|i| matches!(i, Item::Compaction(_)))
        });
        s.idle();
        s.shot("compacted");
        s.world.model.queue([text("Still here.")]);
        s.ask("are you there");
        s.check(
            s.world.model.last().contains("Summary: herons wade."),
            "the summary did not reach the model",
        );
        s.expect_text("Still here.");
    });

    s.journey("compact by itself when the context fills", |s| {
        let filler = "Herons nest high in the trees by water. ".repeat(500);
        s.world.model.queue([
            text(&filler).usage(30500, 1500, 0),
            text("Summary: herons nest.").usage(31000, 30, 0),
            text("On with it."),
        ]);
        s.ask("fill it");
        s.ask("and then");
        s.shot("by-itself");
        s.expect_text("On with it.");
        let cards = s
            .items()
            .iter()
            .filter(|i| matches!(i, Item::Compaction(_)))
            .count();
        s.same(cards, 2, "compactions");
    });

    s.journey("the server is killed while a reply streams", |s| {
        s.click("sidebar.new_session");
        s.world.model.title("doomed", "Doomed");
        s.world.model.queue([reply()
            .text("The first half. ")
            .hold("doomed")
            .text("The rest.")]);
        s.say("a doomed one");
        s.until_text("The first half.");
        s.wait(300);
        s.world.signal("KILL");
        s.until("the loss is noticed", |s, cx| !s.app.read(cx).connected);
        s.rest();
        s.shot("lost");
        s.expect_toast("The harness is not reachable");
        s.world.serve();
        s.until("the connection is back", |s, cx| s.app.read(cx).connected);
        s.until("the turn is over", |s, cx| {
            s.session.read(cx).status == TurnStatus::Idle
        });
        s.wait(500);
        // What came in the last moment before the kill may be gone.
        s.expect_text("The first");
        s.expect_text("the harness stopped while this turn was running");
        s.shot("back");
        s.world.model.queue([text("Picked up again.")]);
        s.ask("carry on");
        s.expect_text("Picked up again.");
    });

    s.journey("a message written while the server is away", |s| {
        s.world.signal("KILL");
        s.until("the loss is noticed", |s, cx| !s.app.read(cx).connected);
        s.say("do not lose this");
        s.wait(800);
        s.shot("not-sent");
        s.expect_no_text("Working on it");
        s.expect_text("do not lose this");
        s.expect_toast("not reachable");
        s.world.serve();
        s.until("the connection is back", |s, cx| s.app.read(cx).connected);
        s.wait(500);
        s.shot("not-sent-back");
        s.expect_text("do not lose this");
        s.world.model.queue([text("It came through.")]);
        let before = s.world.model.asked();
        s.click("composer.input");
        s.key("enter");
        s.until_seen("the model is asked", |s| s.world.model.asked() > before);
        s.idle();
        s.expect_text("It came through.");
        let times = s
            .items()
            .iter()
            .filter(|i| matches!(i, Item::User(u) if u.text == "do not lose this"))
            .count();
        s.same(times, 1, "times the message was sent");
    });

    s.journey("the server is stopped and started", |s| {
        s.world
            .model
            .queue([call("bash", json!({"command": "touch begun; sleep 20"}))]);
        s.say("run something long");
        s.until_seen("the command begins", |s| {
            s.world.project.join("begun").exists()
        });
        s.wait(200);
        s.world.signal("TERM");
        s.until("the loss is noticed", |s, cx| !s.app.read(cx).connected);
        s.expect_toast("The harness is not reachable");
        s.world.serve();
        s.until("the connection is back", |s, cx| s.app.read(cx).connected);
        s.until("the turn is over", |s, cx| {
            s.session.read(cx).status == TurnStatus::Idle
        });
        s.wait(500);
        s.shot("after-stop");
        s.world.model.queue([text("Up again.")]);
        s.ask("and again");
        s.expect_text("Up again.");
    });

    s.journey("the app is closed during a turn and opened again", |s| {
        s.world.model.queue([
            reply()
                .text("Before you left. ")
                .hold("away")
                .call("bash", json!({"command": "echo while away"})),
            reply()
                .text("After you left. ")
                .hold("return")
                .text("And now you are back."),
        ]);
        s.say("keep going without me");
        s.until_text("Before you left.");
        s.quit();
        s.world.model.open("away");
        std::thread::sleep(std::time::Duration::from_millis(700));
        s.reopen();
        s.until_text("After you left.");
        s.shot("reopened");
        let running = s.status() != TurnStatus::Idle;
        s.check(running, "the running turn shows as ended");
        s.world.model.open("return");
        s.until_text("And now you are back.");
        s.idle();
        s.shot("finished");
    });

    s.journey("a turn that failed still says why when opened again", |s| {
        let why = r#"{"error":{"message":"The heron flew off"}}"#;
        s.world.model.queue([reply().status(400, why)]);
        s.ask("where is the heron");
        s.until_text("The heron flew off");
        s.shot("failed");
        s.reopen();
        s.until_text("The heron flew off");
        // The page fades in first.
        s.wait(800);
        s.shot("failed-reopened");
    });

    s.journey("a message half written when the app is closed", |s| {
        s.click("composer.input");
        s.write("Ask it about otters");
        s.wait(1300);
        s.reopen();
        s.until_text("Ask it about otters");
        s.wait(800);
        s.shot("draft-kept");
        s.world.model.queue([text("Otters hold hands.")]);
        s.click("composer.input");
        s.key("enter");
        s.until_text("Otters hold hands.");
        s.idle();
        s.wait(1300);
        s.reopen();
        s.until_text("Otters hold hands.");
        let times = s
            .lines()
            .iter()
            .filter(|(line, ..)| line.contains("Ask it about otters"))
            .count();
        s.same(times, 1, "places the sent message shows");
    });

    s.journey("the app opens while the model server is silent", |s| {
        // Connections are taken and never answered.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", silent.local_addr().expect("an address"));
        let was = s.world.config();
        let mut config = was.clone();
        config["agents"][0]["url"] = json!(address);
        let path = s.world.home.join("config.json");
        s.quit();
        s.world.signal("TERM");
        std::thread::sleep(std::time::Duration::from_millis(500));
        crate::world::write(&path, config.to_string());
        s.world.serve();
        let began = std::time::Instant::now();
        s.reopen();
        s.until("the conversation", |s, cx| {
            !s.session.read(cx).items.is_empty()
        });
        let took = began.elapsed().as_millis();
        s.check(took < 4000, &format!("the app took {took} ms to open"));
        let unheard = s.read(|s, cx| s.app.read(cx).unheard());
        s.check(unheard, "the model server is not being asked");
        s.wait(800);
        s.shot("silent");
        s.until("the model server is given up on", |s, cx| {
            let app = s.app.read(cx);
            !app.asking && !app.agent_ready()
        });
        s.shot("given-up-on");
        s.quit();
        s.world.signal("TERM");
        std::thread::sleep(std::time::Duration::from_millis(500));
        crate::world::write(&path, was.to_string());
        s.world.serve();
        s.reopen();
        s.until("the models", |s, cx| s.app.read(cx).agent_ready());
    });

    s.journey("a fresh start of both", |s| {
        let before: Vec<String> = s.items().iter().map(|i| i.kind().to_owned()).collect();
        s.quit();
        s.world.signal("TERM");
        s.world.serve();
        s.reopen();
        s.until("the conversation is back", |s, cx| {
            !s.session.read(cx).items.is_empty()
        });
        s.idle();
        let after: Vec<String> = s.items().iter().map(|i| i.kind().to_owned()).collect();
        s.same(after, before, "the rows after a restart");
        s.expect_text("And now you are back.");
    });
    s
}
