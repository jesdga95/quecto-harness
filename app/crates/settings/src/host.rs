//! Shows whichever of the four dialogs the store says is open.

use gpui::{
    AnyView, AppContext as _, Context, IntoElement, ParentElement, Render, Subscription, Window,
    div,
};
use state::Store;

use crate::agents::AgentsDialog;
use crate::mcp::McpDialog;
use crate::panes::SettingsDialog;
use crate::routines::RoutinesDialog;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Settings,
    Agents,
    Mcp,
    Routines,
}

/// Add one to the window's root. A dialog is opened by setting `settings_at`,
/// `agents_open`, `mcp_open` or `routines_open` on the app state.
pub struct Dialogs {
    store: Store,
    open: Vec<(Which, AnyView)>,
    _app: Subscription,
}

impl Dialogs {
    pub fn new(store: Store, cx: &mut Context<Self>) -> Self {
        let app = cx.observe(&store.app, |_, _, cx| cx.notify());
        Self {
            store,
            open: Vec::new(),
            _app: app,
        }
    }

    /// How far the memory notes have scrolled, for the scroll test.
    pub fn notes_offset(&self, cx: &gpui::App) -> f32 {
        self.open
            .iter()
            .find_map(|o| o.1.clone().downcast::<SettingsDialog>().ok())
            .map_or(0.0, |d| d.read(cx).notes_offset())
    }

    /// Scrolls a record to its end, for captures.
    pub fn scroll_to_end(&self, body: &str, cx: &mut gpui::App) {
        for (_, view) in &self.open {
            if body == "agents.body"
                && let Ok(dialog) = view.clone().downcast::<AgentsDialog>()
            {
                dialog.update(cx, |d, cx| d.scroll_to_end(cx));
            }
            if body == "mcp.body"
                && let Ok(dialog) = view.clone().downcast::<McpDialog>()
            {
                dialog.update(cx, |d, cx| d.scroll_to_end(cx));
            }
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let app = self.store.app.read(cx);
        let pane = app.settings_at.clone();
        let wanted = [
            (Which::Settings, !pane.is_empty()),
            (Which::Agents, app.agents_open),
            (Which::Mcp, app.mcp_open),
            (Which::Routines, app.routines_open),
        ];
        for (which, on) in wanted {
            let at = self.open.iter().position(|o| o.0 == which);
            match (on, at) {
                (false, Some(at)) => {
                    self.open.remove(at);
                }
                (true, None) => {
                    let store = self.store.clone();
                    let view: AnyView = match which {
                        Which::Settings => {
                            cx.new(|cx| SettingsDialog::new(store, &pane, cx)).into()
                        }
                        Which::Agents => cx.new(|cx| AgentsDialog::new(store, cx)).into(),
                        Which::Mcp => cx.new(|cx| McpDialog::new(store, cx)).into(),
                        Which::Routines => cx.new(|cx| RoutinesDialog::new(store, cx)).into(),
                    };
                    self.open.push((which, view));
                }
                _ => {}
            }
        }
    }
}

impl Render for Dialogs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        div().children(self.open.iter().map(|o| o.1.clone()))
    }
}
