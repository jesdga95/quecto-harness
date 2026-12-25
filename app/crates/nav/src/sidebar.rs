//! Projects and their sessions, search, and the entries around them. The list
//! is virtualised: only the rows on screen are built.

mod rows;

use std::collections::{BTreeSet, HashMap};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, InteractiveElement,
    IntoElement, ListAlignment, ListState, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, list, prelude::FluentBuilder,
    px,
};
use gpui_base::input::{InputEvent, InputState};
use state::Store;
use state::keys;
use theme::{ActiveTheme, FontExt, u, zoomed};
use ui::{Icon, IconButton, Logo, TextField, WindowDrag, focus_ring, focus_visible};

use crate::theme_button::ThemeButton;
use crate::{SIDEBAR_WIDTH, named};
use rows::{Key, Row};

/// How many sessions a project shows before it offers the rest.
const SHOWN: usize = 10;

pub enum SidebarEvent {
    /// The button at the top: hide the sidebar, or close the drawer.
    Collapse,
    /// An entry that opens a dialog was used, so a drawer puts itself away.
    Left,
}

struct Search {
    input: Entity<InputState>,
    _events: Subscription,
}

struct Rename {
    session: String,
    input: Entity<InputState>,
    _events: Subscription,
}

#[derive(Clone, PartialEq)]
struct Drop {
    path: String,
    before: bool,
}

/// A carried project held by an edge of the list, which scrolls under it.
struct Edge {
    list: Bounds<Pixels>,
    at: Point<Pixels>,
    _ticks: gpui::Task<()>,
}

