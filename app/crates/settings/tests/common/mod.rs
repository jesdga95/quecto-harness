//! A window of the dialogs on the mock harness.

#![allow(dead_code)]

use std::time::Duration;

use client::mock::{Mock, Seed};
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement, IntoElement, Modifiers,
    ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, div,
};
use serde_json::{Value, json};
use settings::Dialogs;
use state::Store;

fn agent(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "enabled": true, "calls": [], "url": "", "key": "",
        "protocol": "llamacpp", "model": "", "effort": "medium", "preserve_reasoning": true,
        "concurrency": 1, "description": "", "instructions": ""})
}

fn config() -> Value {
    json!({"agent": "a", "permissions": "ask", "toolset": "full", "tools": [], "compact_at": 0.8,
        "max_tool_calls": 50, "subagent_wait": false, "shell": "/bin/sh",
        "command_timeout_s": 120, "background_after_s": 30, "output_limit_bytes": 16384,
        "listen": "127.0.0.1:7331"})
}

fn server(name: &str) -> Value {
    json!({"name": name, "enabled": true, "transport": "stdio", "command": "run", "args": [],
        "env": {}, "cwd": "", "url": "", "headers": {}, "timeout_s": 0, "read_only": false,
        "allow": [], "disabled_tools": [], "state": "idle"})
}

pub fn seed() -> Seed {
    serde_json::from_value(json!({"routes": {
        "GET /api/state": {"body": {"mode": "router",
            "agents": [agent("a", "One"), agent("b", "Two")], "agent": "a",
            "config": config(), "projects": ["/p"], "models": []}},
        "GET /api/sessions": {"body": {"sessions": []}},
        "GET /api/git": {"body": {"repo": false}},
        "GET /api/allowlist": {"body": {"prefixes": []}},
        "GET /api/memory": {"body": {"notes": ["First"]}},
        "PUT /api/memory": {"body": {"notes": ["First", "Second"]}},
        "PUT /api/config": {"body": config()},
        "GET /api/mcp": {"body": {"servers": [server("old")]}},
        "PUT /api/mcp": {"body": {"servers": [server("old"), server("new")]}},
        "GET /api/routines": {"body": {"routines": []}},
        "POST /api/routines": {"body": {"id": "r1"}}
    }}))
    .expect("a seed")
}

pub struct Frame {
    /// Stands for the control a dialog is opened from.
    pub opener: FocusHandle,
    dialogs: Entity<Dialogs>,
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().track_focus(&self.opener))
            .child(self.dialogs.clone())
            .child(ui::overlays(window, cx))
    }
}

pub struct Run<'a> {
    pub mock: Mock,
    pub store: Store,
    pub opener: FocusHandle,
    pub cx: &'a mut VisualTestContext,
}

impl Run<'_> {
    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.cx.run_until_parked();
            self.mock.advance(1);
            self.cx.executor().advance_clock(Duration::from_millis(300));
        }
        self.cx.run_until_parked();
    }

    pub fn open(&mut self, change: impl FnOnce(&mut state::app::AppData)) {
        self.store.app.update(self.cx, |a, cx| {
            change(a);
            cx.notify();
        });
        self.settle();
    }

    pub fn shown(&mut self, name: &'static str) -> bool {
        self.cx.debug_bounds(name).is_some()
    }

    pub fn click(&mut self, name: &'static str) {
        let at = self
            .cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("nothing is named {name}"));
        self.cx.simulate_click(at.center(), Modifiers::default());
        self.settle();
    }

    pub fn type_in(&mut self, name: &'static str, text: &str) {
        self.click(name);
        self.cx.simulate_input(text);
        self.settle();
    }

    pub fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    pub fn writes(&self) -> Vec<(String, String, Value)> {
        self.mock
            .requests()
            .into_iter()
            .filter(|r| r.0 != "GET")
            .collect()
    }
}

pub fn start(cx: &mut TestAppContext) -> Run<'_> {
    let mock = Mock::new(seed(), ".".into());
    let client = mock.client();
    let store = cx.update(|cx| {
        theme::init(cx).expect("the theme");
        ui::init(cx);
        Store::new(client, None, cx)
    });
    let held = store.clone();
    let opener = cx.update(|cx| cx.focus_handle());
    let handle = opener.clone();
    let (_, cx) = cx.add_window_view(move |_, cx| Frame {
        opener: handle,
        dialogs: cx.new(|cx| Dialogs::new(held, cx)),
    });
    cx.update(|_, cx| store.init(cx));
    let mut run = Run {
        mock,
        store,
        opener,
        cx,
    };
    run.settle();
    run
}
