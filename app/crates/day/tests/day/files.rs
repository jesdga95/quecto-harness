//! What goes in with a message, and what the model leaves behind: pictures,
//! pasted text, dropped files, the file browser and artifacts.

use gpui::ClipboardItem;
use serde_json::json;

use crate::model::{call, reply, text};
use crate::stage::Stage;
use crate::world::{World, write};

fn picture() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(64, 48, |x, y| {
        image::Rgba([x as u8 * 4, y as u8 * 5, 90, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("a picture");
    out.into_inner()
}

pub fn play(mut world: World) -> Stage {
    world.configure(json!({}));
    write(
        &world.project.join("docs/guide.md"),
        "# Guide\n\nWade slowly.\n",
    );
    write(
        &world.project.join("src/heron.rs"),
        "pub fn heron() -> u32 {\n    2\n}\n",
    );
    write(&world.project.join("photo.png"), picture());
    write(
        &world.root.join("outside/facts.txt"),
        "Herons sleep standing.\n",
    );
    write(&world.root.join("outside/two words.txt"), "Two words.\n");
    write(&world.root.join("outside/shot.png"), picture());
    world.serve();
    let mut s = Stage::open(world, "files");

    s.journey("attach by the dialog, by dropping and by pasting", |s| {
        let outside = s.world.root.join("outside");
        let (facts, words, shot) = (
            outside.join("facts.txt"),
            outside.join("two words.txt"),
            outside.join("shot.png"),
        );
        s.world.model.title("look at these", "Looking at files");
        s.world.pick(&[&facts, &words]);
        s.click("composer.add");
        s.shot("add-menu");
        s.click("popover.item:attach");
        s.until_named(&format!("composer.attachment:{}", facts.display()));
        s.drop_files("composer.input", &[&shot]);
        s.until_named(&format!("composer.attachment:{}", shot.display()));
        s.click("composer.input");
        s.paste(ClipboardItem::new_string("heron ".repeat(700)));
        s.wait(600);
        s.shot("tiles");
        s.click(&format!("composer.attachment_remove:{}", words.display()));
        s.wait(200);
        s.world.model.queue([text("I have seen them.")]);
        s.ask("look at these");
        s.shot("sent");
        s.expect_text("I have seen them.");
        let last = s.world.model.last();
        s.check(
            last.contains("Herons sleep standing."),
            "the picked file did not reach the model",
        );
        s.check(
            last.contains("heron heron heron") && last.contains("Pasted text"),
            "the pasted text did not reach the model",
        );
        s.check(
            last.contains("data:image/png;base64"),
            "the picture did not reach the model",
        );
        s.check(
            !last.contains("Two words."),
            "a removed file reached the model",
        );
    });

    s.journey("look at the attachments", |s| {
        s.click("header.section:attachments");
        s.until_named("attachments.tile:*");
        s.shot("grid");
        s.click_text("shot.png");
        s.wait(500);
        s.right_click("attachment.body");
        s.shot("attachment-menu");
        s.expect_text("Open externally");
        let copied = s.copies_a_png("Copy image");
        s.check(copied, "the attached picture was not copied");
        s.key("escape");
        s.until_named("attachments.tile:*");
        s.expect_text("facts.txt");
        s.click("attachments.tile:*");
        s.wait(500);
        s.shot("one");
        s.key("escape");
        s.until_named("attachments.tile:*");
    });

    s.journey("name a file with @", |s| {
        s.click("composer.input");
        s.write("read @guide");
        s.until_named("composer.mention:*");
        s.shot("mention");
        s.key("tab");
        s.world.model.queue([text("Read the guide.")]);
        let before = s.world.model.asked();
        s.key("enter");
        s.until_seen("the model is asked", |s| s.world.model.asked() > before);
        s.idle();
        s.check(
            s.world.model.last().contains("docs/guide.md"),
            "the file's path did not reach the model",
        );
    });

    s.journey("browse and open files", |s| {
        s.click("header.section:files");
        s.until_named("dock.entry:src");
        s.shot("root");
        s.click("dock.entry:src");
        s.until_named("dock.entry:src/heron.rs");
        s.click("dock.entry:src/heron.rs");
        s.until_text("pub fn heron");
        s.shot("code");
        s.click("dock.crumb:");
        s.until_named("dock.entry:docs");
        s.click("dock.entry:photo.png");
        s.wait(500);
        s.shot("photo");
        s.click("dock.crumb:");
        s.click("dock.entry:docs");
        s.until_named("dock.entry:docs/guide.md");
        s.click("dock.entry:docs/guide.md");
        s.until_text("Wade slowly.");
        s.expect_no_text("# Guide");
        s.click("dock.view_toggle");
        s.expect_text("# Guide");
        s.shot("source");
        s.click("dock.view_toggle");
    });

    s.journey("a file changed under the panel", |s| {
        s.world.model.queue([
            call("read", json!({"path": "docs/guide.md"})),
            call("edit", json!({"path": "docs/guide.md", "edits": [{"old_string": "slowly", "new_string": "very slowly"}]})),
            text("Changed it."),
        ]);
        s.ask("change the guide");
        s.check(s.world.file("work/heron/docs/guide.md").contains("very slowly"), "the edit was not made");
        s.expect_text("Wade very slowly.");
        s.shot("changed");
    });

    s.journey("artifacts the session wrote", |s| {
        s.world.model.queue([
            reply()
                .call("write", json!({"path": "out/page.html", "content": "<!doctype html><h1>Heron page</h1>"}))
                .call("write", json!({"path": "out/heron.svg", "content": "<svg xmlns='http://www.w3.org/2000/svg' width='80' height='60'><rect width='80' height='60' fill='teal'/></svg>"}))
                .call("write", json!({"path": "out/story.md", "content": "# Story\n\nOnce a heron.\n"})),
            text("Three files: `out/story.md`, `out/heron.svg` and `out/page.html`."),
        ]);
        s.ask("write three files");
        s.wait(500);
        s.shot("written");
        for (name, what) in [("story.md", "Once a heron."), ("heron.svg", ""), ("page.html", "")] {
            s.click_text(name);
            s.wait(400);
            s.shot(name);
            if name == "heron.svg" {
                s.right_click("dock.drawing");
                s.shot("drawing-menu");
                s.expect_text("Show in folder");
                let copied = s.copies_a_png("Copy image");
                s.check(copied, "the drawing was not copied as a PNG");
            }
            if !what.is_empty() {
                s.expect_text(what);
            }
        }
        s.click("header.section:files");
        s.click_text("story.md");
        s.wait(300);
        s.expect_text("Once a heron.");
    });

    s.journey("a link that names only the end of a written path", |s| {
        s.world.model.queue([
            reply()
                .call(
                    "write",
                    json!({"path": "a/b/hub.go", "content": "package hub // the first\n\nfunc Third() {}\n\nvar last = 5\n"}),
                )
                .call(
                    "write",
                    json!({"path": "a/b/wing.go", "content": "package wing // a full path\n"}),
                ),
            text("One file:\n\n`hub.go`\n\nand another:\n\n`a/b/wing.go`"),
        ]);
        s.ask("write the hub");
        s.click_text("hub.go");
        s.until_text("the first");
        s.shot("tail-link");
        s.click_text("wing.go");
        s.until_text("a full path");
        s.world.model.queue([text("Look at the third line:\n\n`hub.go:3`")]);
        s.ask("which line");
        s.click_text("hub.go");
        s.until_text("func Third");
        s.rest();
        s.shot("line-link");
        // A subagent's reply names what this conversation wrote.
        s.world.model.queue([
            call("subagent", json!({"agent": "Helper", "title": "Look at the hub", "task": "TASK-HUB look", "wait": true})),
            text("Helper says:\n\n`hub.go`").when(":\\n\\nTASK-HUB"),
            text("The helper looked."),
        ]);
        s.ask("have it looked at");
        s.click("header.section:agents");
        s.until_text("Helper says:");
        s.shot("run-reply");
        s.click_text("hub.go");
        s.until_text("func Third");
        s.shot("run-link");
        // With two written files that end in it, the path is taken as given.
        write(
            &s.world.project.join("hub.go"),
            "package hub // the one at the top\n",
        );
        s.world.model.queue([
            call(
                "write",
                json!({"path": "c/hub.go", "content": "package hub // the second\n"}),
            ),
            text("Now there are two:\n\n`hub.go`"),
        ]);
        s.ask("write another hub");
        // The panel's own path would be the last place with the name.
        s.click("header.section:files");
        s.wait(300);
        s.click_text("hub.go");
        s.until_text("the one at the top");
        s.shot("ambiguous-link");
    });

    s.journey("show a file in Finder", |s| {
        s.click("header.section:files");
        s.click("header.section:files");
        if s.has("dock.crumb:") {
            s.click("dock.crumb:");
        }
        s.shot("before-menu");
        s.right_click("dock.entry:photo.png");
        s.shot("menu");
        s.click_text("Show in folder");
        s.until_seen("the desktop is asked", |s| {
            let asked = s.world.desktop();
            asked.contains("open -R") && asked.contains("photo.png")
        });
    });

    s.journey("a file dropped right after typing", |s| {
        let facts = s.world.root.join("outside/facts.txt");
        s.click("composer.input");
        s.write("see this");
        s.drop_files("composer.input", &[&facts]);
        s.shot("dropped-after-typing");
        let tile = format!("composer.attachment:{}", facts.display());
        let there = s.has(&tile);
        s.check(there, "the dropped file was ignored");
        s.world.model.queue([text("Seen.")]);
        let before = s.world.model.asked();
        s.key("enter");
        s.until_seen("the model is asked", |s| s.world.model.asked() > before);
        s.idle();
    });
    s
}
