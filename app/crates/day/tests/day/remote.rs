//! Fetch, pull and push against a bare repository in the part's own folder,
//! and single hunks staged, unstaged and discarded.

use serde_json::json;

use crate::model::text;
use crate::stage::Stage;
use crate::world::{World, write};

/// Runs git in the other copy of the repository, which stands for a colleague.
fn other(s: &Stage, args: &[&str]) -> String {
    let at = s.world.root.join("other").display().to_string();
    let mut all = vec!["-C", &at];
    all.extend(args);
    s.world.git(&all)
}

fn colleague(s: &Stage, file: &str, body: &str, message: &str) {
    other(s, &["pull", "-q", "--ff-only"]);
    write(&s.world.root.join("other").join(file), body);
    other(s, &["add", "."]);
    other(s, &["commit", "-qm", message]);
    other(s, &["push", "-q"]);
}

pub fn reread(s: &mut Stage) {
    let store = s.store.clone();
    s.cx().update(|cx| store.load_git(cx));
    s.wait(500);
}

pub fn more(s: &mut Stage, item: &str) {
    s.click("git.more");
    s.click(&format!("popover.item:{item}"));
}

/// Picks a menu item that fails and reads the reason git gave on screen. The
/// reason may arrive with the click.
fn refused(s: &mut Stage, item: &str, name: &str) {
    let seen = s.toasts.len();
    more(s, item);
    let is = |t: &(u64, String)| t.1.starts_with("Error: ");
    s.until_seen("the reason", |s| s.toasts[seen..].iter().any(is));
    let said = s.toasts[seen..].iter().find(|t| is(t)).cloned();
    let said = said.map(|t| t.1).unwrap_or_default();
    println!("said {name}: {said:?}");
    let said = said.trim_start_matches("Error: ").to_owned();
    s.expect_toast(&said);
    s.rest();
    s.shot(name);
    let first: String = said.lines().next().unwrap_or_default().into();
    s.expect_text(&first);
    s.check(said.len() > 12, "the reason says nothing");
}

fn head(s: &Stage, of: &str) -> String {
    s.world.git(&["rev-parse", of])
}

fn commit(s: &mut Stage, file: &str, body: &str, message: &str) {
    write(&s.world.project.join(file), body);
    s.world.git(&["add", file]);
    s.world.git(&["commit", "-qm", message]);
    reread(s);
}

