//! The transcript: the slot under the session header.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use cards::PlanCard;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, KeyDownEvent, SharedString, Task,
    Window, canvas, div, px,
};
use state::client::{TranscriptItem as Item, TurnStatus};
use state::turns::{fold_label, is_long, run_label, run_names};
use state::{SessionChanged, Store, derived};
use steps::StepRow;
use text::{Prose, ProseState, Variant};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{Icon, Spinner, focus_ring, focus_visible, transition};

use crate::document::{Document, text_id};
use crate::list::{VList, list};
use crate::rows::{self, Kind, Model, Opened, Row};
use crate::{footer, quote, tiles, user, wait};

pub(crate) const MAX_WIDTH: f32 = 820.0;
pub(crate) const SIDE: f32 = 21.0;
const FOLLOW: f32 = 40.0;
const FOLD_FOLLOW: f32 = 24.0;

pub struct TranscriptView {
    pub(crate) store: Store,
    pub(crate) list: VList,
    pub(crate) model: Model,
    pub(crate) opened: Opened,
    unanswered: BTreeSet<String>,
    prose: HashMap<SharedString, Entity<ProseState>>,
    plans: HashMap<String, Entity<PlanCard>>,
    /// The scroll state of each opened fold that scrolls inside itself.
    folds: HashMap<String, VList>,
    pub(crate) editing: Option<user::Editing>,
    /// The reply whose cost card is open.
    pub(crate) cost_open: Option<String>,
    pub(crate) quote: quote::State,
    scrolled: bool,
    pub(crate) previews: tiles::Previews,
    pub(crate) focus: FocusHandle,
    document: Document,
    dirty: bool,
    status: TurnStatus,
    /// The replies still to be laid out ahead of being seen.
    prepare: bool,
    preparing: Option<Task<()>>,
    width: f32,
    ticking: Option<Task<()>>,
}

impl TranscriptView {
    pub fn new(store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&store.session, |this, _, event: &SessionChanged, cx| {
            if matches!(event, SessionChanged::Reset) {
                this.reset(cx);
            }
            this.dirty = true;
            cx.notify();
        })
        .detach();
        cx.observe(&store.session, |this, _, cx| {
            this.dirty = true;
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle();
        let quote = quote::State::new(window, cx);
        TranscriptView {
            store,
            list: VList::new(FOLLOW),
            model: Model::default(),
            opened: Opened::default(),
            unanswered: BTreeSet::new(),
            prose: HashMap::new(),
            plans: HashMap::new(),
            folds: HashMap::new(),
            editing: None,
            cost_open: None,
            quote,
            scrolled: false,
            previews: Default::default(),
            focus,
            document: Document::default(),
            dirty: true,
            status: TurnStatus::Idle,
            prepare: true,
            preparing: None,
            width: 0.0,
            ticking: None,
        }
    }

    /// The distance scrolled from the start, in window pixels.
    pub fn scroll_offset(&self) -> f32 {
        self.list.scrolled()
    }

    pub fn scroll_to(&mut self, y: f32, cx: &mut Context<Self>) {
        self.list.scroll_to(y);
        cx.notify();
    }

    /// The stored names of the files whose previews are held.
    #[doc(hidden)]
    pub fn held_previews(&self) -> Vec<String> {
        self.previews.keys()
    }

    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.list.to_end();
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.list.reset();
        self.scrolled = false;
        self.previews.clear(cx);
        self.opened = Opened::default();
        self.prose.clear();
        self.plans.clear();
        self.folds.clear();
        self.editing = None;
        self.cost_open = None;
        self.prepare = true;
        self.preparing = None;
        self.document.clear(cx);
        steps::clear(cx);
    }