pub struct Sidebar {
    store: Store,
    /// Over the page as a drawer, where the top button closes it.
    pub(crate) overlay: bool,
    traffic_lights: bool,
    search: Option<Search>,
    query: String,
    rename: Option<Rename>,
    rows: Vec<Row>,
    list: ListState,
    focus: HashMap<Key, (FocusHandle, FocusHandle)>,
    menus_open: BTreeSet<Key>,
    dragging: Option<String>,
    drop: Option<Drop>,
    /// Holds Escape for as long as a project is being carried.
    carrying: Option<ui::overlay::OverlayHandle>,
    edge: Option<Edge>,
    seen: (String, bool, bool),
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(store: Store, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&store.app, |s, _, cx| s.changed(cx)),
            cx.observe(&store.prefs, |s, _, cx| s.changed(cx)),
            cx.observe(&store.session, |s, _, cx| {
                // Streaming notifies every frame; only what a row shows matters.
                let seen = s.session_marks(cx);
                if seen != s.seen {
                    s.seen = seen;
                    s.changed(cx);
                }
            }),
            cx.observe(&store.procs, |s, _, cx| {
                let seen = s.session_marks(cx);
                if seen != s.seen {
                    s.seen = seen;
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            store,
            overlay: false,
            traffic_lights: false,
            search: None,
            query: String::new(),
            rename: None,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            focus: HashMap::new(),
            menus_open: BTreeSet::new(),
            dragging: None,
            drop: None,
            carrying: None,
            edge: None,
            seen: Default::default(),
            _subscriptions: subscriptions,
        };
        this.changed(cx);
        this
    }

    pub fn set_overlay(&mut self, overlay: bool, cx: &mut Context<Self>) {
        if self.overlay != overlay {
            self.overlay = overlay;
            cx.notify();
        }
    }

    /// Whether the window's traffic lights sit over the top row.
    pub fn set_traffic_lights(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.traffic_lights != on {
            self.traffic_lights = on;
            cx.notify();
        }
    }

    /// Puts the search and a rename away, as a sidebar that left the page
    /// comes back without them.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        if self.search.is_some() || self.rename.is_some() {
            (self.search, self.rename) = (None, None);
            self.query.clear();
            self.changed(cx);
        }
    }

    /// The scrolling list, for a speed test.
    pub fn list_state(&self) -> &ListState {
        &self.list
    }

    fn session_marks(&self, cx: &App) -> (String, bool, bool) {
        let session = self.store.session.read(cx);
        let app = self.store.app.read(cx);
        let procs = self.store.procs.read(cx);
        (
            session.id.clone(),
            state::derived::needs_you(&session.id, app, session)
                || state::derived::is_working(&session.id, app, session),
            state::derived::has_background(&session.id, app, session, procs),
        )
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let input = ui::input::line_state("Search sessions", window, cx);
            let events = cx.subscribe_in(&input, window, |s, input, event, _, cx| match event {
                InputEvent::Change => {
                    s.query = input.read(cx).value().trim().to_lowercase();
                    s.changed(cx);
                }
                // Leaving the field empty puts the rows back.
                InputEvent::Blur if s.query.is_empty() => s.close_search(cx),
                _ => {}
            });
            self.search = Some(Search {
                input,
                _events: events,
            });
        }
        if let Some(search) = &self.search {
            search.input.update(cx, |i, cx| i.focus(window, cx));
        }
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        self.query.clear();
        self.changed(cx);
    }

    fn start_rename(
        &mut self,
        session: String,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = ui::input::line_state("", window, cx);
        let title = title.to_owned();
        input.update(cx, |i, cx| {
            i.set_value(title, window, cx);
            i.focus(window, cx);
        });
        let events = cx.subscribe_in(&input, window, |s, input, event, _, cx| match event {
            InputEvent::PressEnter { .. } => {
                let title = input.read(cx).value().to_string();
                if let Some(rename) = s.rename.take() {
                    drop_reply(s.store.rename_session(rename.session, title, cx));
                }
                s.changed(cx);
            }
            InputEvent::Blur => {
                s.rename = None;
                s.changed(cx);
            }
            _ => {}
        });
        self.rename = Some(Rename {
            session,
            input,
            _events: events,
        });
        self.changed(cx);
    }

    /// Rebuilds the rows and tells the list which of them moved.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let rows = self.build(cx);
        let same = self
            .rows
            .iter()
            .zip(&rows)
            .take_while(|(a, b)| a.same_shape(b))
            .count();
        let tail = self.rows[same..]
            .iter()
            .rev()
            .zip(rows[same..].iter().rev())
            .take_while(|(a, b)| a.same_shape(b))
            .count();
        if same + tail != self.rows.len() || self.rows.len() != rows.len() {
            let handles: Vec<Option<FocusHandle>> = rows[same..rows.len() - tail]
                .iter()
                .map(|r| Some(self.focus_of(&r.key, cx).0))
                .collect();
            self.list
                .splice_focusable(same..self.rows.len() - tail, handles);
        }
        self.rows = rows;
        cx.notify();
    }

    /// The handles of a row's button and of its menu.
    fn focus_of(&mut self, key: &Key, cx: &mut App) -> (FocusHandle, FocusHandle) {
        self.focus
            .entry(key.clone())
            .or_insert_with(|| (cx.focus_handle().tab_stop(true), cx.focus_handle()))
            .clone()
    }

    fn render_brand(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = self.traffic_lights && !window.is_fullscreen();
        let t = cx.theme();
        let (accent_bg, accent, ink) = (t.accent_bg, t.accent, t.text);
        let label = if self.overlay {
            "Close sidebar"
        } else {
            "Collapse sidebar"
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(7.0))
            .h(u(56.0))
            .pr(u(15.0))
            .pl(u(if inset { 92.0 } else { 17.5 }))
            .when(self.traffic_lights, |d| d.window_drag())
            .map(|d| {
                if inset {
                    // The lights take the mark's room, so the name stands alone.
                    d.child(
                        div()
                            .medium()
                            .text_size(u(12.0))
                            .line_height(u(18.0))
                            .text_color(ink)
                            .child(ui::tracked("QUECTO", 12.0, 0.18, cx)),
                    )
                } else {
                    d.child(Logo::new(24.0).text(12.0)).child(
                        div()
                            .flex_shrink_0()
                            .pl(u(8.0))
                            .pr(u(7.0))
                            .py(u(2.0))
                            .rounded(u(6.0))
                            .bg(accent_bg)
                            .text_color(accent)
                            .medium()
                            .text_size(u(9.5))
                            .line_height(u(9.5 * 1.35))
                            .child(ui::tracked("HARNESS", 9.5, 0.14, cx)),
                    )
                }
            })
            .child(div().flex_1())
            .child(
                named(
                    "sidebar.collapse",
                    IconButton::new("collapse", Icon::SidebarSimple, label)
                        .no_tooltip()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Collapse))),
                )
                // A press on the button is not the start of a window drag.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            )
    }

    /// New session, Search and Routines.
    #[allow(clippy::too_many_arguments)]
    fn entry(
        &mut self,
        name: &'static str,
        icon: Icon,
        label: &'static str,
        key: &'static str,
        meta: Option<SharedString>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.focus_of(&Key::Entry(name), cx).0;
        let ringed = focus_visible(&focus, window);
        let t = cx.theme();
        let (ink, ink_2, muted, wash, border, surface, accent) = (
            t.text, t.text_2, t.muted, t.wash, t.border, t.surface, t.accent,
        );
        let kbd = div()
            .flex_shrink_0()
            .ml_auto()
            .px(u(5.0))
            .py(u(1.0))
            .rounded(u(5.0))
            .border(u(1.0))
            .border_color(border)
            .bg(surface)
            .mono(cx)
            .text_size(u(10.5))
            .line_height(u(15.75))
            .text_color(muted)
            .when(!ringed, |d| {
                d.invisible().group_hover(name, |s| s.visible())
            })
            .child(key);
        let waiting = meta.is_some();
        div()
            .id(name)
            .debug_selector(move || name.into())
            .group(name)
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(10.0))
            .h(u(34.0))
            .px(u(8.0))
            .rounded(u(10.0))
            .text_size(u(13.5))
            .line_height(u(20.25))
            .text_color(ink)
            .cursor_pointer()
            .hover(move |s| s.bg(wash))
            .track_focus(&focus)
            .child(icon.size(17.0).color(ink_2))
            .child(label)
            .when_some(meta, |d, meta| {
                d.child(
                    div()
                        .ml_auto()
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(muted)
                        .child(meta),
                )
            })
            .child(if waiting { kbd.ml_0() } else { kbd })
            .when(ringed, |d| d.child(focus_ring(accent, 10.0, 0.0)))
            .on_click(cx.listener(move |s, _, window, cx| on_click(s, window, cx)))
            .into_any_element()
    }

    fn render_top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top = div().flex().flex_col().flex_shrink_0().px(u(10.5));
        if let Some(search) = &self.search {
            let input = search.input.clone();
            let focused = gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window);
            let t = cx.theme();
            let (border, edge, surface, muted, ink, surface_2) = (
                t.border,
                t.edge_focus,
                t.surface,
                t.muted,
                t.text,
                t.surface_2,
            );
            return top.child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .h(u(34.0))
                    .pl(u(8.0))
                    .pr(u(5.0))
                    .rounded(u(10.0))
                    .border(u(1.0))
                    .border_color(if focused { edge } else { border })
                    .bg(surface)
                    .text_color(muted)
                    .capture_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                        if e.keystroke.key == "escape" {
                            s.close_search(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(Icon::MagnifyingGlass.size(17.0))
                    .child(
                        div()
                            .debug_selector(|| "sidebar.search_field".into())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(u(13.0))
                            .line_height(u(19.5))
                            .text_color(ink)
                            .child(TextField::new(&input).bare()),
                    )
                    .child(
                        div()
                            .id("search-close")
                            .debug_selector(|| "sidebar.search_close".into())
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(u(20.0))
                            .rounded(u(6.0))
                            .cursor_pointer()
                            .aria_label("Close the search")
                            .hover(move |s| s.bg(surface_2).text_color(ink))
                            .child(Icon::X.size(13.0))
                            .on_click(cx.listener(|s, _, _, cx| s.close_search(cx))),
                    ),
            );
        }
        let waiting = self
            .store
            .app
            .read(cx)
            .routines
            .iter()
            .flat_map(|r| &r.runs)
            .filter(|r| r.state.as_deref() == Some("waiting"))
            .count();
        let new = self.entry(
            "sidebar.new_session",
            Icon::PlusCircle,
            "New session",
            keys::NEW_SESSION.label,
            None,
            |_, window, cx| window.dispatch_action(Box::new(ui::NewSession), cx),
            window,
            cx,
        );
        let search = self.entry(
            "sidebar.search",
            Icon::MagnifyingGlass,
            "Search",
            keys::SEARCH.label,
            None,
            |s, window, cx| s.open_search(window, cx),
            window,
            cx,
        );
        let routines = self.entry(
            "sidebar.routines",
            Icon::Clock,
            "Routines",
            keys::ROUTINES.label,
            (waiting > 0).then(|| format!("{waiting} waiting").into()),
            |s, _, cx| {
                s.store.app.update(cx, |a, cx| {
                    a.routines_open = true;
                    cx.notify();
                });
                cx.emit(SidebarEvent::Left);
            },
            window,
            cx,
        );
        top.child(new).child(search).child(routines)
    }

    fn render_footer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus_of(&Key::Entry("sidebar.settings"), cx).0;
        let ringed = focus_visible(&focus, window);
        let t = cx.theme();
        let (hair, ink_2, muted, wash, accent) = (t.hair, t.text_2, t.muted, t.wash, t.accent);
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(7.0))
            .border_t(u(1.0))
            .border_color(hair)
            .pt(u(5.25))
            .pr(u(15.0))
            .pb(u(7.0))
            .pl(u(10.5))
            .child(
                div()
                    .id("settings")
                    .debug_selector(|| "sidebar.settings".into())
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .gap(u(8.0))
                    .px(u(8.0))
                    .py(u(6.0))
                    .rounded(u(10.0))
                    .text_size(u(13.0))
                    .line_height(u(19.5))
                    .text_color(ink_2)
                    .cursor_pointer()
                    .hover(move |s| s.bg(wash))
                    .track_focus(&focus)
                    .child(Icon::Gear.size(15.0).color(muted))
                    .child("Settings")
                    .when(ringed, |d| d.child(focus_ring(accent, 10.0, 0.0)))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.store.app.update(cx, |a, cx| {
                            a.settings_at = "general".into();
                            cx.notify();
                        });
                        cx.emit(SidebarEvent::Left);
                    })),
            )
            .child(ThemeButton)
    }
}

