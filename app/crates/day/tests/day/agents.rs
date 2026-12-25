//! Work handed out: subagents, and commands left running.

use client::protocol::ProcessStatus;
use client::{TranscriptItem as Item, TurnStatus};
use serde_json::json;

use crate::model::{call, reply, text};
use crate::stage::Stage;
use crate::world::World;

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    world.serve();
    let mut s = Stage::open(world, "agents");

    s.journey("a subagent that is waited for", |s| {
        s.world.model.title("delegate", "Delegated");
        s.world.model.queue([
            call("subagent", json!({"agent": "Helper", "title": "Count herons", "task": "TASK-ONE count them", "wait": true})),
            call("bash", json!({"command": "echo seven"})).when(":\\n\\nTASK-ONE"),
            text("There are **seven** herons.").when(":\\n\\nTASK-ONE").when("seven\\n"),
            text("The helper found seven."),
        ]);
        s.ask("delegate it");
        s.shot("waited");
        s.expect_text("The helper found seven.");
        s.click("header.section:agents");
        s.until_seen("the run", |s| s.has("runs.row:*") || s.has("runs.open"));
        s.shot("runs");
        s.expect_text("TASK-ONE count them");
        // One run alone is open without a list.
        if s.has("runs.row:*") {
            s.click("runs.row:*");
        }
        s.until_text("There are seven herons.");
        s.shot("run");
    });

    s.journey("a subagent in the background", |s| {
        s.world.model.queue([
            call("subagent", json!({"agent": "Helper", "title": "Slow count", "task": "TASK-TWO count slowly", "wait": false})),
            reply().when(":\\n\\nTASK-TWO").text("Counting. ").hold("two").text("Nine now."),
            text("It is on its way."),
            text("The slow count says nine."),
        ]);
        s.say("in the background");
        s.until_text("It is on its way.");
        s.until("the parent rests", |s, cx| s.session.read(cx).status == TurnStatus::Idle);
        s.rest();
        s.shot("background");
        s.world.model.open("two");
        s.until_text("The slow count says nine.");
        s.idle();
        s.shot("reported");
    });

    s.journey("a command in the background", |s| {
        s.world.model.queue([
            call("bash", json!({"command": "for i in 1 2 3 4 5 6 7 8 9; do echo tick $i; sleep 0.2; done; sleep 30", "background": true, "description": "Tick along"})),
            text("It ticks."),
        ]);
        s.ask("start ticking");
        s.click("header.section:processes");
        s.until_named("processes.row:*");
        s.click("processes.row:*");
        s.until_text("tick 9");
        s.shot("ticking");
        let running = s.read(|s, cx| s.has_running_process(cx));
        s.check(running, "the command does not count as running");
        s.world.model.queue([text("It was stopped.")]);
        s.click("processes.stop:*");
        s.until("the command ends", |s, cx| !s.has_running_process(cx));
        s.wait(500);
        s.idle();
        s.shot("stopped");
        s.expect_text("It was stopped.");
    });

    s.journey(
        "a running command moved to the background, and one stopped",
        |s| {
            s.world.model.queue([
                call(
                    "bash",
                    json!({"command": "echo begun; sleep 25", "description": "Sleep long"}),
                ),
                text("Moved on."),
            ]);
            s.say("sleep");
            s.until_text("begun; sleep 25");
            s.click("transcript.fold:**");
            s.until_named("transcript.step_background:*");
            s.wait(300);
            s.shot("running-step");
            s.click("transcript.step_background:*");
            s.until_text("Moved on.");
            s.until("the turn ends", |s, cx| {
                s.session.read(cx).status == TurnStatus::Idle
            });
            s.world.model.queue([
                call(
                    "bash",
                    json!({"command": "sleep 26", "description": "Sleep again"}),
                ),
                text("That one was stopped."),
            ]);
            s.say("sleep again");
            s.until_text("sleep 26");
            if !s.has("transcript.step_stop:*") {
                s.click("transcript.fold:**");
            }
            s.until_named("transcript.step_stop:*");
            s.wait(300);
            s.click("transcript.step_stop:*");
            s.until_text("That one was stopped.");
            s.idle();
            s.world.model.queue([text("All quiet.")]);
            s.click("header.section:processes");
            if !s.has("processes.row:*") {
                s.click("header.section:processes");
            }
            s.shot("processes");
            s.click_text("echo begun; sleep 25");
            s.click("processes.stop:*");
            s.until("nothing runs", |s, cx| !s.has_running_process(cx));
            s.wait(500);
            s.idle();
        },
    );

    s.journey("a long log, a stop and an exit code", |s| {
        // A command that ends can start a turn of its own.
        s.world.model.otherwise(Some(text("Noted.")));
        s.world.model.queue([call(
            "bash",
            json!({"command": "i=0; while [ $i -lt 4000 ]; do i=$((i+1)); echo line $i; done; while true; do echo tock; sleep 0.2; done",
                "background": true, "description": "Count high"}),
        )]);
        s.ask("count high");
        if !s.has("processes.row:*") {
            s.click("header.section:processes");
        }
        let long = s.read(|s, cx| s.procs.read(cx).procs.last().expect("a command").id.clone());
        s.click(&format!("processes.row:{long}"));
        s.until_text("tock");
        let size = |s: &mut Stage| {
            let id = long.clone();
            s.read(|s, cx| {
                let procs = &s.procs.read(cx).procs;
                procs.iter().find(|p| p.id == id).expect("it").bytes
            })
        };
        let before = size(s);
        s.until_seen("more output", |s| size(s) > before);
        s.click("processes.full");
        let id = long.clone();
        s.until("the whole log", move |s, cx| {
            s.procs
                .read(cx)
                .output
                .get(&id)
                .is_some_and(|o| o.0.lines().count() > 4000 && o.0.starts_with("line 1\n"))
        });
        s.shot("whole-log");
        s.click(&format!("processes.stop:{long}"));
        let id = long.clone();
        s.until("the command reads as stopped", move |s, cx| {
            let procs = &s.procs.read(cx).procs;
            procs.iter().any(|p| p.id == id && p.status == ProcessStatus::Stopped)
        });
        s.wait(500);
        s.idle();
        s.world.model.queue([call(
            "bash",
            json!({"command": "echo boom; exit 3", "background": true, "description": "Fail"}),
        )
        .when("fail for me")]);
        s.ask("fail for me");
        s.until("the exit code", |s, cx| {
            let procs = &s.procs.read(cx).procs;
            procs.last().is_some_and(|p| p.exit_code == Some(3))
        });
        s.wait(500);
        s.idle();
        s.shot("exit-code");
        s.click(&format!("processes.row:{long}"));
        let open = s.read(|s, cx| s.procs.read(cx).open.clone());
        s.same(open, &long, "the command a row opens");
        s.world.model.otherwise(None);
    });

    s.journey("a run opened, stopped and written to", |s| {
        s.world.model.otherwise(Some(text("Noted.")));
        let parent = s.session();
        let steps: String = (0..60).map(|i| format!("Step {i} of the review.\n\n")).collect();
        s.world.model.queue([
            call("subagent", json!({"agent": "Helper", "title": "Long look", "task": "TASK-LONG look", "wait": false})),
            reply().when(":\\n\\nTASK-LONG").slow(&steps, 12000),
        ]);
        s.say("send a long look");
        s.until("the run works", |s, cx| {
            let runs = &s.session.read(cx).runs;
            runs.iter().any(|r| r.status != TurnStatus::Idle)
        });
        let live = s.read(|s, cx| {
            let runs = &s.session.read(cx).runs;
            let run = runs.iter().find(|r| r.status != TurnStatus::Idle);
            run.expect("a run at work").id.clone()
        });
        s.click("header.section:agents");
        s.click(&format!("runs.row:{live}"));
        let grown = |s: &mut Stage| {
            s.read(|s, cx| {
                let items = &s.runs.read(cx).items;
                let found = items.iter().find_map(|i| match i {
                    Item::Assistant(a) if a.text.contains("Step 0") => Some(a.text.len()),
                    _ => None,
                });
                found.unwrap_or_default()
            })
        };
        s.until_seen("the run streams", |s| grown(s) > 0);
        let before = grown(s);
        s.until_seen("the run grows", |s| grown(s) > before);
        s.shot("live-run");
        s.click("runs.open");
        let id = live.clone();
        s.until("the run's own conversation", move |s, cx| {
            let session = s.session.read(cx);
            session.id == id && session.opened.is_some()
        });
        s.shot("run-opened");
        s.click("composer.stop");
        s.idle();
        s.world.model.queue([text("Told the run.").when("a word to the run")]);
        s.ask("a word to the run");
        s.expect_text("Told the run.");
        s.agree();
        s.click(&format!("sidebar.session:{parent}"));
        s.until("the parent is back", |s, cx| {
            let session = s.session.read(cx);
            session.id == parent && !session.items.is_empty()
        });
        s.idle();
        s.world.model.otherwise(None);
    });

    for (name, wait) in [
        ("stop a parent that waits for a subagent", true),
        ("stop a parent beside a running subagent", false),
    ] {
        s.journey(name, |s| {
            for round in 0..4 {
                let task = format!("TASK-{wait}-{round}");
                let mut replies = vec![
                    call("subagent", json!({"agent": "Helper", "title": "Endless", "task": format!("{task} count on"), "wait": wait})),
                    reply().when(&format!(":\\n\\n{task}")).text("Counting on. ").hold("never"),
                ];
                if !wait {
                    replies.push(reply().text(&format!("Meanwhile {round}. ")).hold("never"));
                }
                let asked = s.world.model.asked() + replies.len();
                s.world.model.queue(replies);
                s.say(&format!("send one out {task}"));
                s.until_seen("both are at work", |s| s.world.model.asked() == asked);
                // Stop comes at another moment of the turn each time.
                s.wait(round * 90);
                s.click("composer.stop");
                s.idle();
                s.wait(1200);
                let id = s.session();
                let working = s.read(|s, cx| state::derived::is_working(&id, s.app.read(cx), s.session.read(cx)));
                s.check(!working, &format!("{task}: the stopped session is marked as working"));
                s.expect_no_text("Working on it");
                let gone = !s.has("composer.stop");
 s.check(gone, &format!("{task}: Stop is still offered"));
            }
            s.shot("stopped-parent");
            // On the Go server a stopped subagent's report starts its stopped
            // parent again, which asks the model.
            if s.world.go() {
                s.world.model.excuse();
            }
            let shown = busy(s);
            s.reopen();
            s.wait(500);
            let told = busy(s);
            s.same(shown, told, "sessions at work before and after opening the app again");
        });
    }
    s
}

/// The sessions marked as at work, subagent runs included.
fn busy(s: &mut Stage) -> Vec<String> {
    s.read(|s, cx| {
        let states = &s.app.read(cx).states;
        let mut ids: Vec<String> = states
            .iter()
            .filter(|(_, state)| **state != TurnStatus::Idle)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    })
}
