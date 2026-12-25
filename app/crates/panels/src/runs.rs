//! The subagents the session launched: the list, and the chosen run's
//! conversation following its end.

use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, ListAlignment, ListState, SharedString, Window, div, list, px,
};
use state::Store;
use state::client::{Child, TranscriptItem as Item, TurnStatus};
use state::format::status_label;
use steps::StepRow;
use text::{Prose, ProseState};
use theme::{ActiveTheme as _, u, zoomed};
use ui::Icon;

use crate::chrome::{self, Stand};

/// How near the end, in CSS px, the conversation still follows.
const FOLLOW: f32 = 40.0;
const GAP: f32 = 5.25;
/// Keeps the run's text selection apart from the conversation's.
const SELECTION: u32 = 0x52_55_4e;

pub struct RunsPanel {
    store: Store,
    list: ListState,
    /// The run and the item ids the list was last given.
    listed: (String, Vec<String>),
    prose: HashMap<String, Entity<ProseState>>,
}

fn label(status: TurnStatus) -> &'static str {
    let name = match status {
        TurnStatus::Idle => "idle",
        TurnStatus::Loading => "loading",
        TurnStatus::Thinking => "thinking",
        TurnStatus::Streaming => "streaming",
        TurnStatus::Running => "running",
        TurnStatus::Waiting => "waiting",
        TurnStatus::Compacting => "compacting",
    };
    status_label(name)
}

fn stand(run: &Child) -> Stand {
    match run.status {
        TurnStatus::Waiting => Stand::Waiting,
        TurnStatus::Idle => Stand::Rest,
        _ => Stand::Working,
    }
}

fn agent(run: &Child) -> String {
    if run.agent.is_empty() {
        "Agent".into()
    } else {
        run.agent.clone()
    }
}

impl RunsPanel {
    pub fn new(store: Store, _: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store.session, |this: &mut Self, _, cx| {
            this.follow_one(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&store.runs, |this: &mut Self, _, cx| {
            this.sync(cx);
            cx.notify();
        })
        .detach();
        let mut this = RunsPanel {
            store,
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            listed: Default::default(),
            prose: HashMap::new(),
        };
        this.sync(cx);
        this.follow_one(cx);
        this
    }

    /// With nothing followed, the section follows the run still working.
    fn follow_one(&mut self, cx: &mut Context<Self>) {
        if !self.store.runs.read(cx).run_id.is_empty() {
            return;
        }
        let runs = &self.store.session.read(cx).runs;
        let first = runs
            .iter()
            .find(|r| r.status != TurnStatus::Idle)
            .or(runs.first())
            .map(|r| r.id.clone());
        if let Some(id) = first {
            let store = self.store.clone();
            cx.defer(move |cx| {
                if store.runs.read(cx).run_id.is_empty() {
                    store.open_run(id, cx);
                }
            });
        }
    }

    /// How far the conversation is scrolled, in px from its start.
    pub fn scroll_offset(&self) -> f32 {
        -f32::from(self.list.scroll_px_offset_for_scrollbar().y)
    }

    /// Gives the list the run's items, staying at the end if the reader is.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let data = self.store.runs.read(cx);
        let ids: Vec<String> = data.items.iter().map(|i| i.id().to_owned()).collect();
        let run = data.run_id.clone();
        let left =
            self.list.max_offset_for_scrollbar().y + self.list.scroll_px_offset_for_scrollbar().y;
        let fresh = run != self.listed.0 || self.listed.1.is_empty();
        let follow = fresh || left < zoomed(FOLLOW, cx);
        if fresh {
            self.list.reset(ids.len());
            self.prose.clear();
        } else {
            let old = &self.listed.1;
            let same = old.iter().zip(&ids).take_while(|(a, b)| a == b).count();
            self.list.remeasure_items(0..same);
            if same != old.len() || same != ids.len() {
                self.list.splice(same..old.len(), ids.len() - same);
            }
        }
        self.listed = (run, ids);
        if follow {
            self.list.scroll_to_end();
        }
    }

