//! A scenario on the mock server and the window's frame around a screen.

use std::time::Duration;

use client::mock::{Mock, Scenario};
use client::protocol::WorkMode;
use gpui::{
    AnyView, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, Render,
    Styled, Window,
};
use root::{Options, Root, Slots};
use state::Store;
use state::prefs::ThemePref;
use theme::{SchemePref, u};

/// What the window draws around its content.
pub struct Frame(pub AnyView);

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        shell::frame(self.0.clone(), window, cx)
    }
}

/// Stands for the composer in a screen that does not draw it.
pub struct StubComposer;

impl Render for StubComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ui::composer_surface("composer", false, window, cx)
            .debug_selector(|| "composer.root".into())
            .w_full()
            .h(u(104.0))
    }
}

/// The mock server behind a screen, and whether plan mode is still to be asked
/// for: the mode belongs to the session, which arrives with the server's state.
#[derive(Default)]
pub struct Served {
    pub mock: Option<Mock>,
    plan: bool,
}

impl Served {
    pub fn advance(&mut self, by: Duration, cx: &mut App) {
        let Some(mock) = &self.mock else {
            return;
        };
        mock.advance(by.as_millis() as u64);
        let store = cx.global::<Store>().clone();
        if self.plan && store.app.read(cx).ready {
            self.plan = false;
            store.set_work_mode(WorkMode::Plan, cx);
        }
    }

    pub fn emit(&self, session: &str, frame: &serde_json::Value) {
        if let Some(mock) = &self.mock {
            mock.emit(session, frame.clone());
        }
    }

    /// Adds to the reply of the scenarios' session. False without a server.
    pub fn stream(&self, text: &str) -> bool {
        self.emit(
            "sess_a",
            &serde_json::json!({ "type": "delta", "text": text }),
        );
        self.mock.is_some()
    }
}

/// Makes the global store on the scenario's server, with its preferences.
pub fn serve(scenario: &Scenario, scheme: &str, mode: &str, cx: &mut App) -> (Store, Served) {
    let (mock, client) = Mock::open(scenario);
    let store = Store::new(client, None, cx);
    cx.set_global(store.clone());
    let (theme, scheme) = if scheme == "dark" {
        (ThemePref::Dark, SchemePref::Dark)
    } else {
        (ThemePref::Light, SchemePref::Light)
    };
    store.prefs.update(cx, |p, _| {
        p.theme = theme;
        p.folded_projects = scenario.prefs.folded_projects.iter().cloned().collect();
        p.expanded_projects = scenario.prefs.expanded_projects.iter().cloned().collect();
    });
    theme::set_pref(cx, scheme);
    if let Some(sidebar) = scenario.prefs.sidebar {
        store.app.update(cx, |a, _| a.sidebar = sidebar);
    }
    let served = Served {
        mock: Some(mock),
        plan: mode == "plan",
    };
    (store, served)
}

/// The app's root over the slots, and the store's first requests.
pub fn root(store: &Store, slots: Slots, window: &mut Window, cx: &mut App) -> Entity<Root> {
    let root = cx.new(|cx| Root::new(store.clone(), slots, Options::default(), window, cx));
    store.init(cx);
    root
}

pub fn framed(content: impl Into<AnyView>, cx: &mut App) -> AnyView {
    let content = content.into();
    cx.new(|_| Frame(content)).into()
}
