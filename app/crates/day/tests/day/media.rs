//! A video, a PDF and text sent to a model that reads them, opened and read
//! again after a restart, and a search in the middle of a turn.

use std::path::{Path, PathBuf};

use client::TranscriptItem as Item;
use serde_json::{Value, json};

use crate::model::{call, text};
use crate::stage::Stage;
use crate::world::{MAIN, World, write};

fn sample(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../client/scenarios/media");
    std::fs::read(path.join(name)).expect("a sample file")
}

/// The base64 of the first bytes, as a request would hold them.
fn start(bytes: &[u8]) -> String {
    const SET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    bytes[..60]
        .chunks(3)
        .flat_map(|c| {
            let n = u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2]);
            [18, 12, 6, 0].map(|by| SET[(n >> by & 63) as usize] as char)
        })
        .collect()
}

fn attached(s: &mut Stage) -> Vec<(String, String)> {
    let items = s.items();
    items
        .iter()
        .filter_map(|i| match i {
            Item::User(u) => Some(&u.files),
            _ => None,
        })
        .flatten()
        .map(|f| {
            let name = f.path.rsplit('/').next().unwrap_or_default();
            (name.to_owned(), format!("{:?}", f.kind))
        })
        .collect()
}

/// Opens each attachment from the panel and looks at it.
fn look(s: &mut Stage, when: &str) {
    s.click("header.section:attachments");
    if !s.has("attachments.tile:*") {
        s.click("header.section:attachments");
    }
    s.until_named("attachments.tile:*");
    s.wait(1200);
    s.shot(&format!("{when}-tiles"));
    for (name, words) in [
        ("clip.mp4", "0:0"),
        ("report.pdf", ""),
        ("story.md", "Once a heron"),
        ("notes.txt", "Herons wade"),
    ] {
        s.click_text(name);
        s.wait(1500);
        s.shot(&format!("{when}-{name}"));
        s.expect_no_text("could not be opened");
        s.expect_no_text("could not be read");
        if !words.is_empty() {
            s.expect_text(words);
        }
        let playing = s.has("attachments.play");
        s.same(
            playing,
            name == "clip.mp4",
            &format!("a Play button on {name}"),
        );
        s.key("escape");
        s.until_named("attachments.tile:*");
    }
    s.click("header.section:attachments");
}

pub fn play(mut world: World) -> Stage {
    let url = world.model.url.clone();
    world.configure(json!({
        "agents": [{"id": MAIN, "name": "Main", "enabled": true, "url": format!("{url}/basalt"),
            "key": "sk-day", "protocol": "basalt", "model": "test-model", "concurrency": 4, "calls": []}],
        "search": {"provider": "exa", "paused": false, "max_hits": 5, "max_chars": 8000, "timeout_s": 5,
            "providers": [{"name": "exa", "url": url, "key": "exa-fake"}]},
    }));
    let outside = world.root.join("outside");
    write(&outside.join("clip.mp4"), sample("clip.mp4"));
    write(&outside.join("report.pdf"), sample("report.pdf"));
    write(&outside.join("story.md"), "# Story\n\nOnce a heron.\n");
    write(&outside.join("notes.txt"), "Herons wade.\n");
    world.serve();
    let mut s = Stage::open(world, "media");
    let kinds = [
        ("clip.mp4", "Video"),
        ("report.pdf", "Document"),
        ("story.md", "Text"),
        ("notes.txt", "Text"),
    ];

    s.journey("a video, a PDF and two texts sent and opened", |s| {
        // The properties of the model are read by the first message.
        s.world.model.queue([text("Ready.")]);
        s.ask("get ready");
        let files: Vec<PathBuf> = kinds.iter().map(|k| outside.join(k.0)).collect();
        for file in &files {
            s.drop_files("composer.input", &[file]);
        }
        s.wait(800);
        s.shot("tiles");
        s.world.model.queue([text("I saw all four.")]);
        s.ask("look at these four");
        s.shot("sent");
        let last = s.world.model.last();
        for (name, words) in [
            ("the video", start(&sample("clip.mp4"))),
            ("the PDF", start(&sample("report.pdf"))),
            ("the markdown", "Once a heron.".into()),
            ("the text", "Herons wade.".into()),
        ] {
            s.check(
                last.contains(&words),
                &format!("{name} did not reach the model"),
            );
        }
        let got = attached(s);
        s.same(got, kinds, "the files on the message");
        look(s, "first");
    });

    s.journey("all of them again after a restart", |s| {
        // The copies that were sent are the server's own.
        std::fs::remove_dir_all(&outside).expect("the originals go");
        s.quit();
        s.world.signal("TERM");
        s.world.serve();
        s.reopen();
        s.until("the conversation is back", |s, cx| {
            !s.session.read(cx).items.is_empty()
        });
        let got = attached(s);
        s.same(got, kinds, "the files on the message");
        look(s, "again");
        s.world.model.queue([text("Still have them.")]);
        s.ask("still there");
        let sent = s.world.model.last().contains(&start(&sample("report.pdf")));
        s.check(sent, "the PDF is not sent with a later turn");
    });

    s.journey("a search in the middle of a turn", |s| {
        s.world.model.queue([
            call("web_search", json!({"query": "how herons wade"})),
            text("They wade, says [Heron facts](https://example.test/heron)."),
        ]);
        s.ask("search for it");
        s.shot("searched");
        s.expect_text("They wade, says");
        let last = s.world.model.last();
        s.check(
            last.contains("Herons wade.") && last.contains("https://example.test/heron"),
            "what was found did not reach the model",
        );
        s.click("transcript.fold:**");
        s.expect_text("how herons wade");
        s.shot("search-step");
        s.click_text("how herons wade");
        s.rest();
        s.shot("search-open");
        s.expect_text("Heron facts");
    });

    s.journey("a search that fails, and one turned off", |s| {
        s.world.model.refuse_search(true);
        s.world.model.queue([
            call("web_search", json!({"query": "herons at night"})),
            text("The search did not work."),
        ]);
        s.ask("search again");
        s.expect_text("The search did not work.");
        s.shot("search-failed");
        s.world.model.refuse_search(false);
        s.click("composer.add");
        s.click("popover.item:web_search");
        s.shot("search-off");
        s.key("escape");
        s.world.model.queue([text("No search now.")]);
        s.ask("without it");
        let body: Value = serde_json::from_str(&s.world.model.last()).unwrap_or_default();
        let tools = body["tools"].to_string();
        s.check(tools.contains("\"bash\""), "the model was offered no tools");
        let offered = tools.contains("\"web_search\"");
        s.check(
            !offered,
            "a search turned off is still offered to the model",
        );
    });
    s
}
