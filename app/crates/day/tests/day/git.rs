//! The Git panel on a repository of its own, checked with git itself.

use serde_json::json;

use crate::model::{call, text};
use crate::stage::Stage;
use crate::world::{World, write};

fn status(s: &Stage) -> String {
    s.world.git(&["status", "--porcelain", "-uall"])
}

fn reread(s: &mut Stage) {
    s.read(|_, _| ());
    let store = s.store.clone();
    s.cx().update(|cx| store.load_git(cx));
    s.wait(500);
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    world.git(&["init", "-q"]);
    let body: String = (1..=40).map(|i| format!("line {i}\n")).collect();
    write(&world.project.join("a.txt"), &body);
    write(&world.project.join("b.txt"), "b\n");
    world.git(&["add", "."]);
    world.git(&["commit", "-qm", "First light"]);
    world.serve();
    let mut s = Stage::open(world, "git");

    s.journey("the model's change shows in the panel", |s| {
        s.world.model.title("change files", "Change files");
        s.world.model.queue([
            call("write", json!({"path": "new.txt", "content": "new\n"})),
            call("bash", json!({"command": "sed -i '' -e 's/^line 3$/line three/' -e 's/^line 30$/line thirty/' a.txt; echo more >> b.txt"})),
            text("Three files changed."),
        ]);
        s.ask("change files");
        s.click("header.section:git");
        s.until_named("git.file:unstaged/new.txt");
        s.shot("changes");
        s.has("git.file:unstaged/a.txt");
        s.click("git.file:unstaged/a.txt");
        s.until_text("line thirty");
        s.shot("diff");
        s.expect_text("line three");
        s.click("git.file:unstaged/a.txt");
    });

    s.journey("stage and unstage", |s| {
        s.hover("git.file:unstaged/new.txt");
        s.click("git.stage:new.txt");
        s.until_named("git.file:staged/new.txt");
        let now = status(s);
        s.check(now.contains("A  new.txt"), &format!("git says {now:?}"));
        s.hover("git.file:staged/new.txt");
        s.shot("staged");
        s.click("git.unstage:new.txt");
        s.until_named("git.file:unstaged/new.txt");
        let now = status(s);
        s.check(now.contains("?? new.txt"), &format!("git says {now:?}"));
        s.hover("git.file:unstaged/new.txt");
        s.click("git.stage:new.txt");
        s.until_named("git.file:staged/new.txt");
    });

    s.journey("commit what is staged", |s| {
        s.click("git.message");
        s.write("Add the new file");
        s.shot("message");
        s.expect_text("Commit 1 file");
        s.click("git.commit");
        s.until_seen("the commit", |s| {
            s.world.git(&["log", "-1", "--format=%s"]) == "Add the new file"
        });
        s.until_seen("the panel to follow", |s| !s.has("git.file:staged/new.txt"));
        let now = status(s);
        s.check(
            !now.contains("new.txt") && now.contains("a.txt") && now.contains("b.txt"),
            &format!("git says {now:?}"),
        );
        s.shot("committed");
    });

    s.journey("discard one file", |s| {
        s.hover("git.file:unstaged/b.txt");
        s.click("git.discard:b.txt");
        s.until_named("confirm.confirm");
        s.shot("discard");
        s.click("confirm.cancel");
        s.same(
            s.world.file("work/heron/b.txt"),
            "b\nmore\n",
            "the file after Cancel",
        );
        s.hover("git.file:unstaged/b.txt");
        s.click("git.discard:b.txt");
        s.click("confirm.confirm");
        s.until_seen("the panel to follow", |s| !s.has("git.file:unstaged/b.txt"));
        s.same(
            s.world.file("work/heron/b.txt"),
            "b\n",
            "the file after Discard",
        );
        s.check(
            s.world.file("work/heron/a.txt").contains("line thirty"),
            "another file was discarded",
        );
    });

    s.journey("stash", |s| {
        write(&s.world.project.join("loose.txt"), "loose\n");
        reread(s);
        s.until_named("git.file:unstaged/loose.txt");
        s.click("git.more");
        s.shot("more");
        s.click("popover.item:stash");
        s.until_seen("a clean tree in the panel", |s| {
            !s.has("git.file:unstaged/a.txt")
        });
        s.until_seen("the toast", |s| {
            s.toasts
                .iter()
                .any(|t| t.1.contains("Stashed every change"))
        });
        if s.world.go() {
            // The Go server leaves untracked files in the folder.
            s.wait(500);
            std::fs::remove_file(s.world.project.join("loose.txt")).expect("the file is left");
        }
        s.until_seen("git to end", |s| status(s).is_empty());
        s.shot("stashed");
        s.same(
            s.world.git(&["stash", "list"]).lines().count(),
            1,
            "stashes",
        );
        let left = status(s);
        s.check(left.is_empty(), &format!("the stash left {left:?}"));
        s.world.git(&["stash", "pop"]);
        reread(s);
        s.until_named("git.file:unstaged/a.txt");
    });

    s.journey("draft a message and commit everything", |s| {
        // A draft is refused until the open session has read its model.
        s.world.model.queue([text("Ready.")]);
        s.ask("get ready");
        s.world
            .model
            .queue([text("Write out some numbers\n\nTwo lines are words now.")]);
        s.click("git.draft");
        s.until_text("Write out some numbers");
        s.shot("drafted");
        s.click("git.commit");
        s.until_seen("the commit", |s| {
            s.world.git(&["log", "-1", "--format=%s"]) == "Write out some numbers"
        });
        s.wait(400);
        let left = status(s);
        s.check(left.is_empty(), &format!("the commit left {left:?}"));
        let body = s.world.git(&["log", "-1", "--format=%b"]);
        s.check(
            body.contains("Two lines are words now."),
            &format!("the commit's body is {body:?}"),
        );
        s.shot("clean");
    });

    s.journey("history and branches", |s| {
        s.click("git.history");
        s.until_text("First light");
        s.shot("history");
        s.click("git.commit_row:*");
        s.until_text("a.txt");
        s.shot("commit");
        s.click("git.branch");
        s.write("marsh");
        s.shot("branches");
        s.click_text("Create marsh");
        s.until_seen("the branch", |s| {
            s.world.git(&["branch", "--show-current"]) == "marsh"
        });
        s.until_text("marsh");
        s.click("git.changes");
        s.shot("on-marsh");
    });
    s
}
