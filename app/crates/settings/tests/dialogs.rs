//! The dialogs driven by clicks and keys against the mock harness, checking
//! what each one writes.

mod common;

use common::start;
use gpui::TestAppContext;
use serde_json::json;
use settings::AgentPanel;

#[gpui::test]
fn settings_writes_only_what_changed(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.settings_at = "general".into());
    run.click("settings.save");
    assert_eq!(run.writes(), []);
    run.type_in("settings.field:shell", "x");
    run.click("settings.save");
    let writes = run.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(
        (writes[0].0.as_str(), writes[0].1.as_str()),
        ("PUT", "/api/config")
    );
    let body = writes[0].2.as_object().expect("an object");
    assert_eq!(body.keys().collect::<Vec<_>>(), ["shell"]);
}

#[gpui::test]
fn escape_asks_before_dropping_a_draft(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.settings_at = "general".into());
    run.type_in("settings.field:shell", "x");
    run.press("escape");
    assert!(run.shown("confirm.confirm"));
    run.press("escape");
    assert!(!run.shown("confirm.confirm"));
    assert!(run.shown("settings.field:shell"));
    run.press("escape");
    run.click("confirm.confirm");
    assert!(!run.shown("settings.field:shell"));
    assert_eq!(run.writes(), []);
}

#[gpui::test]
fn a_typed_note_is_saved_with_the_list_it_was_read_from(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.settings_at = "memory".into());
    run.type_in("memory.add", "Second");
    run.press("enter");
    run.click("settings.save");
    let writes = run.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].1, "/api/memory");
    assert_eq!(writes[0].2["base"], json!(["First"]));
    assert_eq!(writes[0].2["notes"], json!(["First", "Second"]));
}

#[gpui::test]
fn deleting_an_agent_asks_first(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.agents_open = true);
    run.click("agents.delete");
    assert_eq!(run.writes(), []);
    run.click("confirm.confirm");
    let writes = run.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(
        (writes[0].0.as_str(), writes[0].1.as_str()),
        ("DELETE", "/api/agents/a")
    );
}

#[gpui::test]
fn a_new_server_is_written_with_the_ones_held(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.mcp_open = true);
    run.click("mcp.add");
    run.type_in("mcp.name", "new");
    run.type_in("mcp.command", "uvx");
    run.type_in("mcp.args", "one");
    run.press("enter");
    run.cx.simulate_input("two");
    run.settle();
    run.click("mcp.save");
    let writes = run.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    let list = writes[0].2["servers"].as_array().expect("a list");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["name"], "old");
    assert_eq!(list[1]["name"], "new");
    assert_eq!(list[1]["command"], "uvx");
    assert_eq!(list[1]["args"], json!(["one", "two"]));
}

#[gpui::test]
fn a_new_routine_needs_a_name_and_a_prompt(cx: &mut TestAppContext) {
    let mut run = start(cx);
    run.open(|a| a.routines_open = true);
    run.click("routines.add");
    run.type_in("routines.name", "Daily look");
    run.click("routines.save");
    assert_eq!(run.writes(), []);
    run.type_in("routines.prompt", "Look");
    run.click("routines.save");
    let writes = run.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(
        (writes[0].0.as_str(), writes[0].1.as_str()),
        ("POST", "/api/routines")
    );
    let body = &writes[0].2;
    assert_eq!(body["project"], "/p");
    assert_eq!(body["time"], "09:00");
    assert_eq!(body["repeat"], "daily");
    assert_eq!(body["mode"], "ask");
    assert!(body["zone"].as_str().is_some_and(|z| !z.is_empty()));
}

#[gpui::test]
fn the_compact_form_answers_once_it_is_named(cx: &mut TestAppContext) {
    let run = start(cx);
    let store = run.store.clone();
    let panel = run
        .cx
        .update(|window, cx| AgentPanel::compact(&store, window, cx));
    panel.read_with(run.cx, |p, cx| assert!(p.patch(cx).is_none()));
}
