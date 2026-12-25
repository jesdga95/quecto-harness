//! First run: what the app is on a dark panel, and the form for the first
//! agent. The panel leaves a narrow window.

use std::rc::Rc;

use gpui::{
    AnyView, App, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use state::Store;
use state::client::protocol::AgentPatch;
use theme::{ActiveTheme, FontExt, u, zoomed};
use ui::{Button, Logo, Variant, WindowDrag};

use crate::named;

/// Below this width the dark panel is left out.
const ONE_COLUMN: f32 = 900.0;

/// The compact form of an agent.
pub trait AgentForm {
    /// The form, which fills its parent's width.
    fn view(&self) -> AnyView;
    /// What "Create agent" stores, with typed text taken as it stands, or None
    /// while there is no name.
    fn patch(&self, cx: &App) -> Option<AgentPatch>;
}

/// Where the agent is saved, with the home folder written as `~`.
fn config_path() -> String {
    let folder = std::env::var("QUECTO_HARNESS_HOME").unwrap_or_default();
    if folder.is_empty() {
        return "~/.quecto-harness/config.json".into();
    }
    let path = format!("{}/config.json", folder.trim_end_matches('/'));
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => match path.strip_prefix(&format!("{home}/")) {
            Some(rest) => format!("~/{rest}"),
            None => path,
        },
        _ => path,
    }
}

pub struct Onboarding {
    store: Store,
    form: Rc<dyn AgentForm>,
    traffic_lights: bool,
    saving: bool,
    problem: String,
    _subscriptions: Vec<Subscription>,
}

impl Onboarding {
    pub fn new(
        store: Store,
        form: Rc<dyn AgentForm>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![cx.observe(&store.app, |_, _, cx| cx.notify())];
        Self {
            store,
            form,
            traffic_lights: false,
            saving: false,
            problem: String::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_traffic_lights(&mut self, on: bool) {
        self.traffic_lights = on;
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(patch) = self.form.patch(cx).filter(|_| !self.saving) else {
            return;
        };
        self.saving = true;
        self.problem.clear();
        let reply = self.store.add_agent(patch, cx);
        cx.spawn(async move |this, cx| {
            let answer = reply.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                if let Ok(Err(why)) = answer {
                    this.problem = if why.is_empty() {
                        "The harness did not accept that agent".into()
                    } else {
                        why
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn panel(&self, window: &Window, cx: &App) -> impl IntoElement {
        let zoom = cx.theme().zoom();
        let view = window.viewport_size();
        let (vw, vh) = (f32::from(view.width) / zoom, f32::from(view.height) / zoom);
        let t = cx.theme();
        let (bg, ink, foot, title) = (t.onboard_bg, t.onboard_ink, t.onboard_foot, t.on_dark);
        let size = (vw * 0.024).clamp(30.0, 38.0);
        let copy = (vw * 0.0105).clamp(15.0, 17.0);
        // `ch` is the width of a zero.
        let text = window.text_system();
        let font = text.resolve_font(&gpui::font(theme::SANS));
        let ch = text
            .ch_advance(font, zoomed(copy, cx))
            .unwrap_or(zoomed(copy * 0.6, cx));
        let tracking = zoomed(size * -0.015, cx);
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(u((vw * 0.34).max(420.0)))
            .h_full()
            .pt(u((vh * 0.09).clamp(64.0, 120.0)))
            .px(u((vw * 0.04).clamp(44.0, 72.0)))
            .pb(u((vh * 0.07).clamp(48.0, 88.0)))
            .bg(bg)
            .text_color(ink)
            .child(
                div()
                    .ml(u(-1.0))
                    .mb(u(30.0))
                    .child(Logo::new(168.0).wordmark(false).panel()),
            )
            .child(
                div()
                    .medium()
                    .text_size(u(size))
                    .line_height(u(size * 1.15))
                    .letter_spacing(tracking)
                    .text_color(title)
                    .child("Quecto Harness"),
            )
            .child(
                div()
                    .mt(u(22.0))
                    .max_w(ch * 30.0)
                    .text_size(u(copy))
                    .line_height(u(copy * 1.6))
                    .child(
                        "A small agent that reads, writes and runs commands in one project, \
                         using a model you host.",
                    ),
            )
            .child(div().flex_1().min_h(u(56.0)))
            .child(
                div()
                    .text_size(u(13.0))
                    .line_height(u(19.5))
                    .text_color(foot)
                    .child("Only talks to the servers you point it at."),
            )
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom = cx.theme().zoom();
        let vw = f32::from(window.viewport_size().width) / zoom;
        let wide = vw > ONE_COLUMN;
        let panel = wide.then(|| self.panel(window, cx).into_any_element());
        let ready = self.form.patch(cx).is_some() && !self.saving;
        let tracking = zoomed(27.0 * -0.015, cx);
        let t = cx.theme();
        let (page, ink, muted, crit) = (t.page, t.text, t.muted, t.crit);
        let form = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(u(460.0))
            .child(
                div()
                    .medium()
                    .text_size(u(27.0))
                    .line_height(u(33.75))
                    .letter_spacing(tracking)
                    .child("Create your first agent"),
            )
            .child(div().mt(u(31.5)).child(self.form.view()))
            .when(!self.problem.is_empty(), |d| {
                d.child(
                    div()
                        .mt(u(8.75))
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .text_color(crit)
                        .child(self.problem.clone()),
                )
            })
            .child(
                div().flex().mt(u(31.5)).child(named(
                    "onboarding.add_agent",
                    Button::new("create-agent")
                        .variant(Variant::Large)
                        .label(if self.saving {
                            "Saving"
                        } else {
                            "Create agent"
                        })
                        .disabled(!ready)
                        .on_click(cx.listener(|s, _, _, cx| s.create(cx))),
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .mt(u(28.0))
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(muted)
                    .gap_x(u(3.3))
                    .child("Saved to")
                    // The comma stays with the path, and the words after it
                    // wrap one by one.
                    .child(
                        div()
                            .flex()
                            .child(div().mono(cx).child(config_path()))
                            .child(","),
                    )
                    .children("changeable in the agents dialog.".split(' ')),
            );
        let page_box = div()
            .debug_selector(|| "onboarding.root".into())
            .relative()
            .w_full()
            .min_h_full()
            .flex_shrink_0()
            .flex()
            .bg(page)
            .text_color(ink)
            .children(panel)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .justify_center()
                    .px(u((vw * 0.05).clamp(32.0, 80.0)))
                    .py(u(60.0))
                    .child(form),
            )
            .when(self.traffic_lights, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(u(40.0))
                        .window_drag(),
                )
            });
        // A short window scrolls the whole page.
        div()
            .id("setup")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .bg(page)
            .child(page_box)
    }
}
