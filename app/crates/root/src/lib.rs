//! The window's frame: sidebar, header, transcript, dock and composer, with
//! the empty screen, first-run setup and the loading state in their places.
//! Other screens plug in through [`Slots`].

mod arrive;
mod bridge;

use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, StatefulInteractiveElement, StyleRefinement,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use loading::Loading;
use nav::{AgentForm, Header, Hero, Onboarding, SIDEBAR_WIDTH, Sidebar, SidebarEvent};
use state::Store;
use state::client::protocol::AgentPatch;
use state::client::protocol::WorkMode;
use theme::{ActiveTheme, u};
use ui::{Icon, IconButton, WindowDrag, overlay};

use arrive::{Arrive, Flight};

/// Below this width the sidebar leaves the page and opens over it.
const NARROW: f32 = 860.0;
/// Below this width the conversation and the panel cannot sit side by side.
const SIDE_BY_SIDE: f32 = 760.0;
const HEADER: f32 = 56.0;

/// Puts the caret in the composer.
pub type FocusComposer = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the other screens put into the frame. Each view reads what it needs
/// from the [`Store`]; a slot left empty draws nothing.
#[derive(Default)]
pub struct Slots {
    /// Fills the space under the header, over the composer.
    pub transcript: Option<AnyView>,
    /// Takes its parent's width and its own height. The same view serves the
    /// empty screen and the conversation: no items means the empty screen.
    pub composer: Option<AnyView>,
    /// Takes the caret as a new session starts.
    pub focus_composer: Option<FocusComposer>,
    /// Fills the panel beside the conversation while it is open. The frame
    /// owns its width and its left edge.
    pub dock: Option<AnyView>,
    /// Dialogs and anything else over the page. Each draws nothing while shut.
    pub overlays: Vec<AnyView>,
}

/// The compact agent form of settings, as onboarding takes it.
struct Form(Entity<settings::AgentPanel>);

impl AgentForm for Form {
    fn view(&self) -> AnyView {
        self.0.clone().into()
    }

    fn patch(&self, cx: &App) -> Option<AgentPatch> {
        self.0.read(cx).patch(cx)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    /// The macOS traffic lights sit over the top left of the window.
    pub traffic_lights: bool,
}

pub struct Root {
    store: Store,
    options: Options,
    sidebar: Entity<Sidebar>,
    header: Entity<Header>,
    hero: Entity<Hero>,
    onboarding: Entity<Onboarding>,
    glow: Entity<glow::Glow>,
    /// Shown until the server's state is here, and under the page as that fades in.
    loading: Option<Entity<Loading>>,
    arriving: Option<Task<()>>,
    transcript: Option<AnyView>,
    composer: Option<AnyView>,
    focus_composer: Option<FocusComposer>,
    dock: Option<AnyView>,
    overlays: Vec<AnyView>,
    focus: FocusHandle,
    /// The sidebar over a narrow window, on the overlay stack while out.
    drawer: Option<overlay::OverlayHandle>,
    narrow: bool,
    empty: bool,
    session: String,
    plan: bool,
    flight: Flight,
    toasts: bridge::Toasts,
    asked: bool,
    _subscriptions: Vec<Subscription>,
}

impl Root {
    pub fn new(
        store: Store,
        slots: Slots,
        options: Options,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let flight = Flight::default();
        // The composer is wrapped once, so it can travel between its two homes.
        let composer = slots.composer.map(|view| {
            let flight = flight.clone();
            AnyView::from(cx.new(|_| Arrive::new(view, flight)))
        });
        let form = Rc::new(Form(settings::AgentPanel::compact(&store, window, cx)));
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let header = cx.new(|cx| Header::new(store.clone(), window, cx));
        let hero = cx.new(|cx| Hero::new(store.clone(), composer.clone(), window, cx));
        let onboarding = cx.new(|cx| Onboarding::new(store.clone(), form, window, cx));
        let glow = cx.new(glow::Glow::new);
        let loading = (!store.app.read(cx).ready).then(|| loading::current(cx));
        let subscriptions = vec![
            cx.observe(&store.app, |r, _, cx| r.app_changed(cx)),
            cx.observe(&store.dock, |_, _, cx| cx.notify()),
            cx.observe(&store.session, |r, _, cx| r.session_changed(cx)),
            cx.observe(&store.prefs, |r, _, cx| r.prefs_changed(cx)),
            cx.observe(&store.toasts, |r, _, cx| r.toasts.sync(&r.store, cx)),
            cx.observe_in(&store.confirm, window, |r, _, window, cx| {
                bridge::confirm(&r.store, &mut r.asked, window, cx)
            }),
            cx.subscribe_in(&sidebar, window, |r, _, event, _, cx| match event {
                SidebarEvent::Collapse if r.drawer.is_some() => r.close_drawer(cx),
                SidebarEvent::Collapse => r.show_sidebar(false, cx),
                SidebarEvent::Left => r.close_drawer(cx),
            }),
            // Work done in an editor or a terminal while away shows on return.
            cx.observe_window_activation(window, |r, window, cx| {
                if window.is_window_active() && !r.store.app.read(cx).project_path.is_empty() {
                    r.store.load_git(cx);
                }
            }),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Keys stop at the window once what had focus is gone, so the frame
        // takes it back.
        let lost = cx.on_focus_lost(window, |r, window, cx| window.focus(&r.focus, cx));
        let mut subscriptions = subscriptions;
        subscriptions.push(lost);
        Self {
            store,
            options,
            sidebar,
            header,
            hero,
            onboarding,
            glow,
            loading,
            arriving: None,
            transcript: slots.transcript,
            composer,
            focus_composer: slots.focus_composer,
            dock: slots.dock,
            overlays: slots.overlays,
            focus,
            drawer: None,
            narrow: false,
            empty: true,
            session: String::new(),
            plan: false,
            flight,
            toasts: Default::default(),
            asked: false,
            _subscriptions: subscriptions,
        }
    }

    /// The page's light, which a capture holds still.
    pub fn glow(&self) -> &Entity<glow::Glow> {
        &self.glow
    }

    pub fn sidebar(&self) -> &Entity<Sidebar> {
        &self.sidebar
    }

    fn app_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let app = self.store.app.read(cx);
        let ready = app.ready;
        let Some(loading) = self.loading.clone().filter(|_| self.arriving.is_none()) else {
            return;
        };
        if !ready {
            return;
        }
        loading.update(cx, |l, cx| l.leave(cx));
        if cx.reduce_motion() {
            self.loading = None;
            return;
        }
        self.arriving = Some(cx.spawn(async |root, cx| {
            cx.background_executor().timer(loading::LEAVING).await;
            let _ = root.update(cx, |root, cx| {
                (root.loading, root.arriving) = (None, None);
                cx.notify();
            });
        }));
    }