    /// Something the reader did changed what rows there are.
    pub(crate) fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.notify();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let zoom = cx.theme().zoom();
        let session = self.store.session.read(cx);
        self.model = rows::build(session, &self.opened);
        self.unanswered = derived::unanswered(&session.items);
        let status = session.status;
        // A compaction is the one wait worth being taken to.
        if status == TurnStatus::Compacting && self.status != status {
            self.list.to_end();
        }
        self.status = status;
        self.list.set_rows(
            self.model
                .rows
                .iter()
                .map(|r| (r.key.clone(), (r.gap + estimate(r, &session.items)) * zoom)),
        );
        let selectable = self.document.update(session, &self.model, &self.opened);
        // Text that is still growing goes to the reply that shows it.
        let grown: Vec<(Entity<ProseState>, String, bool)> = session
            .items
            .iter()
            .rev()
            .take(8)
            .filter_map(|item| match item {
                Item::Assistant(a) => {
                    let state = self.prose.get(&reply_key(&a.id))?;
                    let held = state.read(cx);
                    (held.source().as_ref() != a.text || (held.busy() && !a.streaming))
                        .then(|| (state.clone(), a.text.clone(), a.streaming))
                }
                _ => None,
            })
            .collect();
        selectable.apply(cx);
        for (state, text, live) in grown {
            state.update(cx, |s, cx| s.set_text(text, live, cx));
        }
    }

    /// The state that draws one text, made on first sight.
    pub(crate) fn prose(
        &mut self,
        key: SharedString,
        source: &str,
        live: bool,
        order: u64,
        setup: impl FnOnce(&mut ProseState),
        cx: &mut Context<Self>,
    ) -> Entity<ProseState> {
        if let Some(state) = self.prose.get(&key) {
            let changed = state.read(cx).source().as_ref() != source;
            let source = changed.then(|| source.to_owned());
            state.update(cx, |s, cx| {
                s.set_order(order);
                if let Some(source) = source {
                    s.set_text(source, live, cx);
                }
            });
            return state.clone();
        }
        let source = source.to_owned();
        let state = cx.new(|cx| {
            let mut state = ProseState::new(cx);
            setup(&mut state);
            state.set_order(order);
            state.set_text(source, live, cx);
            state
        });
        self.prose.insert(key, state.clone());
        state
    }

    /// Lays replies out off the main thread, newest first, so that scrolling to
    /// one only paints it.
    fn prepare(&mut self, column: f32, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.prepare) || column <= 0.0 {
            return;
        }
        let theme = cx.theme();
        let params = text::Params {
            width: column,
            zoom: theme.zoom(),
            mono: theme.mono(),
            variant: Variant::Reply,
        };
        let replies: Vec<(usize, String, String)> = self
            .store
            .session
            .read(cx)
            .items
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, item)| match item {
                Item::Assistant(a) if !a.streaming && !a.text.is_empty() => {
                    Some((i, a.id.clone(), a.text.clone()))
                }
                _ => None,
            })
            .collect();
        if replies.is_empty() {
            // Nothing has arrived yet.
            self.prepare = self.store.session.read(cx).items.is_empty();
            return;
        }
        let system = cx.text_system().clone();
        self.preparing = Some(cx.spawn(async move |this, cx| {
            let mut rest = replies.into_iter().peekable();
            while rest.peek().is_some() {
                let chunk: Vec<_> = rest.by_ref().take(32).collect();
                let (system, params) = (system.clone(), params.clone());
                let laid = cx
                    .background_executor()
                    .spawn(async move {
                        chunk
                            .into_iter()
                            .map(|(i, id, text)| {
                                let layout =
                                    text::prepare(&system, &text, true, params.clone(), None);
                                (i, id, text, Arc::new(layout))
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                let held = this.update(cx, |this, cx| {
                    let zoom = cx.theme().zoom();
                    for (i, id, text, layout) in laid {
                        let height = layout.height;
                        let state = this.prose(
                            reply_key(&id),
                            &text,
                            false,
                            order(i, 0),
                            |s| {
                                s.set_id(text_id(&id));
                                s.set_quotable(true);
                            },
                            cx,
                        );
                        state.update(cx, |s, cx| s.set_layout(layout, cx));
                        // The margins above and below, and the line under it.
                        let under = match this.store.session.read(cx).items.get(i) {
                            Some(Item::Assistant(a)) if a.cost.is_some() => footer::HEIGHT,
                            _ => 0.0,
                        };
                        this.list
                            .suggest(&format!("i:{id}").into(), height + (19.25 + under) * zoom);
                    }
                    cx.notify();
                });
                if held.is_err() {
                    break;
                }
            }
        }));
    }

    /// Ticks the wait clock once a second while the model is awaited.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.store.session.read(cx).awaiting_model {
            self.ticking = None;
        } else if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    /// One row of the column, with the space above it.
    fn row(
        &mut self,
        row: &Row,
        last: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = self.body(row, window, cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(u(MAX_WIDTH))
                    .px(u(SIDE))
                    .pt(u(row.gap))
                    .when(last, |d| d.pb(u(rows::EDGE)))
                    .child(body),
            )
            .into_any_element()
    }

    fn body(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &row.kind {
            Kind::Item { item } => self.item(*item, window, cx),
            Kind::Step { item, indent } => {
                let inner = self.item(*item, window, cx);
                if *indent {
                    div()
                        .flex()
                        .flex_col()
                        .pl(u(23.0))
                        .child(inner)
                        .into_any_element()
                } else {
                    inner
                }
            }
            Kind::Fold { turn } => self.fold_head(*turn, window, cx),
            Kind::Said { item } => self.said(*item, window, cx),
            Kind::Run { turn, steps } => self.run_row(*turn, steps, window, cx),
            Kind::More { turn } => self.more(*turn, cx),
            Kind::Live { turn } => self.live(*turn, window, cx),
            Kind::Wait => wait::row(self.store.session.read(cx), cx),
        }
    }

    fn at(&self, i: usize, cx: &App) -> Option<Item> {
        self.store.session.read(cx).items.get(i).cloned()
    }

    fn item(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.at(i, cx) else {
            return div().into_any_element();
        };
        let id = item.id().to_owned();
        match &item {
            Item::User(user) => self.user(i, user, window, cx),
            Item::Assistant(reply) => {
                let body = if reply.text.is_empty() && !reply.streaming {
                    div()
                        .text_size(u(14.0))
                        .line_height(u(21.0))
                        .text_color(cx.theme().muted)
                        .child("Ended without a reply.")
                        .into_any_element()
                } else {
                    self.prose.remove(&SharedString::from(format!("note:{id}")));
                    let row = text_id(&id);
                    let state = self.prose(
                        reply_key(&id),
                        &reply.text,
                        reply.streaming,
                        order(i, 0),
                        |s| {
                            s.set_id(row);
                            s.set_quotable(true);
                        },
                        cx,
                    );
                    Prose::new(&state)
                        .on_action(self.on_action())
                        .into_any_element()
                };
                let selector = format!("transcript.item:{id}");
                let inner = div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .flex_col()
                    .w_full()
                    .child(body)
                    .when_some(reply.cost.clone(), |d, cost| {
                        d.child(self.footer(i, reply, cost, cx))
                    });
                div()
                    .flex()
                    .flex_col()
                    .py(u(7.0))
                    .child(inner)
                    .into_any_element()
            }
            Item::Mode(mode) => {
                let t = cx.theme();
                let (ink, ink_2, accent) = (t.text, t.text_2, t.accent);
                let title = if mode.title.is_empty() {
                    String::new()
                } else {
                    format!(": {}", mode.title)
                };
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.0))
                    .mt(u(8.0))
                    .mb(u(4.0))
                    .text_size(u(14.0))
                    .line_height(u(21.0))
                    .text_color(ink_2)
                    .child(Icon::CheckCircle.size(15.0).color(accent))
                    .child(
                        div()
                            .flex()
                            .min_w(px(0.0))
                            .child(div().medium().text_color(ink).child("Plan approved"))
                            .child(title),
                    )
                    .into_any_element()
            }
            Item::Status(status) => notice(Icon::ArrowsLeftRight, &status.text, false, cx),
            Item::Error(error) => notice(Icon::Warning, &error.message, true, cx),
            Item::Tool(tool) if rows::is_plan_card(&item) => {
                let card = match self.plans.get(&id) {
                    Some(card) => {
                        card.update(cx, |c, cx| c.set(tool, cx));
                        card.clone()
                    }
                    None => {
                        let (store, tool) = (self.store.clone(), tool.clone());
                        let card = cx.new(|cx| PlanCard::new(store, tool, window, cx));
                        self.plans.insert(id.clone(), card.clone());
                        card
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .py(u(7.0))
                    .child(card)
                    .into_any_element()
            }
            _ => {
                let session = self.store.session.read(cx);
                let live = session.status != TurnStatus::Idle && i + 1 == session.items.len();
                let view = cx.entity().downgrade();
                StepRow::new(item.clone())
                    .live(live)
                    .opened(self.unanswered.contains(&id))
                    .on_toggle(move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    })
                    .into_any_element()
            }
        }
    }

    /// Opens what a link or a file name in a text points at.
    pub(crate) fn on_action(&self) -> impl Fn(&text::Action, &mut Window, &mut App) + 'static {
        let store = self.store.clone();
        move |action, _, cx| match action {
            text::Action::Link(url) => {
                let lower = url.to_ascii_lowercase();
                if ["http:", "https:", "mailto:"]
                    .iter()
                    .any(|s| lower.starts_with(s))
                {
                    cx.open_url(url);
                }
            }
            text::Action::File { path, line } => store.open_link(path, *line as i64, cx),
        }
    }

    fn fold_head(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.model.turns.get(n) else {
            return div().into_any_element();
        };
        let key = turn.key.clone();
        let session = self.store.session.read(cx);
        let items = &session.items;
        let open = self.opened.turns.contains(&key);
        let live = turn.live;
        let waiting = live && self.model.wait_turn.as_deref() == Some(key.as_str());
        let label = fold_label(items, &turn.fold);
        let title = session.draft.as_ref().map_or("", |d| d.title.as_str());
        let now = (live && !waiting).then(|| derived::now_step(items, &turn.fold, title));
        let clock = waiting.then(|| wait::clock(session)).flatten();
        let ruled = !turn.rest.is_empty() || open;

        let id = SharedString::from(format!("fold:{key}"));
        let turned = caret_turn(id.clone().into(), open, window, cx);

        let t = cx.theme();
        let (muted, ink, hair, sep, mode_spin, accent) =
            (t.muted, t.text, t.hair, t.border_2, t.mode_spin, t.accent);
        let selector = format!("transcript.fold:{key}");
        let focus = window
            .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true))
            .read(cx)
            .clone();
        let ringed = focus_visible(&focus, window);
        let toggle = key.clone();
        let small = |text: String| {
            div()
                .flex_shrink_0()
                .text_size(u(12.0))
                .line_height(u(18.0))
                .child(text)
        };
        let now_line = |name: String, desc: String| {
            div()
                .flex()
                .flex_1()
                .gap(u(4.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(div().medium().text_color(ink).flex_shrink_0().child(name))
                .when(!desc.is_empty(), |d| {
                    d.child(div().flex_shrink_0().text_color(sep).child("\u{b7}"))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(desc.replace('\n', " ")),
                        )
                })
        };
        div()
            .id(id)
            .debug_selector(move || selector.clone())
            .track_focus(&focus)
            .relative()
            .flex()
            .items_center()
            .gap(u(6.0))
            .w_full()
            .pt(u(6.0))
            .pb(u(10.0))
            .border_b(u(1.0))
            .border_color(if ruled {
                hair
            } else {
                gpui::transparent_black()
            })
            .text_size(u(14.0))
            .line_height(u(21.0))
            .text_color(muted)
            .cursor_pointer()
            .hover(|s| s.text_color(ink))
            .on_click(cx.listener(move |v, _, _, cx| {
                if !v.opened.turns.remove(&toggle) {
                    v.opened.turns.insert(toggle.clone());
                }
                v.changed(cx);
            }))
            .map(|d| {
                if live {
                    let (name, desc) =
                        now.unwrap_or_else(|| ("Working on it".into(), String::new()));
                    d.child(
                        Spinner::new(SharedString::from(format!("spin:{key}"))).color(mode_spin),
                    )
                    .child(now_line(name, desc))
                    .children(clock)
                    .child(small(label))
                } else {
                    d.child(label)
                }
            })
            .child(Icon::CaretRight.size(13.0).rotate(turned))
            .when(ringed, |d| d.child(focus_ring(accent, 0.0, 0.0)))
            .into_any_element()
    }

    fn said(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.at(i, cx) else {
            return div().into_any_element();
        };
        let id = item.id().to_owned();
        let (text, note, from, files, live) = match &item {
            Item::Assistant(a) => (a.text.clone(), true, String::new(), Vec::new(), a.streaming),
            Item::User(user) => (
                user.text.clone(),
                false,
                user.from.clone(),
                user.files.clone(),
                false,
            ),
            _ => return div().into_any_element(),
        };
        let long = is_long(&text);
        let open = long && self.opened.text.contains(&id);
        let turned = caret_turn(format!("said:{id}").into(), open, window, cx);
        let t = cx.theme();
        let (ink, ink_2, mode, accent, sep, hover) =
            (t.text, t.text_2, t.mode, t.accent, t.border_2, t.surface_2);
        let mark = if note {
            Icon::ChatText.size(15.0).color(mode)
        } else if from.is_empty() {
            Icon::User.size(15.0).color(accent)
        } else {
            Icon::Robot.size(15.0).color(accent)
        };
        let desc_ink = if note { ink_2 } else { ink };
        let row = div()
            .id(SharedString::from(format!("said:{id}")))
            .flex()
            .gap(u(8.0))
            .mx(u(-8.0))
            .px(u(8.0))
            .py(u(5.0))
            .rounded(u(8.0))
            .text_size(u(13.0))
            .line_height(u(19.5))
            .text_color(ink)
            .map(|d| {
                if long {
                    d.items_center()
                } else {
                    d.items_start()
                }
            })
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .when(!long, |d| d.mt(u(2.5)))
                    .child(mark),
            )
            .when(!note, |d| {
                d.child(
                    div()
                        .medium()
                        .whitespace_nowrap()
                        .child(if from.is_empty() {
                            "You".to_owned()
                        } else {
                            from.clone()
                        }),
                )
                .child(div().text_color(sep).child("\u{b7}"))
            });
        let row = if long {
            let toggle = id.clone();
            row.cursor_pointer()
                .hover(|s| s.bg(hover))
                .on_click(cx.listener(move |v, _, _, cx| {
                    if !v.opened.text.remove(&toggle) {
                        v.opened.text.insert(toggle.clone());
                    }
                    v.changed(cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(desc_ink)
                        .child(first_line(&text)),
                )
                .child(Icon::CaretRight.size(13.0).color(sep).rotate(turned))
        } else {
            let body = if note {
                self.note(&id, i, &text, live, cx)
            } else {
                self.message(&id, "said", i, &text, desc_ink, None, window, cx)
            };
            row.child(div().flex().flex_col().flex_1().min_w(px(0.0)).child(body))
        };
        let body = open.then(|| {
            if note {
                self.note(&id, i, &text, live, cx)
            } else {
                self.message(&id, "open", i, &text, ink_2, None, window, cx)
            }
        });
        let below = |child: AnyElement| {
            div()
                .flex()
                .flex_col()
                .mt(u(4.0))
                .mb(u(8.0))
                .ml(u(23.0))
                .child(child)
        };
        let tiles = (!files.is_empty()).then(|| self.tiles(Some(&id), &files, cx));
        let selector = format!("transcript.said:{id}");
        div()
            .debug_selector(move || selector.clone())
            .flex()
            .flex_col()
            .w_full()
            .child(row)
            .children(tiles.map(below))
            .children(body.map(below))
            .into_any_element()
    }

    fn note(
        &mut self,
        id: &str,
        i: usize,
        text: &str,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.prose.remove(&reply_key(id));
        let row = text_id(id);
        let state = self.prose(
            format!("note:{id}").into(),
            text,
            live,
            order(i, 0),
            |s| {
                s.set_id(row);
                s.set_variant(Variant::Note);
                s.set_files(false);
            },
            cx,
        );
        Prose::new(&state)
            .on_action(self.on_action())
            .into_any_element()
    }

    fn run_row(
        &mut self,
        n: usize,
        steps: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = &self.store.session.read(cx).items;
        let (Some(turn), Some(key)) = (
            self.model.turns.get(n),
            steps
                .first()
                .and_then(|&i| items.get(i))
                .map(|i| i.id().to_owned()),
        ) else {
            return div().into_any_element();
        };
        let open = rows::run_open(turn, steps, items, &self.opened);
        let (label, names) = (run_label(items, steps), run_names(items, steps));
        let turned = caret_turn(format!("run:{key}").into(), open, window, cx);
        let t = cx.theme();
        let (ink, muted, sep, hover) = (t.text, t.muted, t.border_2, t.surface_2);
        div()
            .id(SharedString::from(format!("run:{key}")))
            .flex()
            .items_center()
            .gap(u(8.0))
            .mx(u(-8.0))
            .px(u(8.0))
            .py(u(5.0))
            .rounded(u(8.0))
            .text_size(u(13.0))
            .line_height(u(19.5))
            .text_color(ink)
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.opened.runs.insert(key.clone(), !open);
                v.changed(cx);
            }))
            .child(Icon::Stack.size(15.0).color(muted))
            .child(div().medium().whitespace_nowrap().child(label))
            .child(div().text_color(sep).child("\u{b7}"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(muted)
                    .child(names),
            )
            .child(Icon::CaretRight.size(13.0).color(sep).rotate(turned))
            .into_any_element()
    }

    fn more(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.model.turns.get(n) else {
            return div().into_any_element();
        };
        let key = turn.key.clone();
        let flat = self.opened.flat.contains(&key);
        let items = &self.store.session.read(cx).items;
        let count = turn
            .fold
            .iter()
            .filter(|&&i| !matches!(items.get(i), Some(Item::Assistant(_) | Item::User(_))))
            .count();
        let t = cx.theme();
        let (muted, ink, hover) = (t.muted, t.text, t.surface_2);
        div()
            .flex()
            .child(
                div()
                    .id(SharedString::from(format!("more:{key}")))
                    .ml(u(-6.0))
                    .px(u(6.0))
                    .py(u(2.0))
                    .rounded(u(6.0))
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(hover).text_color(ink))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !v.opened.flat.remove(&key) {
                            v.opened.flat.insert(key.clone());
                        }
                        v.changed(cx);
                    }))
                    .child(if flat {
                        "Group the steps".to_owned()
                    } else {
                        format!("Show all {count} steps")
                    }),
            )
            .into_any_element()
    }

    fn live(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.model.turns.get(n) else {
            return div().into_any_element();
        };
        let key = turn.key.clone();
        let zoom = cx.theme().zoom();
        let inner = self
            .folds
            .entry(key.clone())
            .or_insert_with(|| VList::new(FOLD_FOLLOW * zoom))
            .clone();
        let items = &self.store.session.read(cx).items;
        let rows = rows::fold_rows(n, turn, items, &self.opened);
        inner.set_rows(
            rows.iter()
                .map(|r| (r.key.clone(), (r.gap + estimate(r, items)) * zoom)),
        );
        let max = (400.0 * zoom).min(f32::from(window.viewport_size().height) * 0.5);
        let view = cx.entity();
        let element = list(
            SharedString::from(format!("live:{key}")),
            &inner,
            move |ix, window, cx| {
                let Some(row) = rows.get(ix).cloned() else {
                    return div().into_any_element();
                };
                view.update(cx, |v, cx| {
                    let body = v.body(&row, window, cx);
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .px(u(8.0))
                        .when(ix > 0, |d| d.pt(u(row.gap)))
                        .child(body)
                        .into_any_element()
                })
            },
        )
        .fit(max);
        // Step rows bleed 8px into the padding at each side.
        div()
            .flex()
            .flex_col()
            .mx(u(-8.0))
            .child(element)
            .into_any_element()
    }

    fn keys(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        if stroke.modifiers.modified() || !self.focus.is_focused(window) {
            return;
        }
        let page = f32::from(self.list.viewport().size.height) * 0.875;
        let at = self.list.scrolled();
        let to = match stroke.key.as_str() {
            "up" => at - 40.0,
            "down" => at + 40.0,
            "pageup" => at - page,
            "pagedown" => at + page,
            "home" => 0.0,
            "end" => self.list.total(),
            _ => return,
        };
        self.list.scroll_to(to);
        self.scrolled = true;
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        self.tick(cx);
        let view_width = f32::from(self.list.viewport().size.width);
        let zoom = cx.theme().zoom();
        if view_width > 0.0 {
            let column = view_width.min(MAX_WIDTH * zoom) - 2.0 * SIDE * zoom;
            if column != self.width {
                self.width = column;
                self.prepare = true;
            }
            self.prepare(column, cx);
        } else {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }

        let count = self.model.rows.len();
        let view = cx.entity();
        let keep = self.editing.as_ref().and_then(|e| {
            let key = format!("i:{}", e.id);
            self.model.rows.iter().position(|r| r.key.as_ref() == key)
        });
        let element = list("transcript-list", &self.list, move |ix, window, cx| {
            view.update(cx, |v, cx| match v.model.rows.get(ix).cloned() {
                Some(row) => v.row(&row, ix + 1 == count, window, cx),
                None => div().into_any_element(),
            })
        })
        .keep(keep);

        let away = !self.list.following();
        let popover = self.quote_popover(window, cx);
        let weak = cx.entity().downgrade();
        let t = cx.theme();
        let (hair, surface, ink_2, surface_2) = (t.hair, t.surface, t.text_2, t.surface_2);
        let column = div()
            .id("transcript")
            .debug_selector(|| "transcript.scroller".into())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keys))
            .size_full()
            .child(element);
        div()
            .relative()
            .size_full()
            .min_h(px(0.0))
            .on_scroll(cx.listener(|v, _, _, cx| {
                if !std::mem::replace(&mut v.scrolled, true) {
                    cx.notify();
                }
            }))
            .child(text::area(0, column))
            // The thumb shows a scroll the reader makes, not the view's own
            // move to the end as a session opens.
            .when(self.scrolled, |d| {
                d.child(ui::scrollbar(&self.list, false, cx))
            })
            // The copy and quote keys have no focused element to go to.
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        // The selection is settled once the release has been handled.
                        let shown = weak.clone();
                        window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                let shown = shown.clone();
                                window.defer(cx, move |window, cx| {
                                    let _ = shown.update(cx, |v, cx| v.quote_show(window, cx));
                                });
                            }
                        });
                        let extended = weak.clone();
                        window.on_key_event(move |event: &gpui::KeyUpEvent, _, window, cx| {
                            let stroke = &event.keystroke;
                            if stroke.modifiers.shift
                                && matches!(stroke.key.as_str(), "up" | "down" | "left" | "right")
                            {
                                let _ = extended.update(cx, |v, cx| v.quote_show(window, cx));
                            }
                        });
                        let weak = weak.clone();
                        window.on_key_event(move |event: &KeyDownEvent, phase, window, cx| {
                            if phase != gpui::DispatchPhase::Capture {
                                return;
                            }
                            let taken = weak
                                .update(cx, |v, cx| v.window_key(event, window, cx))
                                .unwrap_or(false);
                            if taken {
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .when(away, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(u(14.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("transcript-to-end")
                                .debug_selector(|| "transcript.to_end".into())
                                .size(u(32.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(u(10.0))
                                .border(u(1.0))
                                .border_color(hair)
                                .bg(surface)
                                .text_color(ink_2)
                                .cursor_pointer()
                                .hover(|s| s.bg(surface_2))
                                .on_click(cx.listener(|v, _, _, cx| v.scroll_to_end(cx)))
                                .child(Icon::ArrowDown.size(14.0)),
                        ),
                )
            })
            .children(popover)
    }
}

impl TranscriptView {
    fn window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let stroke = &event.keystroke;
        if stroke.key == "c" && stroke.modifiers.platform {
            return text::copy_selection(window, cx);
        }
        self.quote_key(event, window, cx)
    }
}

/// A line of the log that is not a message.
/// The angle of a row's caret this frame. A row drawn already open starts turned.
fn caret_turn(id: ElementId, open: bool, window: &mut Window, cx: &mut App) -> f32 {
    let target = if open { 1.0 } else { 0.0 };
    let turn = Duration::from_millis(120);
    transition::number(&id, "caret", target, turn, window, cx) * std::f32::consts::FRAC_PI_2
}

fn notice(icon: Icon, text: &str, bad: bool, cx: &App) -> AnyElement {
    let t = cx.theme();
    let color = if bad { t.crit } else { t.muted };
    div()
        .flex()
        .items_center()
        .gap(u(7.0))
        .py(u(5.0))
        .text_size(u(13.0))
        .line_height(u(19.5))
        .text_color(color)
        .child(icon.size(15.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(text.replace('\n', " ")),
        )
        .into_any_element()
}

pub(crate) fn reply_key(id: &str) -> SharedString {
    format!("reply:{id}").into()
}

/// Where a text comes among the others, for a selection across them.
pub(crate) fn order(item: usize, part: u64) -> u64 {
    item as u64 * 8 + part
}

/// The first line of a long text, without its markdown marks.
pub(crate) fn first_line(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or("");
    let rest = line.trim_start_matches('#');
    let line = if rest.len() < line.len() && rest.starts_with(char::is_whitespace) {
        rest.trim_start()
    } else if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        rest.trim_start()
    } else {
        line
    };
    line.replace("**", "").replace('`', "")
}

/// The height to assume for a row not yet drawn, in CSS px, without its gap.
fn estimate(row: &Row, items: &[Item]) -> f32 {
    let lines = |text: &str, per: usize| {
        text.lines()
            .map(|l| l.len().div_ceil(per).max(1))
            .sum::<usize>() as f32
    };
    match &row.kind {
        Kind::Fold { .. } => 38.0,
        Kind::Item { item } | Kind::Step { item, .. } => match items.get(*item) {
            Some(Item::User(u)) => 64.0 + 21.0 * lines(&u.text, 80),
            Some(Item::Assistant(a)) => {
                let under = if a.cost.is_some() {
                    footer::HEIGHT
                } else {
                    0.0
                };
                14.0 + 24.0 * lines(&a.text, 90) + under
            }
            _ => 30.0,
        },
        Kind::Live { .. } => 200.0,
        Kind::More { .. } => 22.0,
        _ => 30.0,
    }
}
