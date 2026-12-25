//! The application's one window: the frame with every screen in it.

mod awake;

use std::{rc::Rc, time::Duration};

use client::{
    Client,
    mock::{Mock, Scenario},
    protocol::WorkMode,
};
use dock::{Dock, Mount, Panels};
use gpui::{AnyView, App, AppContext, Entity, Global, Window};
use panels::{ContextPanel, ProcessesPanel, RunsPanel};
use root::{Options, Root, Slots};
use state::Store;

/// The fonts the screens need beyond the shell's own.
pub fn init(cx: &mut App) {
    if let Err(e) = text::init(cx) {
        eprintln!("Could not load the text fonts: {e:#}");
    }
}

/// What the next screen takes over from this one, as after a server restart or
/// a window closed and opened again.
struct Current {
    store: Store,
    composer: Entity<composer::Composer>,
}

impl Global for Current {}

/// The frame and its screens over `store`, which is made the global one.
pub fn assemble(mut store: Store, window: &mut Window, cx: &mut App) -> gpui::Entity<Root> {
    let drafts = cx.has_global::<Current>().then(|| {
        let old = cx.remove_global::<Current>();
        let drafts = old.composer.update(cx, |c, cx| c.leave(cx));
        store.replace(&old.store, cx);
        drafts
    });
    // These are the app's, not the screen's, and would stay over the new one.
    ui::answer(ui::Choice::Cancel, window, cx);
    ui::close_context_menu(cx);
    theme::set_plan(cx, false);
    // The dock and the panels read it from here.
    cx.set_global(store.clone());
    awake::keep(&store, cx);
    let transcript = cx.new(|cx| transcript::TranscriptView::new(store.clone(), window, cx));
    let composer = cx.new(|cx| composer::Composer::new(store.clone(), window, cx));
    let panels = panels(&store);
    let dock = cx.new(|cx| Dock::new(panels, window, cx));
    let dialogs = cx.new(|cx| settings::Dialogs::new(store.clone(), cx));
    if let Some(drafts) = drafts {
        composer.update(cx, |c, cx| c.take_over(drafts, cx));
    }
    cx.set_global(Current {
        store: store.clone(),
        composer: composer.clone(),
    });
    let focus = composer.clone();
    let slots = Slots {
        transcript: Some(transcript.into()),
        composer: Some(composer.into()),
        focus_composer: Some(Rc::new(move |window, cx| {
            focus.update(cx, |c, cx| c.focus(window, cx))
        })),
        dock: Some(dock.into()),
        overlays: vec![dialogs.into()],
    };
    let options = Options {
        traffic_lights: true,
    };
    let root = cx.new(|cx| Root::new(store.clone(), slots, options, window, cx));
    store.init(cx);
    root
}

/// The dock sections drawn by another crate.
fn panels(store: &Store) -> Panels {
    let (context, agents, processes) = (store.clone(), store.clone(), store.clone());
    let context: Mount = Rc::new(move |window, cx| {
        cx.new(|cx| ContextPanel::new(context.clone(), window, cx))
            .into()
    });
    let agents: Mount = Rc::new(move |window, cx| {
        cx.new(|cx| RunsPanel::new(agents.clone(), window, cx))
            .into()
    });
    let processes: Mount = Rc::new(move |window, cx| {
        cx.new(|cx| ProcessesPanel::new(processes.clone(), window, cx))
            .into()
    });
    Panels {
        context: Some(context),
        agents: Some(agents),
        processes: Some(processes),
    }
}

