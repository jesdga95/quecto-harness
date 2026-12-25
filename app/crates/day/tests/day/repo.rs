//! What a repository can hold that a plain change does not: line endings, a
//! last line left open, deleted files, amends, branches and no repository.

use serde_json::json;

use crate::remote::{hunk, more, reread};
use crate::stage::Stage;
use crate::world::{World, write};

/// Thirty lines with the given ending, the last one ended or not.
fn lines(eol: &str, ended: bool, near: bool, far: Option<usize>) -> Vec<u8> {
    let mut out: Vec<String> = (1..=30).map(|n| format!("line {n}")).collect();
    if near {
        out[1] = "changed near".into();
    }
    if let Some(n) = far {
        out[n - 1] = "changed far".into();
    }
    let mut out = out.join(eol);
    if ended {
        out.push_str(eol);
    }
    out.into_bytes()
}

fn told(s: &mut Stage, words: &str) -> bool {
    s.toasts.iter().any(|t| t.1.contains(words))
}

fn staged(s: &mut Stage) -> bool {
    s.has("git.file:staged/*")
}

fn subject(s: &Stage) -> String {
    s.world.git(&["log", "-1", "--format=%s"])
}

fn options(s: &mut Stage, item: &str) {
    s.click("git.commit_options");
    s.click_text(item);
}