fn lines(change: &[(usize, &str)]) -> String {
    (1..=60)
        .map(|i| match change.iter().find(|c| c.0 == i) {
            Some((_, text)) => format!("{text}\n"),
            None => format!("line {i}\n"),
        })
        .collect()
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    let bare = world.root.join("remote.git").display().to_string();
    let copy = world.root.join("other").display().to_string();
    world.git(&["init", "-q"]);
    write(&world.project.join("long.txt"), lines(&[]));
    world.git(&["add", "."]);
    world.git(&["commit", "-qm", "First light"]);
    world.git(&["init", "-q", "--bare", &bare]);
    world.git(&["remote", "add", "origin", &bare]);
    world.serve();
    let mut s = Stage::open(world, "remote");

    s.journey("push a branch for the first time", |s| {
        s.world.model.queue([text("Ready.")]);
        s.ask("get ready");
        s.click("header.section:git");
        s.until_named("git.more");
        more(s, "push");
        s.until_seen("the remote to have it", |s| {
            s.world
                .git(&["ls-remote", "origin"])
                .contains("refs/heads/main")
        });
        s.wait(400);
        s.shot("pushed");
        s.expect_text("Pushed main");
        s.world.git(&["clone", "-q", &bare, &copy]);
    });

    s.journey("push one commit", |s| {
        commit(s, "mine.txt", "mine\n", "Add mine");
        s.expect_text("\u{2191}1");
        s.shot("ahead");
        more(s, "push");
        let mine = head(s, "HEAD");
        s.until_seen("the remote to have it", |s| {
            s.world.git(&["ls-remote", "origin"]).contains(&mine)
        });
        s.wait(400);
        s.expect_no_text("\u{2191}1");
    });

    s.journey("fetch, then a pull that only moves forward", |s| {
        colleague(s, "theirs.txt", "theirs\n", "Add theirs");
        let before = head(s, "HEAD");
        more(s, "fetch");
        s.until_text("\u{2193}1");
        s.expect_toast("Fetched");
        s.shot("behind");
        s.same(head(s, "HEAD"), &before, "the branch after a fetch");
        more(s, "pull");
        s.until_seen("their file", |s| {
            s.world.project.join("theirs.txt").exists()
        });
        s.wait(400);
        s.shot("pulled");
        s.expect_no_text("\u{2193}1");
        s.same(
            head(s, "HEAD"),
            head(s, "origin/main"),
            "the branch after a pull",
        );
        // A second one has nothing to bring.
        more(s, "pull");
        s.wait(500);
        s.expect_text("Pulled");
    });

    s.journey("a push and a pull refused by diverging history", |s| {
        colleague(s, "theirs.txt", "theirs, again\n", "Change theirs");
        commit(s, "mine.txt", "mine, again\n", "Change mine");
        let (mine, theirs) = (head(s, "HEAD"), other(s, &["rev-parse", "HEAD"]));
        refused(s, "push", "push-refused");
        let there = s.world.git(&["ls-remote", "origin"]);
        s.check(
            there.contains(&theirs),
            "the remote lost the colleague's commit",
        );
        s.check(!there.contains(&mine), "the refused push went through");
        refused(s, "pull", "pull-refused");
        s.same(head(s, "HEAD"), &mine, "the branch after a refused pull");
        let state = s.world.git(&["status", "--porcelain"]);
        s.check(
            state.is_empty(),
            &format!("the refused pull left {state:?}"),
        );
        s.until_text("\u{2193}1");
        s.expect_text("\u{2191}1");
        // Rebased by hand, it goes through.
        s.world.git(&["pull", "-q", "--rebase"]);
        reread(s);
        more(s, "push");
        let mine = head(s, "HEAD");
        s.until_seen("the remote to have it", |s| {
            s.world.git(&["ls-remote", "origin"]).contains(&mine)
        });
        s.wait(400);
        s.expect_no_text("\u{2191}1");
    });

    s.journey("a push the remote's own hook refuses", |s| {
        let hook = s.world.root.join("remote.git/hooks/pre-receive");
        write(&hook, "#!/bin/sh\necho The herons are nesting\nexit 1\n");
        std::process::Command::new("/bin/chmod")
            .args(["755", &hook.display().to_string()])
            .status()
            .expect("chmod");
        commit(s, "late.txt", "late\n", "Add late");
        refused(s, "push", "hook-refused");
        s.expect_toast("The herons are nesting");
        let mine = head(s, "HEAD");
        let there = s.world.git(&["ls-remote", "origin"]);
        s.check(!there.contains(&mine), "the refused push went through");
        std::fs::remove_file(&hook).expect("the hook goes");
    });

    s.journey("a remote that is gone", |s| {
        s.world
            .git(&["remote", "set-url", "origin", "/nowhere/at/all.git"]);
        for item in ["fetch", "pull", "push"] {
            refused(s, item, &format!("{item}-gone"));
        }
        s.world.git(&["remote", "set-url", "origin", &bare]);
    });

    s.journey("stage, unstage and discard single hunks", |s| {
        let path = s.world.project.join("long.txt");
        let changed = lines(&[
            (3, "line three"),
            (30, "line thirty"),
            (55, "line fifty five"),
        ]);
        write(&path, &changed);
        reread(s);
        s.until_named("git.file:unstaged/long.txt");
        s.click("git.file:unstaged/long.txt");
        s.until_text("line three");
        s.shot("hunks");
        hunk(s, "line three", "Stage hunk");
        s.until_named("git.file:staged/long.txt");
        s.wait(300);
        let staged = s.world.git(&["diff", "--cached"]);
        s.check(
            staged.contains("+line three")
                && !staged.contains("thirty")
                && !staged.contains("fifty"),
            &format!("what is staged is {staged}"),
        );
        s.shot("one-staged");
        s.click("git.file:staged/long.txt");
        s.rest();
        hunk(s, "line three", "Unstage hunk");
        s.until_seen("nothing staged", |s| !s.has("git.file:staged/long.txt"));
        s.check(
            s.world.git(&["diff", "--cached"]).is_empty(),
            "something is still staged",
        );
        s.same(
            s.world.file("work/heron/long.txt"),
            &changed,
            "the file so far",
        );
        hunk(s, "line thirty", "Discard");
        s.until_named("confirm.confirm");
        s.shot("discard-hunk");
        s.expect_text("Discard this hunk?");
        s.click("confirm.cancel");
        s.wait(200);
        s.same(
            s.world.file("work/heron/long.txt"),
            &changed,
            "the file after Cancel",
        );
        hunk(s, "line thirty", "Discard");
        s.click("confirm.confirm");
        let left = lines(&[(3, "line three"), (55, "line fifty five")]);
        s.until_seen("the hunk to go", |s| {
            s.world.file("work/heron/long.txt") == left
        });
        s.wait(400);
        s.shot("two-left");
        s.expect_no_text("line thirty");
        s.expect_text("line three");
    });
    s
}

/// Presses a button of the hunk that shows a line: the last one painted above it.
pub fn hunk(s: &mut Stage, line: &str, button: &str) {
    s.until_text(line);
    let painted = s.lines();
    let y = painted
        .iter()
        .find(|l| l.0.contains(line))
        .map(|l| l.1.y)
        .expect("the line");
    // The buttons show while the pointer is on the hunk.
    let head = painted
        .iter()
        .filter(|l| l.0.contains("@@") && l.1.y < y)
        .max_by(|a, b| a.1.y.partial_cmp(&b.1.y).expect("a place"))
        .map(|l| l.1)
        .expect("the hunk's head");
    s.point_at(head);
    s.rest();
    let at = s
        .lines()
        .iter()
        .filter(|l| l.0.trim() == button && l.1.y < y)
        .max_by(|a, b| a.1.y.partial_cmp(&b.1.y).expect("a place"))
        .map(|l| gpui::point(l.1.x + l.2 / 2.0, l.1.y - gpui::px(4.0)))
        .unwrap_or_else(|| panic!("no {button:?} above {line:?}"));
    s.press_at(at, gpui::MouseButton::Left);
    s.rest();
}