/// The screens over a scenario's mock server, whose clock follows the real one.
pub fn mocked(scenario: &Scenario, window: &mut Window, cx: &mut App) -> (Mock, AnyView) {
    let (mock, client) = Mock::open(scenario);
    let store = Store::new(client, None, cx);
    theme::set_pref(
        cx,
        if scenario.dark {
            theme::SchemePref::Dark
        } else {
            theme::SchemePref::Light
        },
    );
    store.prefs.update(cx, |p, _| {
        p.theme = if scenario.dark {
            state::prefs::ThemePref::Dark
        } else {
            state::prefs::ThemePref::Light
        };
        p.folded_projects = scenario.prefs.folded_projects.iter().cloned().collect();
        p.expanded_projects = scenario.prefs.expanded_projects.iter().cloned().collect();
    });
    let root = assemble(store.clone(), window, cx);
    if let Some(sidebar) = scenario.prefs.sidebar {
        store.app.update(cx, |a, _| a.sidebar = sidebar);
    }
    if scenario.plan {
        // The mode belongs to the session, which arrives with the server's state.
        cx.spawn(async move |cx| {
            for _ in 0..100 {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
                let done = cx.update(|cx| {
                    let ready = store.app.read(cx).ready;
                    if ready {
                        store.set_work_mode(WorkMode::Plan, cx);
                    }
                    ready
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }
    (mock, root.into())
}

/// A client for the server at the address it printed.
pub fn client(url: &str) -> anyhow::Result<Client> {
    let http = client::http::Http::from_url(url)?;
    Ok(Client::new(std::sync::Arc::new(http)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use theme::ActiveTheme as _;

    fn pass(mock: &Mock, cx: &mut gpui::VisualTestContext) {
        for _ in 0..25 {
            cx.run_until_parked();
            mock.advance(20);
            cx.executor().advance_clock(Duration::from_millis(20));
        }
        cx.run_until_parked();
    }

    /// The server restarting, and the window closed and opened again, both
    /// build the screen a second time.
    #[gpui::test]
    fn a_screen_built_again_keeps_what_was_being_written(cx: &mut gpui::TestAppContext) {
        let session = |id: &str| {
            serde_json::json!({"body": {"id": id, "project": "/p", "state": "idle",
                "mode": "execute", "toolset": "full", "last_seq": 1,
                "entries": [{"seq": 1, "kind": "user", "content": "hi"}]}})
        };
        let seed = serde_json::json!({"routes": {
            "GET /api/state": {"body": {"mode": "router", "agents": [{"id": "g", "name": "G"}],
                "agent": "g", "config": {"agent": "g", "permissions": "ask"},
                "projects": ["/p"], "models": [{"id": "m"}]}},
            "GET /api/sessions": {"body": {"sessions": [
                {"id": "s1", "project": "/p", "title": "One"},
                {"id": "s2", "project": "/p", "title": "Two"}]}},
            "GET /api/sessions/s1": session("s1"),
            "GET /api/sessions/s2": session("s2"),
        }});
        let mock = Mock::new(serde_json::from_value(seed).unwrap(), ".".into());
        cx.update(|cx| {
            theme::init(cx).unwrap();
            ui::init(cx);
            super::init(cx);
        });
        let cx = cx.add_empty_window();
        let build = |cx: &mut gpui::VisualTestContext| {
            let client = mock.client();
            cx.update(|window, cx| {
                let store = Store::new(client, None, cx);
                let root = assemble(store.clone(), window, cx);
                let composer = cx.global::<Current>().composer.clone();
                (root, store, composer)
            })
        };
        let (_first, store, composer) = build(cx);
        pass(&mock, cx);
        let write = |composer: &Entity<composer::Composer>,
                     text: &str,
                     cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                composer.update(cx, |c, cx| c.set_draft(text.into(), window, cx))
            });
        };
        write(&composer, "left in one", cx);
        cx.update(|_, cx| store.select_session("s2", cx));
        pass(&mock, cx);
        write(&composer, "half typed in two", cx);
        let cancelled = Rc::new(std::cell::Cell::new(false));
        cx.update(|window, cx| {
            theme::set_plan(cx, true);
            let cancelled = cancelled.clone();
            ui::confirm(
                ui::ConfirmRequest::default(),
                window,
                cx,
                move |choice, _, _| cancelled.set(choice == ui::Choice::Cancel),
            );
        });

        // One in between that never reached its server, as when the window was
        // closed by the time it stopped.
        let gone = Mock::new(Default::default(), ".".into());
        cx.update(|window, cx| {
            assemble(Store::new(gone.client(), None, cx), window, cx);
        });
        pass(&gone, cx);
        let (_second, store, composer) = build(cx);
        pass(&mock, cx);
        cx.update(|_, cx| {
            assert!(!cx.theme().is_plan(), "the plan tint stayed");
            assert!(cancelled.get(), "the old question stayed");
            assert_eq!(store.session.read(cx).id, "s2");
            assert_eq!(composer.read(cx).text(cx), "half typed in two");
        });
        cx.update(|_, cx| store.select_session("s1", cx));
        pass(&mock, cx);
        cx.update(|_, cx| assert_eq!(composer.read(cx).text(cx), "left in one"));
    }

    #[gpui::test]
    fn a_second_window_adds_nothing(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let bound = |cx: &gpui::App| cx.key_bindings().borrow().bindings().count();
            super::init(cx);
            let first = bound(cx);
            assert!(first > 0);
            super::init(cx);
            assert_eq!(bound(cx), first);
        });
    }
}
