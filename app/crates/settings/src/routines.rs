//! Scheduled prompts: the list, the one being edited and its runs.

use client::protocol::{PermMode, Repeat, Routine, RoutineDraft, RoutineRun, Timestamp};
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    point, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use state::{Store, drafts};
use theme::{ActiveTheme, u};
use ui::{
    Button, Choose, EmptyState, Icon, OptionPicker, RailRow, SplitDialog, Switch, TextField,
    TimeField, Variant,
};

use crate::fields::{Area, Line, Typed};
use crate::{css, leave};

const REPEATS: [(Repeat, &str); 4] = [
    (Repeat::Daily, "Every day"),
    (Repeat::Weekdays, "Weekdays"),
    (Repeat::Weekly, "Every week"),
    (Repeat::Once, "Once"),
];

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

fn modes() -> [(PermMode, &'static str, &'static str); 3] {
    [
        (PermMode::Ask, "Ask", "Every command and change is asked."),
        (
            PermMode::Allowlist,
            "Allowlist",
            "Writes and allowed commands run.",
        ),
        (PermMode::Full, "Full auto", "Everything runs, unreviewed."),
    ]
}

fn repeat_label(repeat: &Repeat) -> &'static str {
    REPEATS.iter().find(|r| r.0 == *repeat).map_or("", |r| r.1)
}

/// A routine runs on the clock of the machine that made it.
fn zone() -> Option<String> {
    TimeZone::system().iana_name().map(str::to_owned)
}

/// "Mar 4, 09:00 AM" in the local zone.
fn when(at: &Timestamp) -> String {
    at.millis()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map(|t| {
            t.to_zoned(TimeZone::system())
                .strftime("%b %-d, %I:%M %p")
                .to_string()
        })
        .unwrap_or_default()
}

fn waiting(r: &Routine) -> bool {
    r.runs
        .iter()
        .any(|run| run.state.as_deref() == Some("waiting"))
}

struct Form {
    name: Line,
    date: Line,
    prompt: Area,
}

pub struct RoutinesDialog {
    store: Store,
    /// The draft and the id it was made from, empty for a new one.
    draft: Option<(String, RoutineDraft)>,
    base: Option<RoutineDraft>,
    form: Option<Form>,
    /// A time typed that does not read as one.
    pending_time: Option<SharedString>,
    busy: bool,
    /// The list has been read once, so the first routine may be shown.
    loaded: bool,
    /// A narrow window shows the list.
    listing: bool,
    scroll: ScrollHandle,
    _app: Subscription,
}

impl RoutinesDialog {
    pub fn new(store: Store, cx: &mut Context<Self>) -> Self {
        let app = cx.observe(&store.app, |_, _, cx| cx.notify());
        let reader = store.clone();
        cx.spawn(async move |this, cx| {
            reader.load_routines(cx).await;
            let _ = this.update(cx, |this, cx| {
                this.loaded = true;
                cx.notify();
            });
        })
        .detach();
        Self {
            store,
            draft: None,
            base: None,
            form: None,
            pending_time: None,
            busy: false,
            loaded: false,
            listing: true,
            scroll: ScrollHandle::new(),
            _app: app,
        }
    }

