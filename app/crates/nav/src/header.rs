//! The session header: the title, and a button for each section of the panel
//! carrying that section's news.

use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, PathBuilder, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, point,
    prelude::FluentBuilder, px,
};
use state::dock::Section;
use state::format::{Level, k, level};
use state::{SessionChanged, Store};
use theme::{ActiveTheme, FontExt, u};
use ui::{
    Icon, IconButton, Mark, MarkKind, Spinner, Tooltip, WindowDrag, focus_ring, focus_visible,
};

use crate::named;
use state::format::short_path;

/// Below these widths the header drops its figures, then the project's path.
const DROP_FIGURES: f32 = 620.0;
const DROP_PATH: f32 = 480.0;

pub struct Header {
    store: Store,
    /// The header's width in CSS pixels, which the frame sets.
    width: f32,
    /// The sidebar is off the page, so its two buttons sit over the left end.
    away: bool,
    traffic_lights: bool,
    /// A file is being written.
    writing: bool,
    _subscriptions: Vec<Subscription>,
}

impl Header {
    /// Room on the left for the window buttons and the sidebar's stand-ins.
    fn left_pad(&self, inset: bool) -> f32 {
        match (self.away, inset) {
            (false, _) => 24.0,
            (true, false) => 86.0,
            (true, true) => 158.0,
        }
    }

    pub fn new(store: Store, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&store.app, |_, _, cx| cx.notify()),
            cx.observe(&store.session, |_, _, cx| cx.notify()),
            cx.observe(&store.dock, |_, _, cx| cx.notify()),
            cx.observe(&store.git, |_, _, cx| cx.notify()),
            cx.observe(&store.procs, |_, _, cx| cx.notify()),
            // Reading the transcript for a half-written file is done as it
            // changes, not on every frame.
            cx.subscribe(&store.session, |h, _, _: &SessionChanged, cx| {
                h.writing = h.store.session.read(cx).status != state::client::TurnStatus::Idle
                    && h.store.artifacts(cx).iter().any(|a| !a.complete);
            }),
        ];
        Self {
            store,
            width: 1004.0,
            away: false,
            traffic_lights: false,
            writing: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_frame(
        &mut self,
        width: f32,
        away: bool,
        traffic_lights: bool,
        cx: &mut Context<Self>,
    ) {
        if (self.width, self.away, self.traffic_lights) != (width, away, traffic_lights) {
            (self.width, self.away, self.traffic_lights) = (width, away, traffic_lights);
            cx.notify();
        }
    }
}