    /// Streaming notifies every frame, so only what the frame draws counts.
    fn session_changed(&mut self, cx: &mut Context<Self>) {
        let session = self.store.session.read(cx);
        let empty = session.items.is_empty();
        let plan = session.work_mode == WorkMode::Plan;
        let id = session.id.clone();
        // A conversation that begins here rather than being fetched was sent
        // from the empty screen, and its composer drops into place.
        let sent = self.empty && !empty && session.opened.as_ref().is_none_or(|s| s.id != id);
        let mut moved = false;
        if empty != self.empty {
            self.empty = empty;
            moved = true;
            if empty {
                self.hero.update(cx, |h, cx| h.enter(cx));
            } else if sent && !cx.reduce_motion() {
                self.flight.leave();
            }
        }
        if plan != self.plan {
            self.plan = plan;
            theme::set_plan(cx, plan);
            moved = true;
        }
        if id != self.session {
            self.session = id;
            self.drawer = None;
            moved = true;
        }
        if moved {
            cx.notify();
        }
    }

    fn prefs_changed(&mut self, cx: &mut Context<Self>) {
        use state::prefs::ThemePref;
        let pref = match self.store.prefs.read(cx).theme {
            ThemePref::System => theme::SchemePref::System,
            ThemePref::Light => theme::SchemePref::Light,
            ThemePref::Dark => theme::SchemePref::Dark,
        };
        if pref != cx.theme().pref() {
            theme::set_pref(cx, pref);
        }
        cx.notify();
    }

    fn show_sidebar(&mut self, on: bool, cx: &mut Context<Self>) {
        self.store.app.update(cx, |a, cx| {
            a.sidebar = on;
            cx.notify();
        });
    }

    fn open_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer.is_none() {
            let root = cx.weak_entity();
            self.drawer = Some(overlay::push(window, cx, move |_, cx| {
                let _ = root.update(cx, |r, cx| r.close_drawer(cx));
            }));
            cx.notify();
        }
    }

    fn close_drawer(&mut self, cx: &mut Context<Self>) {
        if self.drawer.take().is_some() {
            cx.notify();
        }
    }

