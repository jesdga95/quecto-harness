//! Clicks every place in a markdown preview and records what left the app,
//! what was asked of the server and what was copied, in a headless window.

use std::{collections::BTreeSet, path::Path, time::Duration};

use client::mock::{Mock, Scenario};
use dock::{Dock, Panels};
use gpui::{ClipboardItem, Modifiers, TestAppContext, VisualTestContext, point, px};
use state::Store;

const DOCUMENT: &str = "[web](https://example.com/page)\n\n\
    [file](internal/hub.go)\n\n\
    [near](./docs/notes.md)\n\n\
    [bad](javascript:alert(1)) [data](data:text/html,x) [disk](file:///etc/passwd.bin) [top](#top)\n\n\
    ```rust\nfn copied() {}\n```\n";

/// The scenario with its preview's markdown replaced by [`DOCUMENT`].
fn scenario(name: &str, shown: &str) -> Scenario {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../client/scenarios")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(from).expect("the scenario");
    let new = serde_json::Value::from(DOCUMENT).to_string();
    let old = serde_json::Value::from(shown).to_string();
    assert!(text.contains(&old), "{name} holds its markdown");
    let to = std::env::temp_dir().join(format!("quecto-links-{}-{name}.json", std::process::id()));
    std::fs::write(&to, text.replace(&old, &new)).expect("a copy");
    let scenario = Scenario::load(&to).expect("the copy loads");
    std::fs::remove_file(to).ok();
    scenario
}

#[derive(Default)]
struct Seen {
    urls: BTreeSet<String>,
    files: BTreeSet<String>,
    copied: BTreeSet<String>,
}

fn settle(mock: &Mock, cx: &mut VisualTestContext) {
    for _ in 0..10 {
        mock.advance(50);
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }
}

fn scan(
    cx: &mut TestAppContext,
    scenario: Scenario,
    show: impl Fn(&Store, &mut gpui::App),
) -> Seen {
    let (mock, client) = Mock::open(&scenario);
    cx.executor().allow_parking();
    let store = cx.update(|cx| {
        shell::init(cx).expect("the theme loads");
        text::init(cx).expect("the faces load");
        let store = Store::new(client, None, cx);
        cx.set_global(store.clone());
        store
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panels = Panels {
            context: None,
            agents: None,
            processes: None,
        };
        let dock = Dock::new(panels, window, cx);
        store.init(cx);
        dock
    });
    settle(&mock, cx);
    cx.update(|_, cx| show(&store, cx));
    settle(&mock, cx);
    let area = cx.debug_bounds("dock.prose").expect("the preview is drawn");

    let mut seen = Seen::default();
    let asked = |mock: &Mock| -> Vec<String> {
        let requests = mock.requests().into_iter();
        requests
            .filter_map(|r| {
                r.1.split_once("/file?path=")
                    .map(|p| p.1.replace("%2F", "/"))
            })
            .collect()
    };
    let before = asked(&mock).len();
    // The links sit at the left and the copy button at the right.
    let left = (26..260).step_by(9).map(|x| area.left() + px(x as f32));
    let right = (30..70).step_by(8).map(|x| area.right() - px(x as f32));
    let across: Vec<_> = left.chain(right).collect();
    let mut y = area.top() + px(4.0);
    while y < area.bottom() {
        for &x in &across {
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            cx.simulate_click(point(x, y), Modifiers::default());
            cx.run_until_parked();
            seen.urls.extend(cx.opened_url());
            let copied = cx.read_from_clipboard().and_then(|c| c.text());
            seen.copied.extend(copied.filter(|c| !c.is_empty()));
            if cx.debug_bounds("dock.prose").is_none()
                || asked(&mock).len() > before + seen.files.len()
            {
                settle(&mock, cx);
                seen.files.extend(asked(&mock).into_iter().skip(before));
                cx.update(|_, cx| show(&store, cx));
                settle(&mock, cx);
            }
        }
        y += px(7.0);
    }
    settle(&mock, cx);
    seen.files.extend(asked(&mock).into_iter().skip(before));
    assert!(cx.opened_path().is_none(), "nothing opens a path on disk");
    seen
}

fn check(seen: Seen, shown: &str) {
    assert_eq!(
        seen.urls.into_iter().collect::<Vec<_>>(),
        ["https://example.com/page"]
    );
    let mut files: Vec<String> = seen.files.into_iter().filter(|f| f != shown).collect();
    files.sort();
    assert_eq!(files, ["docs/notes.md", "internal/hub.go"]);
    assert_eq!(
        seen.copied.into_iter().collect::<Vec<_>>(),
        ["fn copied() {}"]
    );
}

#[gpui::test]
fn links_in_a_file_preview(cx: &mut TestAppContext) {
    let scenario = scenario(
        "parity_files_markdown_preview",
        "# Quecto\n\nA small agent.\n\n- Reads\n- Writes\n",
    );
    let seen = scan(cx, scenario, |store, cx| {
        store.open_file("README.md", 0, cx)
    });
    check(seen, "README.md");
}

#[gpui::test]
fn links_in_an_attachment_preview(cx: &mut TestAppContext) {
    let scenario = scenario(
        "parity_attachments_markdown",
        "# Notes\n\nThe hub keeps one channel per session.\n\n- Subscribe\n- Publish\n",
    );
    let seen = scan(cx, scenario, |store, cx| {
        store.open_attachment("u1:3".into(), cx)
    });
    check(seen, "README.md");
}
