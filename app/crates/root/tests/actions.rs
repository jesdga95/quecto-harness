//! Clicks and keys on the frame, against the mock harness and, when
//! QUECTO_GO_BIN names a server binary, against that server with a temporary
//! home. No model endpoint is contacted: the agent's address is a closed port.

mod common;

use client::mock::Mock;
use gpui::TestAppContext;

use common::{App, seed, serve};

trait Walk {
    fn walk_sidebar(&mut self, project: &str, a: &str, b: &str);
    fn walk_frame(&mut self);
}

impl Walk for App<'_> {
    /// Selects, folds, renames, searches and deletes, on sessions `a` and `b`
    /// of `project`.
    fn walk_sidebar(&mut self, project: &str, a: &str, b: &str) {
        let head = format!("sidebar.project:{project}");
        let row_a = format!("sidebar.session:{a}");
        let row_b = format!("sidebar.session:{b}");

        self.click(&row_b);
        assert_eq!(self.open_id(), b);
        self.click(&head);
        assert!(!self.has(&row_b), "a folded project hides its sessions");
        self.click(&head);
        assert!(self.has(&row_b));

        self.away();
        self.click(&row_b);
        self.click(&format!("sidebar.session_menu:{b}"));
        self.click("menu.item:rename");
        self.cx.simulate_keystrokes("cmd-a");
        self.cx.simulate_input("Renamed here");
        self.cx.simulate_keystrokes("enter");
        self.settle();
        match &self.mock {
            // The mock keeps no titles, so what was sent is what is checked.
            Some(mock) => assert!(
                mock.requests()
                    .iter()
                    .any(|(m, _, body)| m == "PUT" && body["title"] == "Renamed here")
            ),
            None => assert!(self.titles(project).contains(&"Renamed here".to_owned())),
        }

        self.click("sidebar.search");
        // The mock keeps the old title.
        self.cx.simulate_input(if self.mock.is_some() {
            "two"
        } else {
            "renamed"
        });
        self.settle();
        assert!(
            self.has(&row_b) && !self.has(&row_a),
            "search filters the list"
        );
        self.cx.simulate_keystrokes("escape");
        self.settle();
        assert!(self.has(&row_a));

        self.click(&row_b);
        self.click(&format!("sidebar.session_menu:{b}"));
        self.click("menu.item:delete");
        assert!(self.has("dialog.root"), "deleting asks first");
        self.cx.simulate_keystrokes("escape");
        self.settle();
        assert!(!self.has("dialog.root") && self.has(&row_b));
    }

    /// The panel section buttons, the drawer and the empty screen's picker.
    fn walk_frame(&mut self) {
        // A session nothing was said in shows the empty screen and its picker.
        if self.has("empty.root") {
            self.click("empty.project");
            assert!(self.has("popover.item:add_project"));
            self.cx.simulate_keystrokes("escape");
            self.settle();
            assert!(!self.has("popover.item:add_project"));
        } else {
            self.click("header.section:files");
            assert!(self.has("dock.root"));
            self.click("header.section:files");
            assert!(!self.has("dock.root"));
        }

        self.click("sidebar.collapse");
        assert!(!self.has("sidebar.root"));
        self.click("sidebar.open");
        assert!(self.has("sidebar.root"));

        self.click("sidebar.settings");
        let at = self
            .store
            .app
            .read_with(self.cx, |a, _| a.settings_at.clone());
        assert!(format!("{at:?}").contains("general"));
    }
}

#[gpui::test]
fn sidebar_and_frame_against_the_mock(cx: &mut TestAppContext) {
    let mock = Mock::new(seed(), ".".into());
    let client = mock.client();
    let mut app = App::start(cx, client, Some(mock));
    app.walk_sidebar("/p", "s1", "s2");
    app.walk_frame();
}

#[gpui::test]
fn onboarding_and_sidebar_against_the_server(cx: &mut TestAppContext) {
    let Ok(bin) = std::env::var("QUECTO_GO_BIN") else {
        return;
    };
    cx.executor().allow_parking();
    let base = std::env::temp_dir().join(format!("quecto-h-{}", std::process::id()));
    let (home, project) = (base.join("home"), base.join("project"));
    for dir in [&home, &project] {
        std::fs::create_dir_all(dir).expect("a folder");
    }
    let project = project.canonicalize().expect("a path");
    let project = project.to_str().expect("utf-8").to_owned();
    let (server, client) = serve(&bin, &home);
    let mut app = App::start(cx, client.clone(), None);

    app.wait_for("onboarding.root");
    app.click("agents.field:name");
    app.cx.simulate_input("Test agent");
    app.click("agents.field:url");
    app.cx.simulate_input("http://127.0.0.1:9");
    app.settle();
    app.click("onboarding.add_agent");
    app.wait_for("app.root");

    app.cx
        .update(|_, cx| app.store.add_project(project.clone(), cx));
    app.settle();
    // A session needs a model, which the closed address cannot list.
    let agent = futures::executor::block_on(client.list_agents()).expect("agents")[0]
        .id
        .clone();
    let patch = client::protocol::AgentPatch {
        model: Some("m".into()),
        ..Default::default()
    };
    futures::executor::block_on(client.update_agent(&agent, &patch)).expect("a model");
    for _ in 0..2 {
        futures::executor::block_on(client.create_session(&project)).expect("a session");
    }
    app.cx.update(|_, cx| app.store.reload_sessions(cx));
    app.settle();
    let ids: Vec<String> = app.store.app.read_with(app.cx, |a, _| {
        a.sessions_of(&project)
            .iter()
            .map(|s| s.id.clone())
            .collect()
    });
    assert_eq!(ids.len(), 2);
    app.walk_sidebar(&project, &ids[0], &ids[1]);
    app.walk_frame();
    drop(server);
    let _ = std::fs::remove_dir_all(base);
}

/// Tab goes down the sidebar as the page reads: toggle, New session, Search,
/// Routines, Add project, then each row followed by its menu.
#[gpui::test]
fn tab_follows_the_order_of_the_sidebar(cx: &mut TestAppContext) {
    let mock = Mock::new(seed(), ".".into());
    let client = mock.client();
    let mut app = App::start(cx, client, Some(mock));
    let tab = |app: &mut App, times: usize| {
        for _ in 0..times {
            app.cx.simulate_keystrokes("tab");
        }
        app.cx.simulate_keystrokes("enter");
        // A button is pressed when the key comes up.
        app.cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").expect("a key"),
        });
        app.settle();
    };
    app.cx.update(|window, cx| window.blur(cx));
    tab(&mut app, 10);
    assert_eq!(app.open_id(), "s2");
    app.cx.update(|window, cx| window.blur(cx));
    tab(&mut app, 1);
    assert!(!app.has("sidebar.root"), "the first stop hides the sidebar");
}
