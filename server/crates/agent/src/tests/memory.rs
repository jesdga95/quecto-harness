//! The notes a conversation holds.

use super::*;

#[test]
fn a_conversation_loads_the_notes_and_a_subagent_none() {
    let h = Harness::new(&[]);
    h.cfg.remember("one").expect("saved");
    let s = Session::new(store::Session::default());
    let child = Session::new(store::Session {
        parent: "p".into(),
        ..store::Session::default()
    });
    h.engine.load_memory(&s, &mut s.lock());
    h.engine.load_memory(&child, &mut child.lock());
    assert_eq!(s.lock().doc.memory, ["one"]);
    assert!(child.lock().doc.memory.is_empty());
    assert_eq!(s.lock().snapshot().memory, ["one"]);
}
