//! A routine that comes due while the app is open, and ones missed while it
//! and the server were closed.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::model::text;
use crate::stage::Stage;
use crate::world::{World, write};

fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.expect("a time after 1970").as_secs() as i64
}

/// An instant as the file holds it.
fn stamp(at: i64) -> String {
    let out = std::process::Command::new("/bin/date")
        .args(["-u", "-r", &at.to_string(), "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .expect("date");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn routine(id: &str, name: &str, project: &str, next: i64, catch_up: bool) -> Value {
    json!({"id": id, "name": name, "project": project, "prompt": format!("Prompt of {name}"),
        "repeat": "daily", "time": &stamp(next)[11..16], "day": 0, "zone": "UTC", "mode": "full",
        "enabled": true, "catch_up": catch_up, "next": stamp(next)})
}

fn held(s: &Stage, name: &str) -> Value {
    let all: Value = serde_json::from_str(&s.world.file("home/routines.json")).unwrap_or_default();
    let all = all.as_array().cloned().unwrap_or_default();
    all.into_iter()
        .find(|r| r["name"] == name)
        .unwrap_or_default()
}

fn runs(s: &Stage, name: &str) -> usize {
    held(s, name)["runs"].as_array().map_or(0, Vec::len)
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    world.serve();
    let mut s = Stage::open(world, "routine");

    s.journey("a routine that comes due while the app is open", |s| {
        s.world.model.queue([text("Here first.")]);
        s.ask("something else is open");
        let open = s.session();
        s.key("cmd-r");
        s.click("routines.add");
        s.click("routines.name");
        s.write("Dawn round");
        s.click("routines.prompt");
        s.write("Walk the dawn round");
        // The next minute, or the one after when this one is nearly over.
        let at = (now() + 15) / 60 * 60 + 60;
        let (h, m) = (at / 3600 % 24, at / 60 % 60);
        let half = if h < 12 { "am" } else { "pm" };
        s.click_text("9:00");
        s.key("cmd-a");
        s.write(&format!("{}:{m:02} {half}", (h + 11) % 12 + 1));
        s.key("enter");
        s.rest();
        s.shot("due-soon");
        s.click("routines.save");
        s.until_seen("the file", |s| held(s, "Dawn round")["id"].is_string());
        let next = held(s, "Dawn round")["next"].clone();
        s.check(
            next.as_str()
                .is_some_and(|n| n.contains(&stamp(at)[14..16])),
            &format!("it runs next at {next}, not at {}", stamp(at)),
        );
        s.wait(300);
        s.close();
        s.world.model.title("Walk the dawn round", "Dawn");
        s.world
            .model
            .queue([text("All quiet at dawn.").when("Walk the dawn round")]);
        // It is due within a minute and a quarter, and looked for twice a minute.
        for _ in 0..12 {
            if runs(s, "Dawn round") > 0 {
                break;
            }
            s.wait(10_000);
        }
        s.same(runs(s, "Dawn round"), 1, "runs once it was due");
        s.check(now() >= at, "it ran before its time");
        s.wait(1500);
        s.shot("ran");
        let still = s.session();
        s.same(
            still,
            open,
            "the open session, which a routine leaves alone",
        );
        s.expect_text("Dawn round");
        s.key("cmd-r");
        s.until_named("routines.run_row:0");
        s.shot("history");
        s.click("routines.run_row:0");
        s.until_text("All quiet at dawn.");
        s.idle();
        s.shot("opened");
    });

    s.journey("routines missed while everything was closed", |s| {
        s.quit();
        s.world.signal("TERM");
        let project = s.world.project.display().to_string();
        let path = s.world.home.join("routines.json");
        let mut all: Value =
            serde_json::from_str(&s.world.file("home/routines.json")).expect("the routines");
        let past = now() - 600;
        for (id, name, catch_up) in [
            ("aaaaaaaaaaaaaaaa", "Kept for later", true),
            ("bbbbbbbbbbbbbbbb", "Let go", false),
        ] {
            all.as_array_mut()
                .expect("a list")
                .push(routine(id, name, &project, past, catch_up));
        }
        write(&path, all.to_string());
        s.world
            .model
            .queue([text("Caught up.").when("Prompt of Kept for later")]);
        s.world.serve();
        s.reopen();
        s.until_seen("the missed one to run", |s| runs(s, "Kept for later") == 1);
        s.wait(1500);
        s.same(
            runs(s, "Let go"),
            0,
            "runs of the one that does not catch up",
        );
        s.same(runs(s, "Dawn round"), 1, "runs of the one that was not due");
        for name in ["Kept for later", "Let go"] {
            let next = held(s, name)["next"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            s.check(next > stamp(now()), &format!("{name} runs next at {next}"));
        }
        s.shot("caught-up");
        s.key("cmd-r");
        s.click_text("Kept for later");
        s.until_named("routines.run_row:0");
        s.shot("caught-up-history");
        s.click("routines.run_row:0");
        s.until_text("Caught up.");
        s.idle();
        s.wait(500);
    });

    s.journey("nothing runs twice after another start", |s| {
        s.quit();
        s.world.signal("TERM");
        s.world.serve();
        s.reopen();
        s.wait(2500);
        for name in ["Kept for later", "Dawn round"] {
            s.same(runs(s, name), 1, name);
        }
    });
    s
}
