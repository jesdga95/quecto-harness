//! Holds off App Nap while a session runs a turn or waits for an answer, so a
//! covered window still gets its events on time. The Mac may still sleep.

use std::{cell::RefCell, rc::Rc};

use gpui::{ActivityGuard, App};
use state::{Store, app::AppData, client::TurnStatus};

/// The feed names every session that is not at rest; the open session's own
/// status can be ahead of it.
fn busy(app: &AppData, open: TurnStatus) -> bool {
    open != TurnStatus::Idle || !app.states.is_empty()
}

/// Follows the sessions and holds the guard until all of them are at rest.
pub fn keep(store: &Store, cx: &mut App) {
    let guard: Rc<RefCell<Option<ActivityGuard>>> = Rc::default();
    let (app, session) = (store.app.clone(), store.session.clone());
    let follow = Rc::new(move |cx: &mut App| {
        let busy = busy(app.read(cx), session.read(cx).status);
        let mut held = guard.borrow_mut();
        if !busy {
            *held = None;
        } else if held.is_none() {
            let executor = cx.background_executor();
            *held = Some(executor.prevent_app_nap("A session is running or waiting"));
        }
    });
    let on_app = follow.clone();
    cx.observe(&store.app, move |_, cx| on_app(cx)).detach();
    cx.observe(&store.session, move |_, cx| follow(cx)).detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_while_any_session_is_not_at_rest() {
        let mut app = AppData::default();
        assert!(!busy(&app, TurnStatus::Idle));
        assert!(busy(&app, TurnStatus::Running));
        app.states.insert("other".into(), TurnStatus::Running);
        assert!(busy(&app, TurnStatus::Idle));
    }
}
