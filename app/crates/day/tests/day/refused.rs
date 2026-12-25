//! Messages that do not get through. Each has to be in one place afterwards:
//! in its session, or back in the composer.

use std::path::PathBuf;

use client::TurnStatus;
use client::protocol as _;
use futures::executor::block_on;
use serde_json::{Value, json};

use crate::model::{reply, text};
use crate::relay::{Relay, Stop};
use crate::stage::Stage;
use crate::world::{World, write};

/// The words in the composer's field.
fn field(s: &mut Stage) -> String {
    let (_, area) = s.find("composer.input").expect("the composer");
    let lines = s.lines();
    let words: Vec<String> = lines
        .into_iter()
        .filter(|(_, at, _)| area.contains(at))
        .map(|l| l.0)
        .collect();
    let words = words.join("\n");
    if words.contains("@ to quote a file") {
        String::new()
    } else {
        words.trim().to_owned()
    }
}

/// How often the server's sessions hold the message, queued ones included.
fn kept(s: &mut Stage, message: &str) -> usize {
    let client = s.world.client();
    let project = s.read(|s, cx| s.app.read(cx).project_path.clone());
    let sessions = block_on(client.list_sessions(&project)).expect("the sessions");
    sessions
        .iter()
        .map(|x| {
            let t = block_on(client.get_session(&x.id)).expect("a session");
            let said = t.items.iter().filter(|i| {
                let i = serde_json::to_value(i).unwrap_or_default();
                i["kind"] != "assistant" && i["text"].as_str() == Some(message)
            });
            said.count() + t.steers.iter().filter(|q| q.text == message).count()
        })
        .sum()
}

fn only_in_composer(s: &mut Stage, message: &str) {
    let here = field(s);
    s.same(here.matches(message).count(), 1, "times in the composer");
    let there = kept(s, message);
    s.same(there, 0, "times in the sessions");
}

fn only_in_session(s: &mut Stage, message: &str) {
    let here = field(s);
    s.check(
        !here.contains(message),
        &format!("the composer still holds {here:?}"),
    );
    let there = kept(s, message);
    s.same(there, 1, "times in the sessions");
}

fn relay(s: &Stage) -> Relay {
    s.world.relay.clone().expect("the relay")
}

fn caught(s: &mut Stage, stop: &Stop) {
    s.until_seen("the request is on its way", |_| stop.caught());
}

/// A file that is attached and then gone, which refuses the message.
fn lost_file(s: &mut Stage, name: &str) -> PathBuf {
    let path = s.world.root.join("outside").join(name);
    write(&path, "Soon gone.\n");
    s.hover("composer.input");
    s.drop_files("composer.input", &[&path]);
    s.until_named(&format!("composer.attachment:{}", path.display()));
    std::fs::remove_file(&path).expect("the file goes");
    path
}

fn tiles(s: &mut Stage) -> usize {
    let names = s.names();
    let mut names: Vec<String> = names
        .into_iter()
        .map(|n| n.0)
        .filter(|n| n.starts_with("composer.attachment:"))
        .collect();
    names.sort();
    names.dedup();
    names.len()
}

fn back(s: &mut Stage) {
    s.world.serve();
    s.until("the connection is back", |s, cx| s.app.read(cx).connected);
    s.until("the turn is over", |s, cx| {
        s.session.read(cx).status == TurnStatus::Idle
    });
    s.wait(3500);
}