/// One section button. `news` darkens it, `tone` colours it by the meter.
#[allow(clippy::too_many_arguments)]
fn entry(
    name: &'static str,
    label: &'static str,
    title: &'static str,
    on: bool,
    news: bool,
    // A warning colour, which outlasts the pointer.
    tone: Option<gpui::Hsla>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    children: Vec<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let focus = window
        .use_keyed_state(SharedString::from(format!("{name}-focus")), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone();
    let ringed = focus_visible(&focus, window);
    let t = cx.theme();
    let (muted, surface_2, ink, accent) = (t.muted, t.surface_2, t.text, t.accent);
    // News greys a button even while its section is open.
    let rest = match (news, on) {
        (true, _) => t.text_2,
        (false, true) => ink,
        (false, false) => muted,
    };
    div()
        .id(name)
        .debug_selector(move || name.into())
        .relative()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(u(6.0))
        .min_w(u(34.0))
        .h(u(34.0))
        .px(u(9.0))
        .rounded(u(9.0))
        .text_size(u(12.0))
        .line_height(u(18.0))
        .text_color(tone.unwrap_or(rest))
        .when(on, |d| d.bg(surface_2))
        .cursor_pointer()
        .hover(move |s| s.bg(surface_2).text_color(tone.unwrap_or(ink)))
        .track_focus(&focus)
        .aria_label(label)
        .tooltip(Tooltip::text(title))
        .children(children)
        .when(ringed, |d| d.child(focus_ring(accent, 9.0, 0.0)))
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

fn divider(cx: &App) -> gpui::Div {
    div()
        .flex_shrink_0()
        .w(u(1.0))
        .h(u(18.0))
        .mx(u(6.0))
        .bg(cx.theme().border)
}

fn figure(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
    div().mono(cx).child(text.into())
}

/// The context meter's ring: a track, and an arc from the top for `share`.
fn ring(share: f32, color: gpui::Hsla, track: gpui::Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // The drawing is 18 units across.
            let unit = bounds.size.width / 18.0;
            let (centre, radius) = (bounds.center(), unit * 6.5);
            let width = unit * 2.5;
            let at = |turn: f32| {
                let angle = turn * std::f32::consts::TAU;
                centre + point(radius * angle.sin(), radius * -angle.cos())
            };
            let mut arc = |from: f32, to: f32, color: gpui::Hsla| {
                let steps = (64.0 * (to - from)).ceil().max(2.0) as usize;
                let mut path = PathBuilder::stroke(width);
                path.move_to(at(from));
                for i in 1..=steps {
                    path.line_to(at(from + (to - from) * i as f32 / steps as f32));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            arc(0.0, 1.0, track);
            if share > 0.0 {
                arc(0.0, share.min(1.0), color);
                for end in [0.0, share.min(1.0)] {
                    let cap = gpui::Bounds::centered_at(at(end), gpui::size(width, width));
                    window.paint_quad(gpui::fill(cap, color).corner_radii(width / 2.0));
                }
            }
        },
    )
    .size(u(16.0))
    .flex_shrink_0()
}

impl Header {
    fn sections(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.clone();
        let app = store.app.read(cx);
        let session = store.session.read(cx);
        let dock = store.dock.read(cx);
        let inset = self.traffic_lights && !window.is_fullscreen();
        let left = self.left_pad(inset);
        let figures = self.width - left - 14.0 > DROP_FIGURES;
        let (panel, open, wide, crowded) = (dock.panel, dock.section, dock.wide, dock.crowded);
        // Agents and Shell list the open conversation's own work, so with no
        // conversation open they have nothing to show and no button.
        let conversation_open = !session.id.is_empty();
        let planned = session.draft.is_some();
        let runs = session.runs.len();
        let agents = if session
            .runs
            .iter()
            .any(|r| r.status == state::client::TurnStatus::Waiting)
        {
            Some(MarkKind::NeedsYou)
        } else if session
            .runs
            .iter()
            .any(|r| r.status != state::client::TurnStatus::Idle)
        {
            Some(MarkKind::Working)
        } else {
            None
        };
        let procs = store.procs.read(cx);
        let processes = procs.procs.len();
        let running =
            state::derived::has_background(&session.id, app, session, procs) && processes > 0;
        let measured = session.context_use();
        let attached: usize = session
            .items
            .iter()
            .filter_map(|i| match i {
                state::client::TranscriptItem::User(u) => Some(u.files.len()),
                _ => None,
            })
            .sum();
        let repo = store
            .git
            .read(cx)
            .git
            .as_ref()
            .filter(|g| g.repo)
            .and_then(|g| g.status.as_ref())
            .map(|s| {
                let files = || s.staged.iter().chain(&s.unstaged);
                (
                    SharedString::from(if s.detached {
                        s.head.clone()
                    } else {
                        s.branch.clone()
                    }),
                    files().count(),
                    files().map(|f| f.added).sum::<i64>(),
                    files().map(|f| f.removed).sum::<i64>(),
                )
            });
        let t = cx.theme();
        let (ink_2, ok, crit, warn, border) = (t.text_2, t.ok, t.crit, t.warn, t.border);
        let on = |section| panel && open == section;
        let toggle = |section| {
            let store = self.store.clone();
            move |_: &mut Window, cx: &mut App| store.toggle_section(section, cx)
        };
        let button = |name,
                      title: &'static str,
                      section,
                      has,
                      children,
                      window: &mut Window,
                      cx: &mut App| {
            let label: &'static str = match (on(section), section) {
                (true, Section::Plan) => "Close Plan",
                (true, Section::Files) => "Close Files",
                (true, Section::Git) => "Close Git",
                (true, Section::Agents) => "Close Agents",
                (true, Section::Processes) => "Close Shell",
                (true, Section::Context) => "Close Context",
                (true, Section::Attachments) => "Close Attachments",
                (false, Section::Plan) => "Open Plan",
                (false, Section::Files) => "Open Files",
                (false, Section::Git) => "Open Git",
                (false, Section::Agents) => "Open Agents",
                (false, Section::Processes) => "Open Shell",
                (false, Section::Context) => "Open Context",
                (false, Section::Attachments) => "Open Attachments",
            };
            entry(
                name,
                label,
                title,
                on(section),
                has,
                None,
                toggle(section),
                children,
                window,
                cx,
            )
        };
        let mut row = div().flex().flex_shrink_0().items_center().gap(u(2.0));
        // Held in place while the panel is shut, so opening it moves nothing. A
        // crowded window already gives the panel all of it.
        if !crowded {
            let dock_entity = self.store.dock.clone();
            let wide_button = entry(
                "dock.wide",
                if wide {
                    "Show the conversation"
                } else {
                    "Hide the conversation"
                },
                if wide { "Restore" } else { "Maximise" },
                false,
                false,
                None,
                move |_, cx| {
                    dock_entity.update(cx, |d, cx| {
                        d.wide = !d.wide;
                        cx.notify();
                    })
                },
                vec![
                    if wide {
                        Icon::ArrowsIn
                    } else {
                        Icon::ArrowsOut
                    }
                    .size(16.0)
                    .into_any_element(),
                ],
                window,
                cx,
            );
            row = row
                .child(if panel {
                    wide_button
                } else {
                    div()
                        .debug_selector(|| "dock.wide".into())
                        .w(u(34.0))
                        .h(u(34.0))
                        .into_any_element()
                })
                .child(divider(cx).when(!panel, |d| d.invisible()));
        }
        if planned {
            row = row.child(button(
                "header.section:plan",
                "Plan",
                Section::Plan,
                false,
                vec![Icon::ClipboardText.size(16.0).into_any_element()],
                window,
                cx,
            ));
        }
        let mut files = vec![Icon::Folder.size(16.0).into_any_element()];
        if self.writing {
            files.push(Spinner::new("writing").into_any_element());
        }
        row = row.child(button(
            "header.section:files",
            "Files",
            Section::Files,
            self.writing,
            files,
            window,
            cx,
        ));
        let mut git = vec![Icon::GitBranch.size(16.0).into_any_element()];
        let in_repo = repo.is_some();
        if let Some((branch, changed, added, removed)) = repo.filter(|_| figures) {
            git.push(
                div()
                    .max_w(u(120.0))
                    .truncate()
                    .mono(cx)
                    .text_size(u(11.5))
                    .line_height(u(17.25))
                    .child(branch)
                    .into_any_element(),
            );
            if changed > 0 {
                git.push(
                    div()
                        .flex()
                        .mono(cx)
                        .child(div().text_color(ok).child(format!("+{added}")))
                        .child(" ")
                        .child(div().text_color(crit).child(format!("\u{2212}{removed}")))
                        .into_any_element(),
                );
            }
        }
        row = row.child(button(
            "header.section:git",
            "Git",
            Section::Git,
            in_repo,
            git,
            window,
            cx,
        ));
        // Agents and Shell list the open conversation's own work, so with no
        // conversation open they have nothing to show and no button.
        let open = conversation_open;
        if open {
            let mut team = vec![Icon::UsersThree.size(16.0).into_any_element()];
            if runs > 0 {
                if let Some(kind) = agents {
                    team.push(Mark::new(kind).into_any_element());
                }
                if figures {
                    team.push(figure(runs.to_string(), cx).into_any_element());
                }
            }
            row = row.child(button(
                "header.section:agents",
                "Agents",
                Section::Agents,
                runs > 0,
                team,
                window,
                cx,
            ));
            let mut shell = vec![Icon::Terminal.size(16.0).into_any_element()];
            if processes > 0 {
                if running {
                    shell.push(Mark::new(MarkKind::Background).into_any_element());
                }
                if figures {
                    shell.push(figure(processes.to_string(), cx).into_any_element());
                }
            }
            row = row.child(button(
                "header.section:processes",
                "Shell",
                Section::Processes,
                processes > 0,
                shell,
                window,
                cx,
            ));
        }
        if measured.measured || attached > 0 {
            row = row.child(divider(cx));
        }
        if measured.measured {
            let tone = match level(measured.ratio) {
                Level::Crit => Some(crit),
                Level::Warn => Some(warn),
                Level::Ok => None,
            };
            let shown = tone.unwrap_or(ink_2);
            let share = if measured.limited {
                measured.percent as f32 / 100.0
            } else {
                0.0
            };
            let mut meter = vec![ring(share, shown, border).into_any_element()];
            if figures {
                let text = if measured.limited {
                    format!("{}%", measured.percent)
                } else {
                    k(measured.fill)
                };
                meter.push(figure(text, cx).into_any_element());
            }
            row = row.child(entry(
                "header.section:context",
                if on(Section::Context) {
                    "Close Context"
                } else {
                    "Open Context"
                },
                "Context",
                on(Section::Context),
                true,
                tone,
                toggle(Section::Context),
                meter,
                window,
                cx,
            ));
        }
        if attached > 0 {
            let mut clip = vec![Icon::Paperclip.size(16.0).into_any_element()];
            if figures {
                clip.push(figure(attached.to_string(), cx).into_any_element());
            }
            row = row.child(button(
                "header.section:attachments",
                "Attachments",
                Section::Attachments,
                true,
                clip,
                window,
                cx,
            ));
        }
        row.into_any_element()
    }
}

impl Render for Header {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.sections(window, cx);
        let app = self.store.app.read(cx);
        let session = self.store.session.read(cx);
        // A subagent run is not in the list, so what was fetched when it was
        // opened is the only record of it.
        let open = app
            .sessions_of(&app.project_path)
            .iter()
            .find(|s| s.id == session.id)
            .or(session.opened.as_ref().filter(|s| s.id == session.id));
        let inset = self.traffic_lights && !window.is_fullscreen();
        let left = self.left_pad(inset);
        let inner = self.width - left - 14.0;
        let title: SharedString = open.map_or("Session".into(), |s| s.title.clone().into());
        let parent = open.map(|s| s.parent.clone()).filter(|p| !p.is_empty());
        let parented = parent.is_some();
        let note: Option<SharedString> = if parent.is_some() {
            Some("Working for another agent".into())
        } else {
            (inner > DROP_PATH).then(|| short_path(&app.project_path).into())
        };
        let t = cx.theme();
        let (head, hair, muted) = (t.head, t.hair, t.muted);
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(12.0))
            .h(u(56.0))
            .w_full()
            .pl(u(left))
            .pr(u(14.0))
            .border_b(u(1.0))
            .border_color(hair)
            .bg(head)
            .when(self.traffic_lights, |d| d.window_drag())
            .when_some(parent, |d, parent| {
                let store = self.store.clone();
                d.child(
                    named(
                        "header.back",
                        IconButton::new(
                            "back",
                            Icon::ArrowUUpLeft,
                            "Back to the conversation that launched this",
                        )
                        .icon_size(16.0)
                        .no_tooltip()
                        .on_click(move |_, _, cx| store.select_session(&parent, cx)),
                    )
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                )
            })
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .min_w(px(0.0))
                    .gap(u(10.5))
                    .child(
                        div()
                            .debug_selector(|| "header.title".into())
                            .min_w(px(0.0))
                            .max_w(u(420.0))
                            .truncate()
                            .medium()
                            .text_size(u(15.0))
                            .line_height(u(22.5))
                            .child(title),
                    )
                    .when_some(note, |d, note| {
                        d.child(
                            div()
                                .min_w(px(0.0))
                                .map(|d| {
                                    if parented {
                                        d.flex_shrink_0()
                                    } else {
                                        d.truncate()
                                    }
                                })
                                .text_size(u(12.5))
                                .line_height(u(18.75))
                                .text_color(muted)
                                .child(note),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .ml_auto()
                    // A press on a button is not the start of a window drag.
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(sections),
            )
    }
}
