//! Talking over a running turn, stopping it, and saying things again.

use client::{TranscriptItem as Item, TurnStatus};
use serde_json::json;

use crate::model::{call, reply, text};
use crate::stage::Stage;
use crate::world::World;

fn users(s: &mut Stage) -> Vec<(String, String)> {
    let items = s.items();
    items
        .iter()
        .filter_map(|i| match i {
            Item::User(u) => Some((u.id.clone(), u.text.clone())),
            _ => None,
        })
        .collect()
}

fn steers(s: &mut Stage) -> Vec<(String, String)> {
    s.read(|s, cx| {
        s.session
            .read(cx)
            .steers
            .iter()
            .map(|x| (x.id.clone(), x.text.clone()))
            .collect()
    })
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    world.serve();
    let mut s = Stage::open(world, "queue");

    s.journey("queue, reword and delete", |s| {
        s.world.model.title("start work", "Start work");
        s.world.model.queue([
            reply()
                .text("Working. ")
                .hold("one")
                .call("bash", json!({"command": "echo step"})),
            text("Took it in."),
        ]);
        s.say("start work");
        s.until_text("Working.");
        s.say("first thought");
        s.click("composer.input");
        s.write("second thought");
        s.click("composer.send");
        s.until("two are queued", |s, cx| {
            s.session.read(cx).steers.len() == 2
        });
        s.rest();
        s.shot("queued");
        s.expect_text("first thought");
        let queue = steers(s);
        s.click(&format!("queue.delete:{}", queue[1].0));
        s.until("one is left", |s, cx| s.session.read(cx).steers.len() == 1);
        s.click("composer.input");
        s.write("half typed");
        s.click(&format!("queue.edit:{}", queue[0].0));
        s.expect_no_text("half typed");
        s.write(" made better");
        s.shot("rewording");
        s.key("enter");
        s.until("the new words are queued", |s, cx| {
            s.session
                .read(cx)
                .steers
                .iter()
                .any(|x| x.text == "first thought made better")
        });
        s.rest();
        s.expect_text("half typed");
        s.click("composer.input");
        s.key("cmd-a");
        s.key("backspace");
        s.world.model.open("one");
        s.until_text("Took it in.");
        s.idle();
        s.shot("steered");
        let last = s.world.model.last();
        s.check(
            last.contains("first thought made better"),
            "the steer did not reach the model",
        );
        s.check(
            !last.contains("second thought"),
            "a deleted message reached the model",
        );
        s.click("transcript.fold:**");
        s.expect_text("first thought made better");
        s.shot("steer-row");
    });

    s.journey("a message of two lines", |s| {
        let empty = "Message the agent, @ to quote a file";
        s.click("composer.input");
        s.write("first line");
        s.key("shift-enter");
        s.write("second line");
        s.shot("two-lines");
        s.expect_no_text(empty);
        s.world.model.queue([text("Two lines read.")]);
        let before = s.world.model.asked();
        s.key("enter");
        s.expect_text(empty);
        s.until_seen("the model is asked", |s| s.world.model.asked() > before);
        s.idle();
        s.check(
            s.world.model.last().contains("first line\\nsecond line"),
            "the two lines did not reach the model",
        );
    });

    s.journey("send now", |s| {
        let dropped = s.world.model.dropped();
        s.world
            .model
            .queue([reply().text("Slowly. ").hold("never"), text("Urgent done.")]);
        s.say("take your time");
        s.until_text("Slowly.");
        s.say("this is urgent");
        s.until("it is queued", |s, cx| s.session.read(cx).steers.len() == 1);
        s.click("queue.send_now:*");
        s.until_text("Urgent done.");
        s.idle();
        s.same(s.world.model.dropped(), dropped + 1, "requests cut off");
        s.shot("urgent");
    });

    s.journey("stop", |s| {
        let dropped = s.world.model.dropped();
        s.world
            .model
            .queue([reply().text("Half a rep").hold("never")]);
        s.say("say something long");
        s.until_text("Half a rep");
        s.click("composer.stop");
        s.idle();
        s.until_seen("the request is dropped", |s| {
            s.world.model.dropped() == dropped + 1
        });
        s.shot("stopped");
        s.expect_text("Half a rep");
        s.expect_no_text("Ended without a reply.");
        s.world.model.queue([text("Going on.")]);
        s.ask("go on");
        s.expect_text("Going on.");
    });

    s.journey("stop before the first word, and in a command", |s| {
        s.world.model.queue([reply().hold("never")]);
        s.say("think hard");
        s.until_named("composer.stop");
        s.wait(300);
        s.click("composer.stop");
        s.idle();
        s.world
            .model
            .queue([call("bash", json!({"command": "sleep 20"}))]);
        s.say("run long");
        s.until_text("sleep 20");
        s.click("transcript.fold:**");
        s.until_named("transcript.step_stop:*");
        s.wait(200);
        s.click("composer.stop");
        s.idle();
        s.shot("stopped-command");
        let state = s.status();
        s.same(state, TurnStatus::Idle, "the state after Stop");
    });

    s.journey("send again and edit", |s| {
        s.world.model.queue([text("First try.")]);
        s.ask("say it");
        let before = users(s).len();
        let (id, _) = users(s).last().cloned().expect("a message");
        s.world.model.queue([text("Second try.")]);
        s.click(&format!("transcript.resend:{id}"));
        s.until_text("Second try.");
        s.idle();
        s.expect_no_text("First try.");
        let count = users(s).len();
        s.same(count, before, "messages after sending again");
        let (id, _) = users(s).last().cloned().expect("a message");
        s.click(&format!("transcript.edit:{id}"));
        s.shot("editing");
        s.key("cmd-a");
        s.write("say it properly");
        s.world.model.queue([text("Third try.")]);
        s.key("enter");
        s.until_text("Third try.");
        s.idle();
        s.shot("edited");
        s.expect_text("Edited");
        s.expect_no_text("Second try.");
        let last = users(s).last().map(|u| u.1.clone());
        s.same(last, Some("say it properly"), "the message");
        s.check(
            !s.world.model.last().contains("Second try."),
            "the dropped reply was sent to the model",
        );
    });

    s.journey("a reply that ran tools asks before it goes", |s| {
        s.world.model.queue([
            call("bash", json!({"command": "touch ran.txt"})),
            text("Ran it."),
        ]);
        s.ask("run it");
        let (id, _) = users(s).last().cloned().expect("a message");
        s.click(&format!("transcript.resend:{id}"));
        s.until_named("confirm.confirm");
        s.shot("resend-question");
        s.click("confirm.cancel");
        s.expect_text("Ran it.");
        s.world.model.queue([text("Not run this time.")]);
        s.click(&format!("transcript.resend:{id}"));
        s.click("confirm.confirm");
        s.until_text("Not run this time.");
        s.idle();
    });

    s.journey("a model that refuses, then answers", |s| {
        s.world
            .model
            .queue([reply().status(400, r#"{"error":{"message":"The heron flew off"}}"#)]);
        s.say("try this");
        s.until_text("The heron flew off");
        s.idle();
        s.shot("refused");
        s.world.model.queue([
            reply().status(503, r#"{"error":{"message":"Busy"}}"#),
            text("Answered in the end."),
        ]);
        let (id, _) = users(s).last().cloned().expect("a message");
        s.click(&format!("transcript.resend:{id}"));
        s.until_text("Answered in the end.");
        s.idle();
        s.shot("retried");
    });

    s.journey(
        "a half typed message is kept while visiting another session",
        |s| {
            s.click("composer.input");
            s.write("not sent yet");
            let first = s.session();
            s.key("cmd-n");
            s.shot("new");
            s.click(&format!("sidebar.session:{first}"));
            s.until("the session is back", move |s, cx| {
                s.session.read(cx).id == first && !s.session.read(cx).items.is_empty()
            });
            s.rest();
            s.shot("back");
            s.expect_text("not sent yet");
        },
    );
    s
}