/// Sends what the composer holds and reads the answer.
fn send(s: &mut Stage, answer: &str) {
    s.world.model.queue([text(answer)]);
    let before = s.world.model.asked();
    s.click("composer.input");
    s.key("enter");
    s.until_seen("the model is asked", |s| s.world.model.asked() > before);
    s.idle();
    s.expect_text(answer);
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    let mut config: Value = world.config();
    config["agents"][0]["model"] = json!("");
    write(&world.home.join("config.json"), config.to_string());
    world.serve();
    world.start_relay();
    let mut s = Stage::open(world, "refused");

    s.journey("no model, and new words typed before the refusal", |s| {
        let stop = relay(s).hold("POST", "/api/sessions");
        s.say("the first message");
        caught(s, &stop);
        s.write("typed since");
        s.shot("typed-since");
        stop.release();
        s.wait(600);
        s.shot("both");
        s.expect_toast("has no model");
        only_in_composer(s, "the first message");
        only_in_composer(s, "typed since");
        s.world.signal("TERM");
        s.world.configure(json!({}));
        // Nothing follows a session here, so the loss is not shown.
        back(s);
        send(s, "Both came through.");
        only_in_session(s, "the first message\n\ntyped since");
    });

    s.journey(
        "the first message refused after its session was made",
        |s| {
            s.key("cmd-n");
            let file = lost_file(s, "first.txt");
            s.say("with a lost file");
            s.wait(700);
            s.shot("first-refused");
            s.expect_toast("first.txt");
            only_in_composer(s, "with a lost file");
            let got = tiles(s);
            s.same(got, 1, "files given back");
            s.click(&format!("composer.attachment_remove:{}", file.display()));
            send(s, "Without it, then.");
            only_in_session(s, "with a lost file");
        },
    );

    s.journey("the answer that made the session is lost", |s| {
        s.key("cmd-n");
        let stop = relay(s).lose("POST", "/api/sessions");
        s.say("no session yet");
        caught(s, &stop);
        stop.release();
        s.wait(700);
        s.shot("no-session");
        only_in_composer(s, "no session yet");
        let said = s.read(|s, cx| s.app.read(cx).error.clone());
        s.check(!said.is_empty(), "nothing says why");
        s.expect_toast(&said);
        send(s, "Now there is one.");
        only_in_session(s, "no session yet");
    });

    s.journey("another session opened before the refusal", |s| {
        let first = s.session();
        lost_file(s, "meanwhile.txt");
        let stop = relay(s).hold("POST", "/message");
        s.say("left behind");
        caught(s, &stop);
        s.key("cmd-n");
        s.write("somewhere else");
        stop.release();
        s.wait(700);
        s.shot("elsewhere");
        s.expect_toast("meanwhile.txt");
        let got = field(s);
        s.same(got, "somewhere else", "the other composer");
        let got = tiles(s);
        s.same(got, 0, "files in the other composer");
        s.click(&format!("sidebar.session:{first}"));
        s.until("the session is back", move |s, cx| {
            s.session.read(cx).id == first && !s.session.read(cx).items.is_empty()
        });
        s.rest();
        s.shot("given-back");
        only_in_composer(s, "left behind");
        let got = tiles(s);
        s.same(got, 1, "files given back");
        s.click("composer.attachment_remove:*");
        send(s, "Caught up.");
        only_in_session(s, "left behind");
    });

    s.journey("more than five files after a give-back", |s| {
        let outside = s.world.root.join("outside");
        let good: Vec<PathBuf> = (0..7).map(|i| outside.join(format!("f{i}.txt"))).collect();
        for path in &good {
            write(path, "A small file.\n");
        }
        s.hover("composer.input");
        for path in &good[..3] {
            s.drop_files("composer.input", &[path]);
        }
        lost_file(s, "fourth.txt");
        let stop = relay(s).hold("POST", "/message");
        s.say("many files");
        caught(s, &stop);
        s.hover("composer.input");
        for path in &good[3..6] {
            s.drop_files("composer.input", &[path]);
        }
        let got = tiles(s);
        s.same(got, 3, "files taken since");
        stop.release();
        s.wait(700);
        s.shot("seven");
        s.expect_toast("fourth.txt");
        let got = tiles(s);
        s.same(got, 7, "files after the give-back");
        only_in_composer(s, "many files");
        s.drop_files("composer.input", &[&good[6]]);
        let got = tiles(s);
        s.same(got, 7, "files after one more was dropped");
        // The harness says no to seven, and everything is still there.
        s.click("composer.input");
        s.key("enter");
        s.wait(700);
        s.shot("seven-refused");
        s.expect_toast("at most 5");
        let got = tiles(s);
        s.same(got, 7, "files after the harness refused seven");
        only_in_composer(s, "many files");
        let lost = outside.join("fourth.txt");
        for path in [&lost, &good[5]] {
            s.click(&format!("composer.attachment_remove:{}", path.display()));
        }
        send(s, "Five is fine.");
        only_in_session(s, "many files");
    });

    s.journey("a queued message reworded too late", |s| {
        s.world.model.queue([
            reply()
                .text("At work. ")
                .hold("late")
                .call("bash", json!({"command": "echo step"})),
            text("Took the old words."),
        ]);
        s.say("begin");
        s.until_text("At work.");
        s.say("old words");
        s.until("it is queued", |s, cx| s.session.read(cx).steers.len() == 1);
        s.click("queue.edit:*");
        s.key("cmd-a");
        s.write("new words");
        let stop = relay(s).hold("PUT", "");
        s.key("enter");
        caught(s, &stop);
        s.world.model.open("late");
        s.until("the turn takes the old words", |s, cx| {
            s.session.read(cx).status == TurnStatus::Idle
        });
        s.world.model.queue([text("Took the new ones too.")]);
        stop.release();
        s.until_text("Took the new ones too.");
        s.idle();
        s.shot("reworded-late");
        only_in_session(s, "old words");
        only_in_session(s, "new words");
    });

    s.journey("a queued message reworded, and the server gone", |s| {
        s.world.model.queue([
            reply()
                .text("At work again. ")
                .hold("gone")
                .call("bash", json!({"command": "echo step"})),
            text("Took those."),
        ]);
        s.say("begin again");
        s.until_text("At work again.");
        s.say("plain words");
        s.until("it is queued", |s, cx| s.session.read(cx).steers.len() == 1);
        s.click("queue.edit:*");
        s.key("cmd-a");
        s.write("better words");
        let (reword, message) = (relay(s).hold("PUT", ""), relay(s).hold("POST", "/message"));
        s.key("enter");
        caught(s, &reword);
        s.world.model.open("gone");
        s.until("the turn takes the plain words", |s, cx| {
            s.session.read(cx).status == TurnStatus::Idle
        });
        reword.release();
        caught(s, &message);
        s.world.signal("KILL");
        message.release();
        s.until("the loss is noticed", |s, cx| !s.app.read(cx).connected);
        back(s);
        s.expect_toast("not reachable");
        s.shot("reworded-gone");
        let said = s.read(|s, cx| s.app.read(cx).error.clone());
        let here = field(s);
        s.check(said.is_empty() || here == "better words", &said);
        only_in_composer(s, "better words");
        only_in_session(s, "plain words");
        send(s, "Took the better ones.");
        only_in_session(s, "better words");
    });

    s.journey("the server is killed right after it took a message", |s| {
        for (first, message) in [(false, "taken and gone"), (true, "first, taken and gone")] {
            if first {
                s.key("cmd-n");
                // An earlier draft is still in the field.
                s.key("cmd-a");
                s.key("backspace");
            }
            s.world.model.queue([reply().hold("never")]);
            let stop = relay(s).lose("POST", "/message");
            s.say(message);
            caught(s, &stop);
            s.world.signal("KILL");
            s.world.model.forget();
            stop.release();
            s.until("the loss is noticed", |s, cx| !s.app.read(cx).connected);
            s.wait(500);
            s.shot("taken-lost");
            back(s);
            s.expect_toast("not reachable");
            s.shot("taken-back");
            only_in_session(s, message);
            s.expect_text(message);
            s.expect_no_text("Working on it");
            let answer = format!("After {message}.");
            s.world.model.queue([text(&answer)]);
            s.ask("and now");
            s.expect_text(&answer);
        }
    });

    s.journey("the server comes back at another address", |s| {
        // Whether the server had the message, and whether it was a first one.
        for (taken, first, message) in [
            (false, false, "never arrived"),
            (true, false, "arrived, then gone"),
            (false, true, "first, never arrived"),
            (true, true, "first, arrived, then gone"),
        ] {
            if first {
                s.key("cmd-n");
            }
            s.click("composer.input");
            s.key("cmd-a");
            s.key("backspace");
            s.world.model.queue([reply().hold("never")]);
            let relay = relay(s);
            let stop = if taken {
                relay.lose("POST", "/message")
            } else {
                relay.hold("POST", "/message")
            };
            s.say(message);
            caught(s, &stop);
            s.world.signal("KILL");
            s.world.model.forget();
            stop.release();
            s.until("the loss is noticed", |s, cx| !s.app.read(cx).connected);
            // As long as the question about restarting is on screen.
            s.wait(500);
            s.expect_toast("not reachable");
            s.world.serve_elsewhere();
            s.rebuild();
            s.wait(3500);
            s.shot("moved");
            s.expect_no_text("not reachable");
            if taken {
                only_in_session(s, message);
                s.expect_text(message);
            } else {
                only_in_composer(s, message);
            }
        }
        s.click("composer.input");
        s.key("cmd-a");
        s.key("backspace");
    });

    s.journey("only the answer is lost", |s| {
        s.world.model.queue([text("Answered all the same.")]);
        let stop = relay(s).lose("POST", "/message");
        s.say("did you get this");
        caught(s, &stop);
        stop.release();
        s.until_text("Answered all the same.");
        s.idle();
        only_in_session(s, "did you get this");
    });
    s
}
