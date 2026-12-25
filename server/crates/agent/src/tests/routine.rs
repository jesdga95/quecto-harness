//! Conversations a routine starts, and the schedule tool.

use super::agent::tool_entries;
use super::*;
use config::Mode;
use routines::Runner as _;

fn run(h: &Harness, project: &str, text: &str, mode: Mode) -> Arc<Session> {
    let (id, error) = h.engine.run_prompt(project, "Nightly", text, &mode);
    assert_eq!(error, None);
    let s = h.engine.session(&id).expect("held");
    wait_idle(&s);
    s
}

#[test]
fn a_routines_run_is_a_conversation_with_its_own_mode() {
    let h = Harness::new(&["stream_plain.txt", "stream_plain.txt"]);
    h.session();
    let s = run(&h, &h.project, "what is in this project", Mode::Ask);
    let inner = s.lock();
    assert_eq!(inner.doc.title, "Nightly");
    assert_eq!(inner.doc.routine_mode, Mode::Ask);
    assert!(inner.doc.entries.len() >= 2);
    assert!(inner.doc.entries.0[0].from.is_empty());
}

#[test]
fn only_a_routines_conversation_takes_a_mode() {
    let h = Harness::new(&["stream_plain.txt"]);
    let plain = h.session();
    assert!(h.engine.set_routine_mode(&plain.id, Mode::Full).is_err());
    let s = run(&h, &h.project, "what is in this project", Mode::Full);
    h.engine
        .set_routine_mode(&s.id, Mode::Ask)
        .expect("changed");
    assert_eq!(s.lock().doc.routine_mode, Mode::Ask);
}

fn with_routines(h: &Harness) -> Arc<routines::Store> {
    let path = h.home.path("routines.json");
    let store = Arc::new(routines::Store::open(&path).expect("a store"));
    h.engine.set_routines(store.clone());
    store
}

fn answer(s: &Session) -> String {
    let mut all = tool_entries(s).into_iter();
    all.rfind(|e| e.tool_name == "schedule")
        .expect("a result")
        .content
}

#[test]
fn a_conversation_saves_the_routine_it_proposes() {
    let h = Harness::new(&[
        "stream_schedule.txt",
        "stream_plain.txt",
        "stream_plain.txt",
    ]);
    let routines = with_routines(&h);
    h.configure(|c| c.mode = Mode::Full);
    let s = h.session();
    h.turn(&s, "check the tests every night");
    assert!(answer(&s).starts_with("routine saved"), "{}", answer(&s));
    assert_eq!(routines.list().len(), 1);
}

#[test]
fn a_routines_run_cannot_schedule() {
    let h = Harness::new(&["stream_schedule.txt", "stream_plain.txt"]);
    let routines = with_routines(&h);
    h.session();
    let s = run(&h, &h.project, "check the tests", Mode::Full);
    assert_eq!(answer(&s), "schedule is not available in this conversation");
    assert!(routines.list().is_empty());
}
