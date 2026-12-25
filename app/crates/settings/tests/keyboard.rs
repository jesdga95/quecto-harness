//! The dialogs without a pointer: where focus goes, the Tab order, and what
//! Enter and Space do.

mod common;

use common::{Run, start};
use gpui::{FocusHandle, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext};
use state::app::AppData;

type Open = fn(&mut AppData);

const DIALOGS: [(&str, Open); 4] = [
    ("settings", |a| a.settings_at = "general".into()),
    ("agents", |a| a.agents_open = true),
    ("mcp", |a| a.mcp_open = true),
    ("routines", |a| a.routines_open = true),
];

impl Run<'_> {
    fn focused(&mut self) -> Option<FocusHandle> {
        self.cx.update(|window, cx| window.focused(cx))
    }

    fn focus_opener(&mut self) {
        let opener = self.opener.clone();
        self.cx.update(|window, cx| window.focus(&opener, cx));
        self.settle();
    }

    /// Enter or Space on the focused control, which acts on the release.
    fn activate(&mut self, key: &'static str) {
        let keystroke = Keystroke::parse(key).expect("a key");
        self.cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        self.cx.simulate_event(KeyUpEvent { keystroke });
        self.settle();
    }

    /// The controls Tab reaches, until it is back at the first.
    fn cycle(&mut self, keys: &str, name: &str) -> Vec<FocusHandle> {
        let mut seen: Vec<FocusHandle> = Vec::new();
        for _ in 0..200 {
            self.press(keys);
            let now = self.focused().unwrap_or_else(|| panic!("{name}: no focus"));
            assert!(now != self.opener, "{name}: {keys} left the dialog");
            if seen.first() == Some(&now) {
                return seen;
            }
            assert!(
                !seen.contains(&now),
                "{name}: {keys} does not wrap to its start"
            );
            seen.push(now);
        }
        panic!("{name}: {keys} never wraps");
    }
}

#[gpui::test]
fn focus_moves_in_and_back_to_the_opener(cx: &mut TestAppContext) {
    let mut run = start(cx);
    for (name, open) in DIALOGS {
        run.focus_opener();
        run.open(open);
        assert!(
            run.focused() != Some(run.opener.clone()),
            "{name}: focus stayed out"
        );
        run.press("escape");
        assert!(
            run.focused() == Some(run.opener.clone()),
            "{name}: focus not returned"
        );
    }
}

#[gpui::test]
fn tab_wraps_inside_and_shift_tab_reverses_it(cx: &mut TestAppContext) {
    let mut run = start(cx);
    for (name, open) in DIALOGS {
        run.focus_opener();
        run.open(open);
        let forward = run.cycle("tab", name);
        let mut back = run.cycle("shift-tab", name);
        back.reverse();
        assert_eq!(forward.len(), back.len(), "{name}");
        let at = back
            .iter()
            .position(|h| *h == forward[0])
            .expect("the first");
        back.rotate_left(at);
        assert!(forward == back, "{name}: Shift+Tab is another order");
        println!("{name}: {} stops", forward.len());
        run.press("escape");
    }
}

#[gpui::test]
fn tab_goes_from_a_field_to_the_next(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.mcp_open = true);
    run.click("mcp.add");
    run.type_in("mcp.name", "new");
    run.press("tab");
    run.press("tab");
    run.cx.simulate_input("uvx");
    run.settle();
    run.press("tab");
    run.cx.simulate_input("one");
    run.press("tab");
    run.click("mcp.save");
    let writes = run.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    let new = &writes[0].2["servers"][1];
    assert_eq!(new["name"], "new");
    println!("{new}");
}

#[gpui::test]
fn enter_and_space_press_a_row_of_the_list(cx: &mut TestAppContext) {
    for key in ["enter", "space"] {
        let mut run = start(cx);
        run.open(|a| a.settings_at = "general".into());
        run.click("settings.pane:general");
        run.press("tab");
        run.activate(key);
        assert!(run.shown("memory.add"), "{key}");
        run.press("escape");
    }
}

#[gpui::test]
fn escape_closes_a_select_before_the_dialog(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.routines_open = true);
    run.click("routines.add");
    // The draft is changed, so an Escape that reached the dialog would ask.
    run.type_in("routines.name", "Name");
    run.type_in("routines.prompt", "Look");
    run.press("tab");
    let trigger = run.focused();
    run.activate("enter");
    run.press("escape");
    assert!(!run.shown("confirm.confirm"));
    assert!(run.shown("routines.name"));
    assert!(run.focused() == trigger);
    run.press("escape");
    assert!(run.shown("confirm.confirm"));
}

#[gpui::test]
fn space_and_enter_flip_a_switch(cx: &mut TestAppContext) {
    for key in ["space", "enter"] {
        let found = (1..14).find(|&stops| {
            let mut run = start(cx);
            run.open(|a| a.mcp_open = true);
            run.click("mcp.add");
            run.type_in("mcp.name", "new");
            run.type_in("mcp.command", "uvx");
            run.click("mcp.name");
            for _ in 0..stops {
                run.press("tab");
            }
            run.activate(key);
            if !run.shown("mcp.save") {
                return false;
            }
            run.click("mcp.save");
            run.writes().last().is_some_and(|w| {
                let new = &w.2["servers"][1];
                new["read_only"] == true || new["enabled"] == false
            })
        });
        assert!(found.is_some(), "{key} flipped no switch");
    }
}
