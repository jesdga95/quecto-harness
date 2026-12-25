//! The rows of the project list and how each is drawn.

use std::time::Duration;

use gpui::{
    AnyElement, AppContext, Bounds, Context, DragMoveEvent, Empty, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use state::derived;
use theme::{ActiveTheme, FontExt, u};
use ui::{
    Choice, ConfirmRequest, Icon, Mark, MarkKind, RowMenu, TextField, focus_ring, focus_visible,
};

use super::{Drop, Edge, SHOWN, Sidebar};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Key {
    Entry(&'static str),
    Project(String),
    Session(String),
    Rename(String),
    More(String),
}

#[derive(Debug, Clone)]
pub(super) struct Row {
    pub key: Key,
    /// The project the row belongs to.
    pub path: String,
    pub title: SharedString,
    /// The space under the row, in CSS pixels.
    pub bottom: f32,
    /// How many sessions "Show more" holds back.
    pub hidden: usize,
    pub open: bool,
}

impl Row {
    fn new(key: Key, path: &str, title: SharedString) -> Self {
        Row {
            key,
            path: path.to_owned(),
            title,
            bottom: 3.0,
            hidden: 0,
            open: false,
        }
    }

    /// Whether the two take the same room in the list.
    pub(super) fn same_shape(&self, other: &Row) -> bool {
        self.key == other.key && self.bottom == other.bottom
    }
}

/// How near an edge of the list a carried project scrolls it, and the most it
/// moves in a tick, in CSS pixels.
const EDGE: f32 = 20.0;
const STEP: f32 = 12.0;
const TICK: Duration = Duration::from_millis(16);

/// How far the list moves in a tick with the pointer at `at`: faster nearer
/// the edge, and not at all outside the list.
fn edge_step(list: Bounds<Pixels>, at: Point<Pixels>, zoom: f32) -> f32 {
    if !list.contains(&at) {
        return 0.0;
    }
    let belt = EDGE * zoom;
    let near = |distance: Pixels| ((belt - f32::from(distance)) / belt).max(0.0);
    (near(list.bottom() - at.y) - near(at.y - list.top())) * STEP * zoom
}

/// A project being carried to another place in the list.
pub(super) struct DragProject(String);

impl Sidebar {
    pub(super) fn build(&self, cx: &Context<Self>) -> Vec<Row> {
        let app = self.store.app.read(cx);
        let prefs = self.store.prefs.read(cx);
        let open_session = self.store.session.read(cx).id.as_str();
        let query = self.query.as_str();
        let renaming = self.rename.as_ref().map(|r| r.session.as_str());
        let mut rows = Vec::new();
        for project in &app.projects {
            let path = &project.path;
            let sessions: Vec<_> = app
                .sessions_of(path)
                .iter()
                .filter(|s| query.is_empty() || s.title.to_lowercase().contains(query))
                .collect();
            if !query.is_empty()
                && sessions.is_empty()
                && !project.name.to_lowercase().contains(query)
            {
                continue;
            }
            // A search shows every match, folded or not.
            let folded = query.is_empty() && prefs.folded_projects.contains(path);
            let mut head = Row::new(
                Key::Project(path.clone()),
                path,
                project.name.clone().into(),
            );
            head.open = !folded;
            rows.push(head);
            if folded || sessions.is_empty() {
                if let Some(last) = rows.last_mut() {
                    last.bottom += 7.0;
                }
                continue;
            }
            let expanded = prefs.expanded_projects.contains(path);
            let open_at = sessions.iter().position(|s| s.id == open_session);
            let shown = if !query.is_empty() || expanded {
                sessions.len()
            } else {
                SHOWN.max(open_at.map_or(0, |i| i + 1)).min(sessions.len())
            };
            for session in &sessions[..shown] {
                let key = if renaming == Some(session.id.as_str()) {
                    Key::Rename(session.id.clone())
                } else {
                    Key::Session(session.id.clone())
                };
                rows.push(Row::new(key, path, session.title.clone().into()));
            }
            let more = query.is_empty() && sessions.len() > if expanded { SHOWN } else { shown };
            if more {
                let mut row = Row::new(Key::More(path.clone()), path, SharedString::default());
                row.bottom = 0.0;
                row.hidden = sessions.len() - shown;
                row.open = expanded;
                rows.push(row);
            }
            if let Some(last) = rows.last_mut() {
                last.bottom += 10.0;
            }
        }
        rows
    }

    pub(super) fn render_row(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else {
            return Empty.into_any_element();
        };
        let first = matches!(row.key, Key::Project(_));
        let last = self.rows.get(ix + 1).is_none_or(|n| n.path != row.path);
        let inner = match &row.key {
            Key::Project(_) => self.project_row(&row, window, cx),
            Key::Session(id) => self.session_row(&row, id.clone(), window, cx),
            Key::Rename(_) => self.rename_row(cx),
            Key::More(_) => self.more_row(&row, window, cx),
            Key::Entry(_) => Empty.into_any_element(),
        };
        let dragged = self.dragging.as_ref() == Some(&row.path);
        let line = self
            .drop
            .as_ref()
            .filter(|d| d.path == row.path && if d.before { first } else { last })
            .map(|d| d.before);
        let (accent, panel) = (cx.theme().accent, cx.theme().panel);
        let path = row.path.clone();
        let carry = self.query.is_empty();
        let end = ix + 1 == self.rows.len();
        div()
            .id(("row", ix))
            .relative()
            .w_full()
            .px(u(10.5))
            .when(ix == 0, |d| d.pt(u(3.5)))
            .pb(u(row.bottom + if end { 10.5 } else { 0.0 }))
            .when(dragged, |d| d.group_opacity(0.4))
            .child(inner)
            .when(carry, |d| {
                let over = path.clone();
                d.on_drag_move(
                    cx.listener(move |s, e: &DragMoveEvent<DragProject>, _, cx| {
                        if !e.bounds.contains(&e.event.position) {
                            return;
                        }
                        let dragged = e.drag(cx).0.clone();
                        s.aim(&dragged, &over, e.event.position.y, cx);
                    }),
                )
                .on_drop(cx.listener(|s, d: &DragProject, _, cx| s.drop_project(&d.0, cx)))
            })
            .when_some(line, |d, before| {
                // A line across the gap between two groups, capped with a ring.
                let line = div()
                    .debug_selector(|| "sidebar.drop_line".into())
                    .absolute()
                    .left(u(20.5))
                    .right(u(16.5))
                    .h(u(2.0))
                    .rounded(u(1.0))
                    .bg(accent)
                    .child(
                        div()
                            .absolute()
                            .left(u(-6.0))
                            .top(u(-3.0))
                            .size(u(8.0))
                            .rounded(u(4.0))
                            .border(u(2.0))
                            .border_color(accent)
                            .bg(panel),
                    );
                d.child(if before {
                    line.top(u(-5.0))
                } else {
                    line.bottom(u(3.0))
                })
            })
            .into_any_element()
    }

    /// Marks where `dragged` lands with the pointer at `y` over `over`'s group.
    fn aim(&mut self, dragged: &str, over: &str, y: Pixels, cx: &mut Context<Self>) {
        let target = (dragged != over).then(|| Drop {
            path: over.to_owned(),
            before: self.before_middle(over, y),
        });
        if self.drop != target {
            self.drop = target;
            cx.notify();
        }
    }

    pub(super) fn carried_over(
        &mut self,
        list: Bounds<Pixels>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        // Outside the list there is no place to drop.
        if !list.contains(&at) && self.drop.take().is_some() {
            cx.notify();
        }
        if edge_step(list, at, cx.theme().zoom()) == 0.0 {
            self.edge = None;
        } else if let Some(edge) = &mut self.edge {
            (edge.list, edge.at) = (list, at);
        } else {
            let ticks = cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if view.update(cx, |s, cx| s.autoscroll(cx)).is_err() {
                        break;
                    }
                }
            });
            self.edge = Some(Edge {
                list,
                at,
                _ticks: ticks,
            });
        }
    }

    /// One tick of the list moving under a pointer that may be still.
    fn autoscroll(&mut self, cx: &mut Context<Self>) {
        let Some((list, at)) = self.edge.as_ref().map(|e| (e.list, e.at)) else {
            return;
        };
        let Some(dragged) = self.dragging.clone().filter(|_| cx.has_active_drag()) else {
            self.edge = None;
            return;
        };
        self.list
            .scroll_by(px(edge_step(list, at, cx.theme().zoom())));
        let under = (0..self.rows.len()).find(|&i| {
            self.list
                .bounds_for_item(i)
                .is_some_and(|b| b.contains(&at))
        });
        if let Some(over) = under.map(|i| self.rows[i].path.clone()) {
            self.aim(&dragged, &over, at.y, cx);
        }
        cx.notify();
    }

    /// Whether `y` is in the upper half of the project's whole group. Rows
    /// scrolled out have no bounds, so each counts as one that is in view.
    fn before_middle(&self, path: &str, y: Pixels) -> bool {
        let group: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.rows[i].path == path)
            .collect();
        let mut seen = group
            .iter()
            .filter_map(|&i| self.list.bounds_for_item(i).map(|b| (i, b)));
        let (Some(&first), Some(&last)) = (group.first(), group.last()) else {
            return true;
        };
        let Some(head) = seen.next() else {
            return true;
        };
        let tail = seen.next_back().unwrap_or(head);
        let height = head.1.size.height;
        let top = head.1.top() - height * (head.0 - first) as f32;
        let bottom = tail.1.bottom() + height * (last - tail.0) as f32;
        y < top + (bottom - top) / 2.0
    }

    fn drop_project(&mut self, from: &str, cx: &mut Context<Self>) {
        let Some(place) = self.drop.take() else {
            return;
        };
        self.dragging = None;
        let paths: Vec<String> = self
            .store
            .app
            .read(cx)
            .projects
            .iter()
            .map(|p| p.path.clone())
            .collect();
        let mut next: Vec<String> = paths.iter().filter(|p| *p != from).cloned().collect();
        let Some(at) = next.iter().position(|p| *p == place.path) else {
            return;
        };
        next.insert(at + usize::from(!place.before), from.to_owned());
        if next != paths {
            self.store.reorder_projects(next, cx);
        }
    }

    fn press_project(&mut self, path: &str, cx: &mut Context<Self>) {
        if path == self.store.app.read(cx).project_path {
            self.store.toggle_folded(path, cx);
            return;
        }
        self.store.select_project(path, true, cx);
        if self.store.prefs.read(cx).folded_projects.contains(path) {
            self.store.toggle_folded(path, cx);
        }
    }

    /// The "..." at a row's right edge. It shows with the pointer on the row,
    /// focus in it, the row open or its menu out.
    fn act(&self, key: &Key, shown: bool, name: String, menu: RowMenu) -> gpui::Div {
        div()
            .absolute()
            .right(u(4.0))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .pt(u(3.5))
            .when_some(self.focus.get(key), |d, (_, act)| d.track_focus(act))
            .when(!shown, |d| {
                d.group_opacity(0.0)
                    .group_hover("side-row", |s| s.group_opacity(1.0))
            })
            .child(div().debug_selector(move || name).child(menu))
    }

    fn menu(
        &self,
        key: &Key,
        name: String,
        on_delete: impl Fn(&mut Window, &mut gpui::App) + 'static,
        cx: &mut Context<Self>,
    ) -> RowMenu {
        let (view, key) = (cx.entity(), key.clone());
        RowMenu::new(SharedString::from(name), on_delete).on_toggle(move |open, _, cx| {
            view.update(cx, |s, cx| {
                if open {
                    s.menus_open.insert(key.clone());
                } else {
                    s.menus_open.remove(&key);
                }
                cx.notify();
            })
        })
    }

    fn project_row(
        &mut self,
        row: &Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (focus, act_focus) = self.focus_of(&row.key, cx);
        let ringed = focus_visible(&focus, window);
        let path = row.path.clone();
        let current = path == self.store.app.read(cx).project_path;
        let shown = focus.is_focused(window)
            || act_focus.contains_focused(window, cx)
            || self.menus_open.contains(&row.key);
        let t = cx.theme();
        let (ink, ink_2, muted, wash, accent) = (t.text, t.text_2, t.muted, t.wash, t.accent);
        let count = self.store.app.read(cx).sessions_of(&path).len();
        let (store, name, doomed) = (self.store.clone(), row.title.clone(), path.clone());
        let menu_name = format!("sidebar.project_menu:{path}");
        let trigger = menu_name.clone();
        let menu = self
            .menu(
                &row.key,
                menu_name,
                move |window, cx| {
                    let lost = match count {
                        0 => String::new(),
                        1 => "Its 1 conversation is deleted. ".into(),
                        n => format!("Its {n} conversations are deleted. "),
                    };
                    let request = ConfirmRequest {
                        title: format!("Remove {name}?").into(),
                        body: Some(
                            format!(
                                "{lost}The folder and the files in it are left alone, and its \
                                 allowlist rules are kept for when you add it back."
                            )
                            .into(),
                        ),
                        confirm_label: Some(if count > 0 {
                            "Remove and delete".into()
                        } else {
                            "Remove".into()
                        }),
                        ..Default::default()
                    };
                    let (store, path) = (store.clone(), doomed.clone());
                    ui::confirm(request, window, cx, move |choice, _, cx| {
                        if choice == Choice::Confirm {
                            store.remove_project(path, cx);
                        }
                    });
                },
                cx,
            )
            .delete_label("Remove");
        let draggable = self.query.is_empty();
        let (view, carried, press) = (cx.entity(), path.clone(), path.clone());
        let selector = format!("sidebar.project:{path}");
        let button = div()
            .id("project")
            .debug_selector(move || selector)
            .relative()
            .flex()
            .w_full()
            .items_center()
            .gap(u(8.0))
            .px(u(8.0))
            .py(u(6.0))
            .rounded(u(10.0))
            .medium()
            .text_size(u(13.0))
            .line_height(u(19.5))
            .text_color(if current { ink } else { ink_2 })
            .group_hover("side-row", move |s| s.bg(wash))
            .track_focus(&focus)
            .map(|d| {
                if draggable {
                    d.cursor_grab()
                } else {
                    d.cursor_pointer()
                }
            })
            .child(
                if row.open {
                    Icon::FolderOpen
                } else {
                    Icon::Folder
                }
                .size(15.0)
                .color(if row.open { ink_2 } else { muted }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(row.title.clone()),
            )
            .when(ringed, |d| d.child(focus_ring(accent, 10.0, 0.0)))
            .on_click(cx.listener(move |s, _, _, cx| s.press_project(&press, cx)))
            .when(draggable, |d| {
                d.on_drag(DragProject(path.clone()), move |_, _, window, cx| {
                    view.update(cx, |s, cx| {
                        s.dragging = Some(carried.clone());
                        let view = cx.weak_entity();
                        s.carrying = Some(ui::overlay::push(window, cx, move |window, cx| {
                            cx.stop_active_drag(window);
                            let _ = view.update(cx, |s, cx| {
                                (s.dragging, s.drop, s.carrying, s.edge) = (None, None, None, None);
                                cx.notify();
                            });
                        }));
                        cx.notify();
                    });
                    cx.new(|_| Empty)
                })
            });
        div()
            .group("side-row")
            .relative()
            .child(button)
            .child(self.act(&row.key, shown, trigger, menu))
            .into_any_element()
    }

    fn session_row(
        &mut self,
        row: &Row,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (focus, act_focus) = self.focus_of(&row.key, cx);
        let ringed = focus_visible(&focus, window);
        let (held, background, working, finished, active) = {
            let app = self.store.app.read(cx);
            let session = self.store.session.read(cx);
            let procs = self.store.procs.read(cx);
            (
                derived::needs_you(&id, app, session),
                derived::has_background(&id, app, session, procs),
                derived::is_working(&id, app, session),
                app.finished.contains(&id),
                id == session.id,
            )
        };
        let shown = active
            || focus.is_focused(window)
            || act_focus.contains_focused(window, cx)
            || self.menus_open.contains(&row.key);
        let t = cx.theme();
        let (ink, ink_2, wash, wash_2, warn, tools, accent) = (
            t.text, t.text_2, t.wash, t.wash_2, t.warn, t.c_tools, t.accent,
        );
        let mark = if held {
            Some((MarkKind::NeedsYou, "Waiting on you"))
        } else if background {
            Some((MarkKind::Background, "Running in the background"))
        } else if working {
            Some((MarkKind::Working, "Working"))
        } else if finished {
            Some((MarkKind::Finished, "Turn finished"))
        } else {
            None
        };
        let meta = if held {
            Some(("Pending", warn))
        } else if background {
            Some(("Background", tools))
        } else {
            None
        };
        let (view, title, session) = (cx.entity(), row.title.clone(), id.clone());
        let (store, doomed) = (self.store.clone(), id.clone());
        let menu_name = format!("sidebar.session_menu:{id}");
        let trigger = menu_name.clone();
        let menu = self
            .menu(
                &row.key,
                menu_name,
                move |window, cx| {
                    let request = ConfirmRequest {
                        title: "Delete this session?".into(),
                        body: Some(
                            "Its transcript is removed from disk. This cannot be undone.".into(),
                        ),
                        confirm_label: Some("Delete".into()),
                        ..Default::default()
                    };
                    let (store, id) = (store.clone(), doomed.clone());
                    ui::confirm(request, window, cx, move |choice, _, cx| {
                        if choice == Choice::Confirm {
                            store.delete_session(id, cx);
                        }
                    });
                },
                cx,
            )
            .on_rename(move |window, cx| {
                view.update(cx, |s, cx| {
                    s.start_rename(session.clone(), &title, window, cx)
                })
            });
        let open = id.clone();
        let selector = format!("sidebar.session:{id}");
        let button = div()
            .id("session")
            .debug_selector(move || selector)
            .relative()
            .flex()
            .w_full()
            .items_center()
            .gap(u(8.0))
            .pl(u(24.0))
            .pr(u(30.0))
            .py(u(6.0))
            .rounded(u(10.0))
            .text_size(u(13.0))
            .line_height(u(19.5))
            .cursor_pointer()
            .map(|d| {
                if active {
                    d.medium().bg(wash_2).text_color(ink)
                } else {
                    d.text_color(ink_2)
                        .group_hover("side-row", move |s| s.bg(wash))
                }
            })
            .track_focus(&focus)
            .when_some(mark, |d, (kind, label)| {
                d.child(
                    div()
                        .id("mark")
                        .absolute()
                        .left(u(7.0))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .aria_label(label)
                        .child(Mark::new(kind)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(row.title.clone()),
            )
            .when_some(meta, |d, (text, color)| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .sans()
                        .text_size(u(11.0))
                        .line_height(u(16.5))
                        .text_color(color)
                        // The word gives way to the menu and keeps its room.
                        .when(shown, |d| d.invisible())
                        .when(!shown, |d| d.group_hover("side-row", |s| s.invisible()))
                        .child(text),
                )
            })
            .when(ringed, |d| d.child(focus_ring(accent, 10.0, 0.0)))
            .on_click(cx.listener(move |s, _, _, cx| s.store.select_session(&open, cx)));
        div()
            .group("side-row")
            .relative()
            .ml(u(12.0))
            .child(button)
            .child(self.act(&row.key, shown, trigger, menu))
            .into_any_element()
    }

    fn rename_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(rename) = &self.rename else {
            return Empty.into_any_element();
        };
        div()
            .ml(u(12.0))
            .capture_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    s.rename = None;
                    s.changed(cx);
                    cx.stop_propagation();
                }
            }))
            .child(TextField::new(&rename.input))
            .into_any_element()
    }

    fn more_row(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.focus_of(&row.key, cx).0;
        let ringed = focus_visible(&focus, window);
        let t = cx.theme();
        let (muted, wash, accent) = (t.muted, t.wash, t.accent);
        let path = row.path.clone();
        let selector = format!("sidebar.more:{path}");
        let label: SharedString = if row.open {
            "Show less".into()
        } else {
            format!("Show {} more", row.hidden).into()
        };
        let caret = Icon::CaretDown.size(11.0).color(muted);
        let caret = if row.open {
            caret.rotate(std::f32::consts::PI)
        } else {
            caret
        };
        div()
            .id("more")
            .debug_selector(move || selector)
            .relative()
            .ml(u(12.0))
            .flex()
            .items_center()
            .pl(u(24.0))
            .pr(u(30.0))
            .py(u(6.0))
            .rounded(u(10.0))
            .text_size(u(13.0))
            .line_height(u(19.5))
            .text_color(muted)
            .cursor_pointer()
            .hover(move |s| s.bg(wash))
            .track_focus(&focus)
            .child(
                div()
                    .absolute()
                    .left(u(7.0))
                    .top_0()
                    .bottom_0()
                    .w(u(12.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(caret),
            )
            .child(label)
            .when(ringed, |d| d.child(focus_ring(accent, 10.0, 0.0)))
            .on_click(cx.listener(move |s, _, _, cx| s.store.toggle_expanded(&path, cx)))
            .into_any_element()
    }
}