pub fn play(mut world: World) -> Stage {
    let plain = world.root.join("work/plain");
    std::fs::create_dir_all(&plain).expect("a folder");
    world.configure(json!({"projects": [world.project, plain]}));
    let bare = world.root.join("remote.git").display().to_string();
    write(
        &world.project.join("crlf.txt"),
        lines("\r\n", true, false, None),
    );
    write(
        &world.project.join("open.txt"),
        lines("\n", false, false, None),
    );
    write(&world.project.join("gone.txt"), "bye\n");
    world.git(&["init", "-q"]);
    world.git(&["add", "."]);
    world.git(&["commit", "-qm", "Start"]);
    world.git(&["init", "-q", "--bare", &bare]);
    world.git(&["remote", "add", "origin", &bare]);
    world.git(&["push", "-qu", "origin", "main"]);
    world.serve();
    let mut s = Stage::open(world, "repo");

    let project = s.world.project.clone();
    s.journey("hunks of files with other line ends", |s| {
        s.click("composer.input");
        s.world.model.queue([crate::model::text("Ready.")]);
        s.ask("get ready");
        s.click("header.section:git");
        for (name, eol, ended, far) in [
            ("crlf.txt", "\r\n", true, 28),
            ("open.txt", "\n", false, 30),
        ] {
            let bytes = |near, far| lines(eol, ended, near, far);
            let (head, edited) = (bytes(false, None), bytes(true, Some(far)));
            let on_disk = || std::fs::read(project.join(name)).unwrap_or_default();
            let index = format!(":{name}");
            write(&project.join(name), &edited);
            reread(s);
            s.click(&format!("git.file:unstaged/{name}"));
            let seen = s.toasts.len();
            hunk(s, "changed far", "Stage hunk");
            s.until_seen("the hunk is staged or refused", |s| {
                staged(s) || s.toasts.len() > seen
            });
            if !staged(s) {
                // The Go server drops the CR when it rebuilds the hunk, so git
                // refuses it. Nothing may move, and whole files keep their bytes.
                s.check(s.world.go() && name == "crlf.txt", "a hunk was refused");
                s.expect_toast("does not apply");
                s.expect_toast(name);
                hunk(s, "changed far", "Discard");
                s.click("confirm.confirm");
                s.wait(600);
                s.check(on_disk() == edited, "a refused discard changed the file");
                s.check(
                    s.world.git_bytes(&["show", &index]) == head,
                    "a refused hunk was staged",
                );
                s.hover(&format!("git.file:unstaged/{name}"));
                s.click(&format!("git.stage:{name}"));
                s.until_seen("the file is staged", staged);
                s.check(
                    s.world.git_bytes(&["show", &index]) == edited,
                    "staging changed the bytes",
                );
                s.hover(&format!("git.file:staged/{name}"));
                s.click(&format!("git.unstage:{name}"));
                s.until_seen("the file is unstaged", |s| !staged(s));
                s.hover(&format!("git.file:unstaged/{name}"));
                s.click(&format!("git.discard:{name}"));
                s.click("confirm.confirm");
                s.until_seen("the file is discarded", |_| on_disk() == head);
                s.wait(400);
                continue;
            }
            s.wait(300);
            s.check(
                s.world.git_bytes(&["show", &index]) == bytes(false, Some(far)),
                "the staged hunk has other bytes",
            );
            s.click(&format!("git.file:staged/{name}"));
            s.shot(name);
            hunk(s, "changed far", "Unstage hunk");
            s.until_seen("the hunk is unstaged", |s| !staged(s));
            s.check(
                s.world.git_bytes(&["show", &index]) == head,
                "unstaging left something in the index",
            );
            hunk(s, "changed far", "Discard");
            s.click("confirm.confirm");
            s.until_seen("the far hunk goes", |_| on_disk() == bytes(true, None));
            s.wait(400);
            hunk(s, "changed near", "Discard");
            s.click("confirm.confirm");
            s.until_seen("the near hunk goes", |_| on_disk() == head);
            s.wait(400);
        }
    });

    s.journey("files deleted, new and gone again", |s| {
        std::fs::remove_file(project.join("gone.txt")).expect("the file goes");
        write(&project.join("new.txt"), "fresh\n");
        reread(s);
        s.hover("git.file:unstaged/new.txt");
        s.click("git.discard:new.txt");
        s.click("confirm.cancel");
        s.wait(300);
        s.check(project.join("new.txt").exists(), "Cancel deleted the file");
        s.hover("git.file:unstaged/gone.txt");
        s.click("git.discard:gone.txt");
        s.click("confirm.confirm");
        s.until_seen("the deleted file is back", |s| {
            s.world.file("work/heron/gone.txt") == "bye\n"
        });
        s.until_seen("the panel to follow", |s| {
            !s.has("git.file:unstaged/gone.txt")
        });
        write(&project.join("ghost.txt"), "boo\n");
        reread(s);
        s.hover("git.file:unstaged/ghost.txt");
        std::fs::remove_file(project.join("ghost.txt")).expect("the file goes");
        s.click("git.stage:ghost.txt");
        s.until_seen("the reason", |s| told(s, "ghost.txt"));
        s.expect_toast("ghost.txt");
        reread(s);
        s.until_seen("the panel to follow", |s| {
            !s.has("git.file:unstaged/ghost.txt")
        });
        s.shot("after-a-refusal");
    });

    s.journey("a commit, its amend and its undo", |s| {
        s.click("git.message");
        s.write("Change both");
        s.click_text("Description");
        s.write("Why.");
        s.click("git.commit");
        s.until_seen("the commit", |s| subject(s) == "Change both");
        s.same(
            s.world.git(&["log", "-1", "--format=%b"]),
            "Why.",
            "the description",
        );
        s.until_seen("a clean tree", |s| !s.has("git.file:*"));
        let said = s
            .toasts
            .iter()
            .any(|t| t.1.contains("Committed ") && t.1.ends_with(" to main"));
        s.check(said, "no toast told of the commit");
        write(&project.join("amend.txt"), "a\n");
        reread(s);
        s.click("git.message");
        s.write("Change them all");
        options(s, "Amend last commit");
        s.until_seen("the amend", |s| subject(s) == "Change them all");
        s.same(
            s.world.git(&["rev-list", "--count", "HEAD"]),
            "2",
            "commits",
        );
        s.click("git.history");
        s.until_text("Start");
        let rows = s.names().into_iter();
        let rows = rows.filter(|n| n.0.starts_with("git.commit_row:")).count();
        s.same(rows, 2, "commits in the history");
        s.click("git.commit_row:*");
        s.until_text("new.txt");
        s.shot("amended");
        s.click_text("Undo commit");
        s.until_named("confirm.confirm");
        s.expect_text("Undo this commit?");
        s.click("confirm.confirm");
        s.until_seen("the undo", |s| subject(s) == "Start");
        s.until_seen("the changes stay staged", staged);
        s.shot("undone");
    });

    s.journey("commit and push in one", |s| {
        // The undone commit's words are back in the field.
        s.click_text("Change them all");
        s.key("cmd-a");
        s.write("Pushed with the commit");
        options(s, "Commit and push");
        s.until_seen("the remote to have it", |s| {
            s.world
                .git(&["--git-dir", &bare, "log", "-1", "--format=%s"])
                == "Pushed with the commit"
        });
        s.until_seen("the toast", |s| told(s, "and pushed"));
    });

    s.journey("branches, a stash on the way and the diff copied", |s| {
        s.world.git(&["checkout", "-q", "--", "."]);
        let branch = |s: &Stage| s.world.git(&["branch", "--show-current"]);
        s.click("git.branch");
        s.write("feature");
        s.key("enter");
        s.until_seen("the branch", |s| branch(s) == "feature");
        s.until_text("feature");
        write(&project.join("new.txt"), "dirty\n");
        reread(s);
        s.until_named("git.file:unstaged/new.txt");
        s.click("git.branch");
        s.write("main");
        s.key("enter");
        s.until_named("confirm.alternate");
        s.shot("switch-question");
        s.click("confirm.alternate");
        s.until_seen("the switch", |s| branch(s) == "main");
        let stashes = s.world.git(&["stash", "list"]).lines().count();
        s.same(stashes, 1, "stashes");
        s.same(
            s.world.file("work/heron/new.txt"),
            "fresh\n",
            "the file on main",
        );
        write(&project.join("new.txt"), "dirty again\n");
        reread(s);
        s.until_named("git.file:unstaged/new.txt");
        more(s, "copy_diff");
        s.until_seen("the diff is copied", |s| {
            s.clipboard().contains("+dirty again")
        });
        more(s, "stash");
        s.until_seen("the stash", |s| {
            told(s, "Stashed every change") && !s.has("git.file:unstaged/new.txt")
        });
    });

    s.journey("a folder that is no repository", |s| {
        s.click(&format!("sidebar.project:{}", plain.display()));
        s.until("the project", |s, cx| {
            s.app.read(cx).project_path.ends_with("work/plain")
        });
        s.world.model.queue([crate::model::text("A plain folder.")]);
        s.ask("look here");
        if !s.sees("Not a git repository") {
            s.click("header.section:git");
        }
        s.until_text("Not a git repository");
        s.shot("no-repository");
        s.click_text("Initialize repository");
        s.until_seen("the repository", |_| plain.join(".git").exists());
        s.until_seen("its status", |s| !s.sees("Not a git repository"));
        s.until_named("git.branch");
        s.shot("initialized");
    });
    s
}
