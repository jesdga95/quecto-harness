//! The four dialogs on the mock server, for captures and the scroll test. The
//! controls of the frame that open them are stood in for by bare boxes of the
//! same names.

use std::{sync::Arc, time::Duration};

use client::mock::{Mock, Scenario};
use gpui::{
    AnyView, App, AppContext as _, AssetSource, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Window, div, point, px,
};
use parity::screen::{Fixture, Screen, Scrolling};
use settings::Dialogs;
use state::Store;
use state::prefs::ThemePref;
use theme::{ActiveTheme, FontExt, u};

/// What opens a dialog, by the name a scenario clicks.
const STUBS: [&str; 7] = [
    "sidebar.open",
    "sidebar.settings",
    "sidebar.routines",
    "composer.agent",
    "composer.add",
    "popover.item:manage",
    "popover.item:mcp",
];

struct Frame {
    store: Store,
    dialogs: Entity<Dialogs>,
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stubs = STUBS.iter().enumerate().map(|(i, &name)| {
            let store = self.store.clone();
            div()
                .id(name)
                .debug_selector(move || name.into())
                .size(px(20.0))
                .on_click(move |_, _, cx| {
                    store.app.update(cx, |a, cx| {
                        match i {
                            1 => a.settings_at = "general".into(),
                            2 => a.routines_open = true,
                            5 => a.agents_open = true,
                            6 => a.mcp_open = true,
                            _ => {}
                        }
                        cx.notify();
                    });
                })
        });
        theme::apply_zoom(window, cx);
        let t = cx.theme();
        div()
            .size_full()
            .bg(t.page)
            .text_color(t.text)
            .sans()
            .text_size(u(theme::FONT_SIZE))
            .line_height(u(theme::FONT_SIZE * theme::LINE_HEIGHT))
            .child(div().flex().children(stubs))
            .child(self.dialogs.clone())
            .child(ui::overlays(window, cx))
    }
}

#[derive(Default)]
struct Settings {
    mock: std::cell::RefCell<Option<Mock>>,
}

impl Screen for Settings {
    fn fixtures(&self) -> Vec<String> {
        ["settings.*", "agents.*", "scroll.settings*"]
            .map(String::from)
            .to_vec()
    }

    fn assets(&self) -> Arc<dyn AssetSource> {
        Arc::new(ui::Assets)
    }

    fn init(&self, cx: &mut App) {
        theme::init(cx).expect("the fonts and theme load");
        ui::init(cx);
    }

    fn open(&self, fixture: &Fixture, _: &mut Window, cx: &mut App) -> AnyView {
        let scenario = Scenario::load(&fixture.path).expect("a readable scenario");
        let (mock, client) = Mock::open(&scenario);
        cx.set_reduce_motion(scenario.prefs.reduced_motion);
        let dark = fixture.scheme == "dark";
        theme::set_plan(cx, false);
        let store = Store::new(client, None, cx);
        cx.set_global(store.clone());
        store.prefs.update(cx, |p, _| {
            p.theme = if dark {
                ThemePref::Dark
            } else {
                ThemePref::Light
            };
        });
        theme::set_pref(
            cx,
            if dark {
                theme::SchemePref::Dark
            } else {
                theme::SchemePref::Light
            },
        );
        let dialogs = cx.new(|cx| Dialogs::new(store.clone(), cx));
        store.init(cx);
        // The scroll test plays no clicks, so the long pane is opened here.
        if fixture.name.starts_with("scroll.") {
            store.app.update(cx, |a, cx| {
                a.settings_at = "memory".into();
                cx.notify();
            });
        }
        *self.mock.borrow_mut() = Some(mock);
        cx.new(|_| Frame { store, dialogs }).into()
    }

    fn only(&self, _: &Fixture) -> Vec<String> {
        vec!["dialog.root".into()]
    }

    fn advance(&self, _: &AnyView, by: Duration, _: &mut Window, _: &mut App) {
        if let Some(mock) = &*self.mock.borrow() {
            mock.advance(by.as_millis() as u64);
        }
    }

    fn scroll_to(
        &self,
        view: &AnyView,
        name: &str,
        _: &serde_json::Value,
        _: &mut Window,
        cx: &mut App,
    ) {
        if let Ok(frame) = view.clone().downcast::<Frame>() {
            let dialogs = frame.read(cx).dialogs.clone();
            dialogs.update(cx, |d, cx| d.scroll_to_end(name, cx));
        }
    }

    fn scrolling(&self, fixture: &Fixture, window: &Window) -> Option<Scrolling> {
        let size = window.viewport_size();
        fixture.name.starts_with("scroll.").then(|| Scrolling {
            over: point(size.width / 2.0 + px(100.0), size.height / 2.0),
            // The notes' thumb at rest and the foot of its track, in the dialog.
            bar: Some((
                point(size.width / 2.0 + px(435.0), size.height / 2.0 - px(228.0)),
                point(size.width / 2.0 + px(435.0), size.height / 2.0 + px(250.0)),
            )),
        })
    }

    fn scroll_offset(&self, view: &AnyView, cx: &App) -> f32 {
        view.clone()
            .downcast::<Frame>()
            .map_or(0.0, |f| f.read(cx).dialogs.read(cx).notes_offset(cx))
    }
}

fn main() -> anyhow::Result<()> {
    parity::main(vec![Box::new(Settings::default())])
}
