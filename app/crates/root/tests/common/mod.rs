//! The harness, window and pointer the behaviour tests share.
#![allow(dead_code)]

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use client::mock::{Mock, Seed};
use client::{Client, http::Http};
use gpui::{Modifiers, TestAppContext, VisualTestContext, Window, point, px, size};
use root::{Options, Root, Slots};
use serde_json::json;
use state::Store;
use testkit::server::{Server, free_address};

pub fn seed() -> Seed {
    serde_json::from_value(json!({"routes": {
        "GET /api/state": {"body": {"mode": "router", "agents": [{"id": "g", "name": "G", "effort": "medium"}], "agent": "g",
            "config": {"agent": "g", "permissions": "ask"}, "projects": ["/p", "/q"], "models": [{"id": "m"}]}},
        "GET /api/sessions?project=/p": {"body": {"sessions": [
            {"id": "s1", "project": "/p", "title": "One"}, {"id": "s2", "project": "/p", "title": "Two"}]}},
        "GET /api/sessions?project=/q": {"body": {"sessions": []}},
        "GET /api/sessions/s1": {"body": {"id": "s1", "project": "/p", "state": "idle", "mode": "execute", "toolset": "full", "last_seq": 1,
            "entries": [{"seq": 1, "kind": "user", "content": "hi"}]}},
        "GET /api/sessions/s2": {"body": {"id": "s2", "project": "/p", "state": "idle", "mode": "execute", "toolset": "full", "last_seq": 1,
            "entries": [{"seq": 1, "kind": "user", "content": "yo"}]}},
        "GET /api/sessions/s1/processes": {"body": {"processes": []}},
        "GET /api/sessions/s2/processes": {"body": {"processes": []}},
        "GET /api/git": {"body": {"repo": false}},
        "GET /api/routines": {"body": {"routines": []}},
        "PUT /api/sessions/s2": {"body": {"id": "s2", "title": "Renamed here"}},
        "DELETE /api/sessions/s2": {"body": {}}
    }}))
    .expect("a seed")
}

pub struct App<'a> {
    pub cx: &'a mut VisualTestContext,
    pub store: Store,
    pub mock: Option<Mock>,
}

impl<'a> App<'a> {
    pub fn start(cx: &'a mut TestAppContext, client: Client, mock: Option<Mock>) -> Self {
        Self::start_with(cx, client, mock, false, |_, _, _| Slots::default())
    }

    /// `motion` leaves animation on, and `slots` builds what fills the frame.
    pub fn start_with(
        cx: &'a mut TestAppContext,
        client: Client,
        mock: Option<Mock>,
        motion: bool,
        slots: impl FnOnce(&Store, &mut Window, &mut gpui::App) -> Slots,
    ) -> Self {
        cx.update(|cx| {
            shell::init(cx).expect("fonts and theme");
            cx.set_reduce_motion(!motion);
        });
        let store = cx.update(|cx| Store::new(client, None, cx));
        cx.update(|cx| cx.set_global(store.clone()));
        let made = store.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let slots = slots(&made, window, cx);
            let root = Root::new(made.clone(), slots, Options::default(), window, cx);
            made.init(cx);
            root
        });
        cx.simulate_resize(size(px(1280.0), px(860.0)));
        // The Tab keys act on the active window.
        cx.update(|window, _| window.activate_window());
        let mut app = App { cx, store, mock };
        app.settle();
        app
    }

    pub fn settle(&mut self) {
        for _ in 0..6 {
            self.cx.run_until_parked();
            match &self.mock {
                Some(mock) => mock.advance(5),
                // The server answers on its own threads.
                None => std::thread::sleep(Duration::from_millis(40)),
            }
            self.cx.executor().advance_clock(Duration::from_millis(50));
        }
        self.cx.run_until_parked();
    }

    pub fn wait_for(&mut self, name: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        while !self.has(name) {
            if Instant::now() >= end {
                let (ready, error, agents) = self
                    .store
                    .app
                    .read_with(self.cx, |a, _| (a.ready, a.error.clone(), a.agents.len()));
                panic!("{name} never showed: ready {ready}, agents {agents}, error {error:?}");
            }
            self.settle();
        }
    }

    pub fn has(&mut self, name: &str) -> bool {
        let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
        self.cx.debug_bounds(name).is_some()
    }

    pub fn click(&mut self, name: &str) {
        let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
        let bounds = self
            .cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} is not on screen"));
        // The pointer arrives first, which is what shows a row's menu.
        let at = bounds.center();
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.settle();
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    pub fn away(&mut self) {
        self.cx
            .simulate_mouse_move(point(px(900.0), px(400.0)), None, Modifiers::none());
    }

    pub fn titles(&mut self, project: &str) -> Vec<String> {
        self.store.app.read_with(self.cx, |a, _| {
            a.sessions_of(project)
                .iter()
                .map(|s| s.title.clone())
                .collect()
        })
    }

    pub fn open_id(&mut self) -> String {
        self.store.session.read_with(self.cx, |s, _| s.id.clone())
    }
}

pub fn serve(bin: &str, home: &Path) -> (Server, Client) {
    serve_at(bin, home, &free_address())
}

pub fn serve_at(bin: &str, home: &Path, listen: &str) -> (Server, Client) {
    let log = home.join("server.log");
    let server = Server::start(bin.as_ref(), home, listen, &[], &log);
    let http = Http::from_url(&server.url()).expect("an address");
    (server, Client::new(Arc::new(http)))
}
