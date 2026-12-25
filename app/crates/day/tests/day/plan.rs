//! Plan mode: a draft, a round of changes, approval and the work itself.

use client::protocol::WorkMode;
use serde_json::{Value, json};

use crate::model::{call, text};
use crate::stage::Stage;
use crate::world::World;

fn plan(title: &str, steps: &[&str]) -> Value {
    json!({"title": title, "goal": "Serve herons from memory", "code": ["a.go: cache"], "tests": ["a_test.go"],
        "validation": ["go test"], "migration": "None needed", "risks": ["Stale herons"], "steps": steps,
        "execution": [{"agent": 0, "label": "Main", "goal": "all of it"}], "open": [],
        "preview": "<!doctype html><p>A preview</p>"})
}

fn waits(s: &mut Stage) {
    s.until_named("plan.approve");
    s.rest();
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    world.serve();
    let mut s = Stage::open(world, "plan");

    s.journey("draft a plan", |s| {
        s.click("composer.input");
        s.key("shift-tab");
        s.until("plan mode", |s, cx| {
            s.session.read(cx).work_mode == WorkMode::Plan
        });
        s.shot("plan-mode");
        s.expect_text("Describe the change to plan");
        s.world.model.title("cache herons", "Cache herons");
        s.world.model.queue([
            call("write", json!({"path": "early.txt", "content": "x"})),
            call(
                "write_plan",
                plan("Cache the herons", &["Add the cache", "Test it"]),
            ),
            call("exit_plan_mode", json!({})),
        ]);
        s.say("cache herons");
        waits(s);
        s.shot("card");
        s.expect_text("Cache the herons");
        s.expect_text("2 steps");
        s.check(
            !s.world.project.join("early.txt").exists(),
            "a write ran in plan mode",
        );
    });

    s.journey("ask for changes", |s| {
        s.world.model.queue([
            call(
                "write_plan",
                plan(
                    "Cache the herons well",
                    &["Add the cache", "Bound it", "Test it"],
                ),
            ),
            call("exit_plan_mode", json!({})),
        ]);
        s.click("plan.revise");
        s.write("Bound the cache");
        s.shot("revising");
        s.click("plan.submit");
        s.until_text("3 steps");
        waits(s);
        s.check(
            s.world.model.heard("Bound the cache"),
            "the note did not reach the model",
        );
        s.expect_text("Cache the herons well");
        s.shot("second-draft");
    });

    s.journey("the plan waits over a restart of the app", |s| {
        s.reopen();
        waits(s);
        s.shot("reopened");
        s.click("plan.open");
        s.expect_text("Bound it");
    });

    s.journey("approve and execute", |s| {
        let todos = |a: &str, b: &str, c: &str| {
            json!({"todos": [{"content": "Add the cache", "status": a}, {"content": "Bound it", "status": b}, {"content": "Test it", "status": c}]})
        };
        s.world.model.queue([
            call("todo_write", todos("in_progress", "pending", "pending")),
            call("write", json!({"path": "a.go", "content": "package a\n"})),
            call("todo_write", todos("completed", "completed", "completed")),
            text("The cache is built."),
        ]);
        s.click("plan.approve");
        s.until("execute mode", |s, cx| s.session.read(cx).work_mode == WorkMode::Execute);
        s.until_text("The cache is built.");
        s.idle();
        s.shot("built");
        s.expect_text("Plan approved");
        s.check(s.world.project.join("a.go").exists(), "the work was not done");
        let card = s.has("plan.approve");
        s.check(!card, "the card stays after approval");
    });

    s.journey("leave plan mode by the menu", |s| {
        s.click("composer.mode");
        s.click("popover.item:plan");
        s.until("plan mode", |s, cx| {
            s.session.read(cx).work_mode == WorkMode::Plan
        });
        s.world.model.queue([text("A plan for later.")]);
        s.ask("think it over");
        s.check(
            s.world.model.last().contains("now in plan mode"),
            "the model was not told of plan mode",
        );
        s.click("composer.mode");
        s.shot("mode-menu");
        s.click("popover.item:execute");
        s.until("execute mode", |s, cx| {
            s.session.read(cx).work_mode == WorkMode::Execute
        });
        s.world.model.queue([text("Just an answer.")]);
        s.ask("and now");
        s.expect_text("Just an answer.");
    });
    s
}