    fn item(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let data = self.store.runs.read(cx);
        let Some(item) = data.items.get(i) else {
            return div().into_any_element();
        };
        let last = i + 1 == data.items.len();
        let working = self
            .store
            .session
            .read(cx)
            .runs
            .iter()
            .any(|r| r.id == data.run_id && r.status != TurnStatus::Idle);
        let item = item.clone();
        let row = match &item {
            Item::User(said) => chrome::text(13.0)
                .line_height(u(13.0 * 1.55))
                .px(u(11.0))
                .py(u(8.0))
                .rounded(u(12.0))
                .bg(cx.theme().surface_2)
                .child(SharedString::from(said.text.clone()))
                .into_any_element(),
            Item::Assistant(reply) => {
                let state = self
                    .prose
                    .entry(reply.id.clone())
                    .or_insert_with(|| {
                        cx.new(|cx| {
                            let mut state = ProseState::new(cx);
                            state.set_order(i as u64);
                            state
                        })
                    })
                    .clone();
                if state.read(cx).source().as_ref() != reply.text {
                    let (text, live) = (reply.text.clone(), reply.streaming);
                    state.update(cx, |s, cx| s.set_text(text, live, cx));
                }
                let store = self.store.clone();
                div()
                    .py(u(3.5))
                    .child(
                        Prose::new(&state).on_action(move |action, _, cx| match action {
                            text::Action::Link(url) => {
                                let lower = url.to_ascii_lowercase();
                                let web = ["http:", "https:", "mailto:"];
                                if web.iter().any(|s| lower.starts_with(s)) {
                                    cx.open_url(url);
                                }
                            }
                            text::Action::File { path, line } => {
                                store.open_link(path, *line as i64, cx);
                            }
                        }),
                    )
                    .into_any_element()
            }
            // A subagent's card is drawn in the conversation that launched it.
            Item::Permission(_) => return div().into_any_element(),
            _ => {
                let view = cx.entity().downgrade();
                StepRow::new(item.clone())
                    .live(last && working)
                    .on_toggle(move |_, cx| {
                        let _ = view.update(cx, |this: &mut Self, cx| {
                            this.list.remeasure_items(i..i + 1);
                            cx.notify();
                        });
                    })
                    .into_any_element()
            }
        };
        div()
            .px(u(14.0))
            .when(i == 0, |d| d.pt(u(3.5)))
            .when(i > 0, |d| d.pt(u(GAP)))
            .when(last, |d| d.pb(u(17.5)))
            .child(row)
            .into_any_element()
    }
}

impl Render for RunsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let runs = self.store.session.read(cx).runs.clone();
        if runs.is_empty() {
            return chrome::empty(
                "No agents",
                Icon::UsersThree,
                "No agents yet",
                "When the model hands a task to another agent, its work shows here while the conversation carries on.",
                cx,
            );
        }
        let open = self.store.runs.read(cx).run_id.clone();
        let working = runs.iter().filter(|r| r.status != TurnStatus::Idle).count();
        let shown = runs.iter().find(|r| r.id == open).cloned();
        let single = runs.len() == 1;
        let warn = cx.theme().warn;
        let word = |run: &Child| {
            let waiting = run.status == TurnStatus::Waiting;
            div()
                .flex_shrink_0()
                .when(waiting, |d| d.text_color(warn))
                .child(if waiting {
                    "Pending"
                } else {
                    label(run.status)
                })
        };

        let mut label_text = format!("{} this session", runs.len());
        if working > 0 {
            label_text = format!("{working} working, {label_text}");
        }
        let mut view = chrome::section(cx).child(chrome::path_row(label_text, working > 0, cx));

        if !single {
            let mut rows = Vec::new();
            for run in &runs {
                let id = run.id.clone();
                let name = format!("runs.row:{id}");
                let title: SharedString = run.title.clone().into();
                rows.push(
                    chrome::row(
                        name,
                        run.id == open,
                        chrome::mark(stand(run), cx),
                        chrome::text(12.5).child(title.clone()),
                        agent(run).into(),
                        Some(word(run).into_any_element()),
                        cx,
                    )
                    .tooltip(ui::Tooltip::text(title))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.open_run(id.clone(), cx);
                    }))
                    .into_any_element(),
                );
            }
            view = view.child(chrome::list_box("runs.list", rows, cx));
        }

        let Some(shown) = shown else {
            return view.child(
                chrome::text(13.0)
                    .px(u(14.0))
                    .pt(u(3.5))
                    .text_color(cx.theme().muted)
                    .child("Pick an agent to see what it is doing."),
            );
        };
        let mut meta = chrome::detail_meta();
        if single {
            meta = meta.child(chrome::mark(stand(&shown), cx));
        }
        meta = meta.child(
            div()
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(cx.theme().text)
                .child(agent(&shown)),
        );
        if single {
            meta = meta.child(word(&shown));
        }
        let id = shown.id.clone();
        let head = chrome::detail_head(cx).child(meta).child(
            chrome::action("runs.open", Icon::ArrowSquareOut, "Open", false, cx)
                .debug_selector(|| "runs.open".into())
                .tooltip(ui::Tooltip::text("Open the conversation"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store.select_session(&id, cx);
                })),
        );
        let entity = cx.entity();
        view.child(head).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    text::area(
                        SELECTION,
                        list(self.list.clone(), move |i, _, cx| {
                            entity.update(cx, |this, cx| this.item(i, cx))
                        })
                        .size_full(),
                    )
                    .autoscroll(),
                )
                .child(ui::scrollbar(&self.list, false, cx)),
        )
    }
}