    fn open_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.narrow {
            self.open_drawer(window, cx);
        } else {
            self.show_sidebar(true, cx);
        }
    }

    /// New session, Routines and Search answer anywhere on the page while no
    /// dialog is open and setup is done.
    fn page_key_free(&self, window: &mut Window, cx: &mut App) -> bool {
        let app = self.store.app.read(cx);
        let ready = app.ready && !app.agents.is_empty();
        ready && (self.drawer.is_some() || !overlay::any_open(window, cx))
    }

    fn new_session(&mut self, _: &ui::NewSession, window: &mut Window, cx: &mut Context<Self>) {
        if !self.page_key_free(window, cx) {
            return;
        }
        self.close_drawer(cx);
        self.store.new_session(cx);
        // The composer takes the caret once it is on the empty screen.
        if let Some(focus) = self.focus_composer.clone() {
            window.on_next_frame(move |window, cx| focus(window, cx));
        }
    }

    fn show_routines(&mut self, _: &ui::ShowRoutines, window: &mut Window, cx: &mut Context<Self>) {
        if !self.page_key_free(window, cx) {
            return;
        }
        self.close_drawer(cx);
        self.store.app.update(cx, |a, cx| {
            a.routines_open = true;
            cx.notify();
        });
    }

    fn search(&mut self, _: &ui::SearchSessions, window: &mut Window, cx: &mut Context<Self>) {
        if !self.page_key_free(window, cx) {
            return;
        }
        if self.narrow || !self.store.app.read(cx).sidebar {
            self.open_sidebar(window, cx);
        }
        self.sidebar.update(cx, |s, cx| s.open_search(window, cx));
    }

    fn sidebar_view(&self) -> AnyElement {
        let mut style = StyleRefinement::default();
        style.size.width = Some(u(SIDEBAR_WIDTH).into());
        style.size.height = Some(gpui::relative(1.0).into());
        style.flex_shrink = Some(0.0);
        AnyView::from(self.sidebar.clone())
            .cached(style)
            .into_any_element()
    }

    /// The sidebar's toggle and New session, at the top left while it is away.
    fn top_tools(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = self.options.traffic_lights && !window.is_fullscreen();
        div()
            .absolute()
            .top(u(15.0))
            .left(u(if inset { 88.0 } else { 16.0 }))
            .flex()
            .gap(u(6.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div().debug_selector(|| "sidebar.open".into()).child(
                    IconButton::new("open-sidebar", Icon::SidebarSimple, "Open sidebar")
                        .on_click(cx.listener(|r, _, window, cx| r.open_sidebar(window, cx))),
                ),
            )
            .child(
                IconButton::new("top-new-session", Icon::PlusCircle, "New session")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ui::NewSession), cx)),
            )
    }

    /// The crowded flag for a window of this width, and the panel beside the
    /// conversation when it is open. Shared by the conversation and the empty
    /// screen, which carry the same header and dock.
    fn panel_side(
        &mut self,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dock = self.store.dock.read(cx);
        let (panel, wide) = (dock.panel, dock.wide);
        let crowded = width < SIDE_BY_SIDE;
        if crowded != dock.crowded {
            let entity = self.store.dock.clone();
            cx.defer(move |cx| {
                entity.update(cx, |d, cx| {
                    d.crowded = crowded;
                    cx.notify();
                })
            });
        }
        let full = wide || crowded;
        let t = cx.theme();
        let (page, hair) = (t.page, t.hair);
        let zoom = t.zoom();
        let window_width = f32::from(window.viewport_size().width) / zoom;
        panel.then(|| {
            let side = div()
                .debug_selector(|| "dock.root".into())
                .flex()
                .flex_col()
                .min_h(px(0.0))
                .bg(page)
                .children(self.dock.clone());
            if full {
                side.flex_1().min_w(px(0.0))
            } else {
                side.flex_shrink_0()
                    .w(u((window_width * 0.38).clamp(400.0, 820.0)))
                    .border_l(u(1.0))
                    .border_color(hair)
            }
            .into_any_element()
        })
    }

    /// Whether the panel takes the whole width, hiding what it sits beside.
    fn panel_full(&self, width: f32, cx: &App) -> bool {
        let dock = self.store.dock.read(cx);
        dock.panel && (dock.wide || width < SIDE_BY_SIDE)
    }

    /// The header over the conversation and the panel. `width` is theirs.
    fn conversation(
        &mut self,
        width: f32,
        away: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lights = self.options.traffic_lights;
        self.header
            .update(cx, |h, cx| h.set_frame(width, away, lights, cx));
        let side = self.panel_side(width, window, cx);
        let hidden = self.panel_full(width, cx);
        let mut header_style = StyleRefinement::default();
        header_style.size.width = Some(gpui::relative(1.0).into());
        header_style.size.height = Some(u(HEADER).into());
        header_style.flex_shrink = Some(0.0);
        let column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .children(self.transcript.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .flex_shrink_0()
                    .px(u(21.0))
                    .pt(u(7.0))
                    .pb(u(17.5))
                    .child(
                        div()
                            .w_full()
                            .max_w(u(820.0))
                            .children(self.composer.clone()),
                    ),
            );
        // Hidden rather than dropped: the composer keeps what is typed, since
        // its view lives on.
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(AnyView::from(self.header.clone()).cached(header_style))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .when(!hidden, |d| d.child(column))
                    .children(side),
            )
            .into_any_element()
    }

    /// The empty screen under the same header: the project as the title, and
    /// the dock beside it when a section is open.
    fn empty_page(
        &mut self,
        width: f32,
        away: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lights = self.options.traffic_lights;
        self.header
            .update(cx, |h, cx| h.set_frame(width, away, lights, cx));
        let side = self.panel_side(width, window, cx);
        let hidden = self.panel_full(width, cx);
        let mut header_style = StyleRefinement::default();
        header_style.size.width = Some(gpui::relative(1.0).into());
        header_style.size.height = Some(u(HEADER).into());
        header_style.flex_shrink = Some(0.0);
        let hero = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(self.hero.clone())
            .when(lights, |d| {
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
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(AnyView::from(self.header.clone()).cached(header_style))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .when(!hidden, |d| d.child(hero))
                    .children(side),
            )
            .into_any_element()
    }

    fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let zoom = cx.theme().zoom();
        let width = f32::from(window.viewport_size().width) / zoom;
        let narrow = width < NARROW;
        if narrow != self.narrow {
            self.narrow = narrow;
            self.drawer = None;
        }
        let away = narrow || !self.store.app.read(cx).sidebar;
        let drawer = self.drawer.is_some() && narrow;
        let lights = self.options.traffic_lights;
        self.sidebar.update(cx, |s, cx| {
            if away && !drawer {
                s.reset(cx);
            }
            s.set_overlay(drawer, cx);
            s.set_traffic_lights(lights, cx);
        });
        let main_width = width - if away { 0.0 } else { SIDEBAR_WIDTH };
        let body = if self.empty {
            if self.store.app.read(cx).project_path.is_empty() {
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(self.hero.clone())
                    .into_any_element()
            } else {
                self.empty_page(main_width, away, window, cx)
            }
        } else {
            self.conversation(main_width, away, window, cx)
        };
        let tools = away.then(|| self.top_tools(window, cx).into_any_element());
        let (page, ink, scrim) = (cx.theme().page, cx.theme().text, cx.theme().scrim_1);
        let main = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .child(self.glow.clone()),
            )
            .child(body)
            .children(tools);
        div()
            .debug_selector(|| "app.root".into())
            .relative()
            .flex()
            .size_full()
            .bg(page)
            .text_color(ink)
            .when(!away, |d| d.child(self.sidebar_view()))
            .child(main)
            .when(drawer, |d| {
                d.child(
                    div()
                        .id("drawer-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(scrim)
                        .on_click(cx.listener(|r, _, _, cx| r.close_drawer(cx))),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .flex()
                        .occlude()
                        .child(self.sidebar_view()),
                )
            })
            .into_any_element()
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.store.app.read(cx);
        let (ready, setup) = (app.ready, app.agents.is_empty());
        let body = if !ready {
            div()
                .size_full()
                .children(self.loading.clone())
                .into_any_element()
        } else if setup {
            let lights = self.options.traffic_lights;
            self.onboarding
                .update(cx, |o, _| o.set_traffic_lights(lights));
            self.onboarding.clone().into_any_element()
        } else {
            self.page(window, cx)
        };
        let body = match self.loading.clone().filter(|_| ready) {
            Some(loading) => {
                let page = loading.read(cx).reveal(body);
                div()
                    .relative()
                    .size_full()
                    .child(div().absolute().inset_0().child(loading))
                    .child(page)
                    .into_any_element()
            }
            None => body,
        };
        div()
            .key_context("Root")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .min_h(px(0.0))
            .on_action(cx.listener(Self::new_session))
            .on_action(cx.listener(Self::show_routines))
            .on_action(cx.listener(Self::search))
            .child(body)
            .children(self.overlays.clone())
            .child(ui::overlays(window, cx))
    }
}