/// A save's answer is shown by the store itself.
fn drop_reply<T>(_: state::Reply<T>) {}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            (self.dragging, self.drop, self.carrying, self.edge) = (None, None, None, None);
        }
        let brand = self.render_brand(window, cx).into_any_element();
        let top = self.render_top(window, cx).into_any_element();
        let footer = self.render_footer(window, cx).into_any_element();
        let add_focus_name = "sidebar.add_project";
        let t = cx.theme();
        let (panel, hair, muted) = (t.panel, t.hair, t.muted);
        let projects = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(3.5))
            .pt(u(10.5))
            .pr(u(15.0))
            .pb(u(5.25))
            .pl(u(17.5))
            .child(
                div()
                    .flex_1()
                    .medium()
                    .text_size(u(11.0))
                    .line_height(u(16.5))
                    .text_color(muted)
                    .child(ui::tracked("PROJECTS", 11.0, 0.08, cx)),
            )
            .child(named(
                add_focus_name,
                IconButton::new("add-project", Icon::FolderPlus, "Add project")
                    .no_tooltip()
                    .on_click(cx.listener(|s, _, _, cx| s.store.pick_and_add_project(cx))),
            ));
        let view = cx.entity();
        let rows = list(self.list.clone(), move |ix, window, cx| {
            view.update(cx, |s, cx| s.render_row(ix, window, cx))
        })
        .size_full();
        let bar = gpui_base::Scrollbar::vertical(&self.list)
            .mode(gpui_base::ScrollbarMode::Scrolling)
            .styles(|styles| {
                let (width, radius, inset) = (zoomed(6.0, cx), zoomed(3.0, cx), zoomed(2.0, cx));
                let thumb = move |t: gpui_base::ScrollbarThumbStyle| {
                    t.bg(muted).width(width).radius(radius).inset(inset)
                };
                styles
                    .track(|t| {
                        t.bg(gpui::transparent_black())
                            .border_color(gpui::transparent_black())
                    })
                    .thumb(thumb)
                    .thumb_hover(thumb)
                    .thumb_active(thumb)
            });
        div()
            .debug_selector(|| "sidebar.root".into())
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(u(SIDEBAR_WIDTH))
            .h_full()
            .bg(panel)
            .border_r(u(1.0))
            .border_color(hair)
            .text_color(cx.theme().text)
            .child(brand)
            .child(top)
            .child(projects)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .debug_selector(|| "sidebar.list".into())
                    .on_drag_move(cx.listener(
                        |s, e: &gpui::DragMoveEvent<rows::DragProject>, _, cx| {
                            s.carried_over(e.bounds, e.event.position, cx);
                        },
                    ))
                    .child(rows)
                    .child(bar),
            )
            .child(footer)
    }
}
