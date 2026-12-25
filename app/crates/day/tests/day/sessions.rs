//! Many conversations: finding, renaming and deleting them, two projects, and
//! two replies arriving at once.

use client::TranscriptItem as Item;
use serde_json::json;

use crate::model::{call, reply, text};
use crate::stage::Stage;
use crate::world::World;

fn titled(s: &mut Stage, title: &str) -> String {
    let found = s.read(|s, cx| {
        let app = s.app.read(cx);
        app.sessions
            .values()
            .flatten()
            .find(|x| x.title == title)
            .map(|x| x.id.clone())
    });
    found.unwrap_or_else(|| panic!("no session is titled {title:?}\n{}", s.describe()))
}

fn open(s: &mut Stage, title: &str) {
    let id = titled(s, title);
    s.click(&format!("sidebar.session:{id}"));
    s.until("the session opens", move |s, cx| {
        let s = s.session.read(cx);
        s.id == id && !s.items.is_empty()
    });
    s.rest();
}

fn start(s: &mut Stage, words: &str, title: &str) {
    s.click("sidebar.new_session");
    s.world.model.title(words, title);
    s.world
        .model
        .queue([text(&format!("Answer about {title}."))]);
    s.ask(words);
    s.until_text(title);
}

pub fn play(mut world: World) -> Stage {
    let other = world.root.join("work/swift");
    std::fs::create_dir_all(&other).expect("a folder");
    world.configure(json!({"projects": [world.project, other]}));
    world.serve();
    let mut s = Stage::open(world, "sessions");
    let other = other.display().to_string();

    s.journey("several sessions and moving between them", |s| {
        start(s, "talk of reeds", "Reeds");
        start(s, "talk of ponds", "Ponds");
        start(s, "talk of fish", "Fish");
        s.shot("three");
        open(s, "Reeds");
        s.expect_text("Answer about Reeds.");
        s.expect_no_text("Answer about Fish.");
    });

    s.journey("a session in the second project", |s| {
        s.click(&format!("sidebar.project:{other}"));
        s.rest();
        s.world.model.title("talk of wings", "Wings");
        s.world.model.queue([
            call("bash", json!({"command": "pwd"})),
            text("In the other folder."),
        ]);
        s.ask("talk of wings");
        s.check(
            s.world.model.last().contains("work/swift\\n"),
            "the command ran in the wrong folder",
        );
        s.shot("second-project");
        let of = other.clone();
        let count = s.read(|s, cx| s.app.read(cx).sessions_of(&of).len());
        s.same(count, 1, "sessions in the second project");
    });

    s.journey("search", |s| {
        s.key("cmd-k");
        s.until_named("sidebar.search_field");
        s.write("pon");
        s.shot("search");
        let shown = s
            .names()
            .iter()
            .filter(|(n, _)| n.starts_with("sidebar.session:"))
            .count();
        s.same(shown, 1, "matches for pon");
        s.click("sidebar.session:*");
        s.until_text("Answer about Ponds.");
        s.click("sidebar.search_close");
        let shown = s
            .names()
            .iter()
            .filter(|(n, _)| n.starts_with("sidebar.session:"))
            .count();
        s.same(shown, 4, "sessions after the search");
    });

    s.journey("rename", |s| {
        let id = titled(s, "Ponds");
        s.hover(&format!("sidebar.session:{id}"));
        s.click(&format!("sidebar.session_menu:{id}"));
        s.shot("menu");
        s.click("menu.item:rename");
        s.key("cmd-a");
        s.write("Deep ponds");
        s.key("enter");
        s.until("the new title", |s, cx| {
            s.app
                .read(cx)
                .sessions
                .values()
                .flatten()
                .any(|x| x.title == "Deep ponds")
        });
        s.wait(300);
        s.expect_text("Deep ponds");
        s.shot("renamed");
        s.hover(&format!("sidebar.session:{id}"));
        s.click(&format!("sidebar.session_menu:{id}"));
        s.click("menu.item:rename");
        s.write("not this");
        s.key("escape");
        s.wait(300);
        s.expect_text("Deep ponds");
        s.expect_no_text("not this");
    });

    s.journey("two replies at once", |s| {
        let words = |what: &str| (0..50).map(|i| format!("{what}{i} ")).collect::<String>();
        s.world.model.queue([
            reply()
                .when("stream the first")
                .text("First begins. ")
                .hold("both")
                .slow(&words("a"), 1500),
            reply()
                .when("stream the second")
                .text("Second begins. ")
                .hold("both")
                .slow(&words("b"), 1500),
        ]);
        open(s, "Reeds");
        s.say("stream the first");
        s.until_text("First begins.");
        open(s, "Fish");
        s.say("stream the second");
        s.until_text("Second begins.");
        s.world.model.open("both");
        s.wait(400);
        s.shot("both");
        open(s, "Reeds");
        s.wait(300);
        s.shot("first");
        open(s, "Fish");
        s.idle();
        let id = titled(s, "Reeds");
        s.until("the first one ends", move |s, cx| {
            !s.app.read(cx).states.contains_key(&id)
        });
        s.agree();
        open(s, "Reeds");
        s.idle();
        let whole = |s: &mut Stage, what: &str| {
            let want = words(what);
            s.items()
                .iter()
                .any(|i| matches!(i, Item::Assistant(a) if a.text.contains(want.trim_end())))
        };
        let first = whole(s, "a");
        s.check(first, "the first reply is not whole");
        s.expect_no_text("b49");
        open(s, "Fish");
        let second = whole(s, "b");
        s.check(second, "the second reply is not whole");
    });

    s.journey("a turn that ends elsewhere is marked", |s| {
        open(s, "Reeds");
        s.world
            .model
            .queue([reply().text("Slow one. ").hold("mark").text("Over.")]);
        s.say("while I am away");
        s.until_text("Slow one.");
        open(s, "Fish");
        s.world.model.open("mark");
        let id = titled(s, "Reeds");
        let marked = id.clone();
        s.until("the mark", move |s, cx| {
            s.app.read(cx).finished.contains(&marked)
        });
        s.shot("marked");
        open(s, "Reeds");
        s.expect_text("Over.");
        let left = s.read(|s, cx| s.app.read(cx).finished.contains(&id));
        s.check(!left, "the mark stays after a visit");
    });

    s.journey("delete", |s| {
        let id = titled(s, "Fish");
        s.hover(&format!("sidebar.session:{id}"));
        s.click(&format!("sidebar.session_menu:{id}"));
        s.click_text("Delete");
        s.until_named("confirm.confirm");
        s.shot("delete");
        s.click("confirm.cancel");
        s.check(!s.world.log(&id).is_empty(), "Cancel deleted the session");
        s.hover(&format!("sidebar.session:{id}"));
        s.click(&format!("sidebar.session_menu:{id}"));
        s.click_text("Delete");
        s.click("confirm.confirm");
        s.until_seen("the row goes", |s| !s.has(&format!("sidebar.session:{id}")));
        s.wait(300);
        s.check(s.world.log(&id).is_empty(), "the log is still on disk");
        open(s, "Reeds");
        let id = titled(s, "Reeds");
        s.hover(&format!("sidebar.session:{id}"));
        s.click(&format!("sidebar.session_menu:{id}"));
        s.click_text("Delete");
        s.click("confirm.confirm");
        s.wait(500);
        s.shot("deleted-open");
        s.check(
            s.world.log(&id).is_empty(),
            "the open session's log is still on disk",
        );
        s.expect_no_text("Answer about Reeds.");
    });

    s.journey("drag a project above another", |s| {
        let mine = s.world.project.display().to_string();
        let at = |s: &mut Stage, path: &str| {
            s.find(&format!("sidebar.project:{path}"))
                .expect("a project row")
                .1
        };
        let (from, to) = (at(s, &other), at(s, &mine));
        s.drag(
            from.center(),
            gpui::point(to.center().x, to.top() + gpui::px(4.0)),
        );
        s.wait(300);
        s.shot("reordered");
        let first = s.read(|s, cx| s.app.read(cx).projects.first().cloned());
        s.same(
            first.map(|p| p.name == "swift"),
            Some(true),
            "whether swift is first",
        );
        s.reopen();
        let (a, b) = (at(s, &other), at(s, &mine));
        s.check(a.top() < b.top(), "the order was not kept over a restart");
    });

    s.journey("fold a project, and remove one", |s| {
        open(s, "Deep ponds");
        let mine = s.world.project.display().to_string();
        s.click(&format!("sidebar.project:{mine}"));
        s.rest();
        s.expect_no_text("Answer about Fish.");
        s.reopen();
        s.shot("folded");
        let folded = s.read(|s, cx| s.prefs.read(cx).folded_projects.contains(&mine));
        s.check(folded, "the fold was not kept");
        s.hover(&format!("sidebar.project:{other}"));
        s.click(&format!("sidebar.project_menu:{other}"));
        s.click_text("Remove");
        s.until_named("confirm.confirm");
        s.expect_text("Its 1 conversation is deleted.");
        s.shot("remove");
        s.click("confirm.confirm");
        s.until("one project is left", |s, cx| {
            s.app.read(cx).projects.len() == 1
        });
        s.check(
            std::path::Path::new(&other).exists(),
            "the folder itself was removed",
        );
        s.wait(300);
    });
    s
}