    fn stored<'a>(&self, cx: &'a gpui::App) -> Option<&'a Routine> {
        let id = &self.draft.as_ref()?.0;
        self.store
            .app
            .read(cx)
            .routines
            .iter()
            .find(|r| r.id == *id)
    }

    fn dirty(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|d| self.base.as_ref() != Some(&d.1) || self.pending_time.is_some())
    }

    fn form(window: &mut Window, cx: &mut Context<Self>) -> Form {
        let name = Line::new("", "", window, cx, |this: &mut Self, what, text, _, cx| {
            if what == Typed::Change {
                this.edit(|d| d.name = text, cx);
            }
        });
        let date = Line::new(
            "YYYY-MM-DD",
            "",
            window,
            cx,
            |this: &mut Self, what, text, _, cx| {
                if what == Typed::Change {
                    this.edit(|d| d.date = text.trim().to_owned(), cx);
                }
            },
        );
        let prompt = Area::new(
            "",
            "",
            (3, 10),
            true,
            window,
            cx,
            |this: &mut Self, what, text, _, cx| {
                if what == Typed::Change {
                    this.edit(|d| d.prompt = text, cx);
                }
            },
        );
        Form { name, date, prompt }
    }

    /// Puts a saved routine on screen, or a new one when None.
    fn show(&mut self, from: Option<Routine>, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.store.app.read(cx);
        let mut project = app.project_path.clone();
        if project.is_empty() {
            project = app
                .projects
                .first()
                .map(|p| p.path.clone())
                .unwrap_or_default();
        }
        let mut draft = drafts::routine_draft(from.as_ref(), &project);
        if from.is_none() {
            draft.zone = zone();
        }
        if self.form.is_none() {
            self.form = Some(Self::form(window, cx));
        }
        if let Some(f) = &self.form {
            f.name.set(&draft.name, window, cx);
            f.date.set(&draft.date, window, cx);
            f.prompt.set(&draft.prompt, window, cx);
        }
        self.pending_time = None;
        self.base = Some(draft.clone());
        self.draft = Some((from.map(|r| r.id).unwrap_or_default(), draft));
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn edit(&mut self, change: impl FnOnce(&mut RoutineDraft), cx: &mut Context<Self>) {
        if let Some((_, draft)) = &mut self.draft {
            change(draft);
            cx.notify();
        }
    }

    fn let_go(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.dirty() {
            return then(self, window, cx);
        }
        leave::ask(
            "Discard routine changes?",
            "What was typed is not saved.",
            "Discard",
            window,
            cx,
            then,
        );
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go(window, cx, |this, _, cx| {
            this.store.app.update(cx, |a, cx| {
                a.routines_open = false;
                cx.notify();
            });
        });
    }

    fn select(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = false;
        cx.notify();
        if let (Some(id), Some((held, _))) = (&id, &self.draft)
            && id == held
        {
            return;
        }
        self.let_go(window, cx, move |this, window, cx| {
            let found = id.and_then(|id| {
                let all = &this.store.app.read(cx).routines;
                all.iter().find(|r| r.id == id).cloned()
            });
            this.show(found, window, cx);
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, draft)) = self.draft.clone() else {
            return;
        };
        if self.busy || !drafts::can_save_routine(&draft, self.pending_time.is_some()) {
            return;
        }
        self.busy = true;
        let reply = self.store.save_routine(id, draft, cx);
        cx.spawn_in(window, async move |this, cx| {
            let saved = reply.await.ok().and_then(Result::ok);
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if let Some(id) = saved {
                    let all = &this.store.app.read(cx).routines;
                    let found = all.iter().find(|r| r.id == id).cloned();
                    this.show(found, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stored) = self.stored(cx) else {
            self.draft = None;
            self.listing = true;
            cx.notify();
            return;
        };
        let (id, name) = (stored.id.clone(), stored.name.clone());
        leave::ask(
            format!("Delete {name}?"),
            "Its conversations are kept.",
            "Delete",
            window,
            cx,
            move |this, window, cx| {
                let reply = this.store.delete_routine(id, cx);
                cx.spawn_in(window, async move |this, cx| {
                    if matches!(reply.await, Ok(Ok(()))) {
                        let _ = this.update_in(cx, |this, window, cx| {
                            let first = this.store.app.read(cx).routines.first().cloned();
                            if first.is_some() {
                                this.show(first, window, cx);
                            } else {
                                this.draft = None;
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            },
        );
    }

    fn run_now(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let reply = self.store.run_routine(id, cx);
        cx.spawn(async move |this, cx| {
            let _ = reply.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_run(&mut self, session: String, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go(window, cx, move |this, _, cx| {
            this.store.app.update(cx, |a, cx| {
                a.routines_open = false;
                cx.notify();
            });
            this.store.select_session(&session, cx);
        });
    }

    fn pick_mode(&mut self, mode: PermMode, window: &mut Window, cx: &mut Context<Self>) {
        let full = self
            .draft
            .as_ref()
            .is_some_and(|d| d.1.mode == PermMode::Full);
        if mode == PermMode::Full && !full {
            leave::ask_full_auto(
                "It applies to every run of this routine.",
                window,
                cx,
                move |this, _, cx| this.edit(|d| d.mode = mode, cx),
            );
        } else {
            self.edit(|d| d.mode = mode, cx);
        }
    }

    fn switch(
        id: &'static str,
        label: &'static str,
        sub: Option<&'static str>,
        on: bool,
        change: impl Fn(&mut RoutineDraft, bool) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let this = cx.weak_entity();
        let mut words = div()
            .flex()
            .flex_col()
            .gap(u(1.75))
            .child(css::text(13.0, label));
        if let Some(sub) = sub {
            words = words.child(css::muted(12.0, sub, cx));
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(u(21.0))
            .child(words)
            .child(Switch::new(id, on, label).on_change(move |v, _, cx| {
                let change = change.clone();
                let _ = this.update(cx, |d, cx| d.edit(|r| change(r, v), cx));
            }))
    }

    fn what_card(
        &self,
        draft: &RoutineDraft,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let f = self.form.as_ref()?;
        let projects = self.store.app.read(cx).projects.clone();
        let selected = projects
            .iter()
            .position(|p| p.path == draft.project)
            .unwrap_or(usize::MAX);
        let options = projects
            .iter()
            .map(|p| Choose::new(p.name.clone()))
            .collect();
        let this = cx.weak_entity();
        let project = OptionPicker::new("routine-project", "Project", options, selected).on_pick(
            move |i, _, cx| {
                if let Some(p) = projects.get(i) {
                    let path = p.path.clone();
                    let _ = this.update(cx, |d, cx| d.edit(|r| r.project = path, cx));
                }
            },
        );
        let enabled = Self::switch(
            "routine-enabled",
            "Enabled",
            None,
            draft.enabled,
            |d, v| d.enabled = v,
            cx,
        );
        Some(
            css::field_card(cx)
                .child(enabled)
                .child(css::grid(
                    2,
                    vec![
                        css::labeled(
                            "Name",
                            css::named("routines.name", TextField::new(&f.name.state)),
                            None,
                            cx,
                        ),
                        css::labeled("Project", project, None, cx),
                    ],
                ))
                .child(css::labeled(
                    "Prompt",
                    css::named("routines.prompt", f.prompt.boxed(false, 19.5, window, cx)),
                    None,
                    cx,
                ))
                .into_any_element(),
        )
    }

    fn schedule_card(&self, draft: &RoutineDraft, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.form.as_ref()?;
        let this = cx.weak_entity();
        let repeats = OptionPicker::new(
            "routine-repeat",
            "Repeats",
            REPEATS.iter().map(|r| Choose::new(r.1)).collect(),
            REPEATS
                .iter()
                .position(|r| r.0 == draft.repeat)
                .unwrap_or(0),
        )
        .on_pick(move |i, _, cx| {
            if let Some(r) = REPEATS.get(i) {
                let repeat = r.0.clone();
                let _ = this.update(cx, |d, cx| d.edit(|r| r.repeat = repeat, cx));
            }
        });
        let held = self.draft.as_ref().map_or("", |d| d.0.as_str());
        let (change, pending) = (cx.weak_entity(), cx.weak_entity());
        let time = TimeField::new(
            ElementId::Name(format!("routine-time-{held}").into()),
            draft.time.clone(),
        )
        .pending(self.pending_time.clone(), move |text, _, cx| {
            let _ = pending.update(cx, |d, cx| {
                d.pending_time = text.map(Into::into);
                cx.notify();
            });
        })
        .on_change(move |time, _, cx| {
            let _ = change.update(cx, |d, cx| d.edit(|r| r.time = time, cx));
        });
        let elsewhere = draft
            .zone
            .as_ref()
            .filter(|z| !z.is_empty() && Some(*z) != zone().as_ref());
        let time_label = match elsewhere {
            Some(z) => format!("Time in {z}"),
            None => "Time".to_owned(),
        };
        let mut cells = vec![
            css::labeled("Repeats", repeats, None, cx),
            css::labeled(time_label, time, None, cx),
        ];
        if draft.repeat == Repeat::Weekly {
            let this = cx.weak_entity();
            let day = OptionPicker::new(
                "routine-day",
                "Day",
                DAYS.iter().map(|d| Choose::new(*d)).collect(),
                usize::try_from(draft.day).unwrap_or(0),
            )
            .on_pick(move |i, _, cx| {
                let _ = this.update(cx, |d, cx| d.edit(|r| r.day = i as i64, cx));
            });
            cells.push(css::labeled("Day", day, None, cx));
        } else if draft.repeat == Repeat::Once {
            cells.push(css::labeled(
                "Date",
                css::named("routines.date", TextField::new(&f.date.state)),
                None,
                cx,
            ));
        }
        let catch_up = Self::switch(
            "routine-catch-up",
            "Catch up",
            Some("Run a missed occurrence when the harness starts."),
            draft.catch_up,
            |d, v| d.catch_up = v,
            cx,
        );
        let this = cx.weak_entity();
        let mode = OptionPicker::new(
            "routine-mode",
            "Permissions",
            modes().iter().map(|m| Choose::new(m.1).hint(m.2)).collect(),
            modes().iter().position(|m| m.0 == draft.mode).unwrap_or(0),
        )
        .on_pick(move |i, window, cx| {
            if let Some(m) = modes().get(i) {
                let mode = m.0.clone();
                let _ = this.update(cx, |d, cx| d.pick_mode(mode, window, cx));
            }
        });
        Some(
            css::field_card(cx)
                .child(css::head("Schedule"))
                .child(css::grid(2, cells))
                .child(catch_up)
                .child(css::labeled("Permissions", mode, None, cx))
                .into_any_element(),
        )
    }

    fn run_row(
        i: usize,
        run: &RoutineRun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (focus, ringed) = css::stop(("run-focus", i), window, cx);
        let ring = cx.theme().accent;
        let t = cx.theme();
        let (muted, hover) = (t.muted, t.surface_2);
        let note = if !run.error.is_empty() {
            run.error.clone()
        } else {
            match run.state.as_deref() {
                Some("waiting") => "Waiting on you".to_owned(),
                Some("running") => "Running".to_owned(),
                _ => String::new(),
            }
        };
        let session = run.session.clone();
        let open = !session.is_empty();
        div()
            .id(("run", i))
            .debug_selector(move || format!("routines.run_row:{i}"))
            .relative()
            .when(ringed && open, |d| d.child(ui::focus_ring(ring, 10.0, 0.0)))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(u(14.0))
            .min_h(u(34.0))
            .mx(u(-7.0))
            .px(u(7.0))
            .rounded(u(10.0))
            .when(open, |d| {
                d.track_focus(&focus)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |d, _, window, cx| {
                        d.open_run(session.clone(), window, cx);
                    }))
            })
            .child(css::text(13.0, when(&run.at)).flex_shrink_0())
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w(px(0.0))
                    .gap(u(5.25))
                    .child(css::text(12.0, note).text_color(muted).truncate())
                    .when(open, |d| d.child(Icon::CaretRight.size(14.0).color(muted))),
            )
            .into_any_element()
    }

    fn detail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, draft)) = self.draft.clone() else {
            return EmptyState::new(
                Icon::Clock,
                "No routines yet",
                "Run a prompt on a schedule in a project.",
            )
            .into_any_element();
        };
        let stored = self.stored(cx).cloned();
        let narrow = css::narrow(window, cx);
        let dirty = self.dirty();
        let title = if draft.name.is_empty() {
            "New routine".to_owned()
        } else {
            draft.name.clone()
        };
        let next = match &stored {
            None => "Not saved".to_owned(),
            Some(r) if r.enabled && r.next != Timestamp::default() => {
                format!("Next run {}", when(&r.next))
            }
            Some(_) => "Paused".to_owned(),
        };
        let mut cards = Vec::new();
        cards.extend(self.what_card(&draft, window, cx));
        cards.extend(self.schedule_card(&draft, cx));
        if let Some(r) = &stored {
            let mut list = div().flex().flex_col();
            if r.runs.is_empty() {
                list = list.child(
                    EmptyState::new(Icon::Clock, "No runs yet", "Each run shows here.").compact(),
                );
            }
            for (i, run) in r.runs.iter().enumerate() {
                list = list.child(Self::run_row(i, run, window, cx));
            }
            cards.push(
                css::field_card(cx)
                    .gap(u(5.25))
                    .pb(u(7.0))
                    .child(css::head("Runs"))
                    .child(list)
                    .into_any_element(),
            );
        }
        let mut footer = css::footer(narrow, cx).child(css::named(
            "routines.delete",
            Button::new("routine-delete")
                .variant(Variant::Danger)
                .label(if stored.is_some() {
                    "Delete"
                } else {
                    "Discard"
                })
                .on_click(cx.listener(|d, _, w, cx| d.remove(w, cx))),
        ));
        if let Some(r) = &stored {
            let id = r.id.clone();
            footer = footer.child(css::named(
                "routines.run",
                Button::new("routine-run")
                    .variant(Variant::Plain)
                    .label("Run now")
                    .disabled(self.busy || dirty)
                    .on_click(cx.listener(move |d, _, _, cx| d.run_now(id.clone(), cx))),
            ));
        }
        let off = self.busy
            || (!dirty && stored.is_some())
            || !drafts::can_save_routine(&draft, self.pending_time.is_some());
        footer = footer.child(css::named(
            "routines.save",
            Button::new("routine-save")
                .variant(Variant::Primary)
                .label(if self.busy { "Saving" } else { "Save" })
                .disabled(off)
                .on_click(cx.listener(|d, _, w, cx| d.save(w, cx))),
        ));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(css::detail_head(title, next, cx))
            .child(css::detail_body("routine-body", &self.scroll, cards, cx))
            .child(footer)
            .into_any_element()
    }

    fn rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let shown = self.draft.as_ref().map(|d| d.0.clone());
        let muted = cx.theme().muted;
        let word = |s: &'static str| css::text(11.0, s).flex_shrink_0().text_color(muted);
        let all = self.store.app.read(cx).routines.clone();
        let mut rows: Vec<AnyElement> = all
            .into_iter()
            .map(|r| {
                let this = cx.weak_entity();
                let id = r.id.clone();
                let mut row = RailRow::new(
                    ElementId::Name(format!("routine-{}", r.id).into()),
                    r.name.clone(),
                )
                .subtitle(repeat_label(&r.repeat))
                .active(shown.as_ref() == Some(&r.id))
                .selector(format!("routines.row:{}", r.id))
                .on_click(move |window, cx| {
                    let id = id.clone();
                    let _ = this.update(cx, |d, cx| d.select(Some(id), window, cx));
                });
                if waiting(&r) {
                    row = row.meta(word("Waiting"));
                } else if !r.enabled {
                    row = row.meta(word("Paused"));
                }
                row.into_any_element()
            })
            .collect();
        if let Some((id, draft)) = &self.draft
            && id.is_empty()
        {
            let name = if draft.name.is_empty() {
                "New routine".to_owned()
            } else {
                draft.name.clone()
            };
            let this = cx.weak_entity();
            rows.push(
                RailRow::new("routine-fresh", name)
                    .active(true)
                    .meta(word("Not saved"))
                    .on_click(move |_, cx| {
                        let _ = this.update(cx, |d, cx| {
                            d.listing = false;
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            );
        }
        rows
    }
}

impl Render for RoutinesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.loaded {
            self.loaded = false;
            let first = self.store.app.read(cx).routines.first().cloned();
            if self.draft.is_none() && first.is_some() {
                self.show(first, window, cx);
            }
        }
        let detail = self.detail(window, cx);
        let this = cx.weak_entity();
        let close = this.clone();
        let list = this.clone();
        let dialog = SplitDialog::new("routines", "Routines", "Routines", detail, move |w, cx| {
            let _ = close.update(cx, |d, cx| d.close(w, cx));
        })
        .listing(self.listing, move |_, cx| {
            let _ = list.update(cx, |d, cx| {
                d.listing = true;
                cx.notify();
            });
        });
        dialog
            .rail(ui::RailGroup::new().children(self.rows(cx)))
            .add(
                RailRow::add("routine-add", "New routine")
                    .selector("routines.add")
                    .on_click(move |w, cx| {
                        let _ = this.update(cx, |d, cx| d.select(None, w, cx));
                    }),
            )
    }
}
