//! The composer: the queue and the cards over it, and the box a message is
//! written in with its attachments, quotes and per-turn controls.

mod chips;
mod input;
mod kept;
mod mention;
mod refused;
mod stack;
mod tiles;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use cards::CardDock;
use gpui::prelude::*;
use gpui::{
    Context, Entity, ExternalPaths, FocusHandle, Focusable as _, SharedString, Subscription, Task,
    WeakEntity, Window, canvas, div, px,
};
use state::client::protocol::{Effort, PermMode, WorkMode};
use state::client::{Steer, Todo, TranscriptItem, TurnStatus};
use state::quote::{Quote, with_quotes};
use state::{SessionChanged, Store};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::input::AreaState;
use ui::input::engine::{InputEditorStyle, InputEvent};
use ui::{Button, Icon, IconButton, IconStyle, Variant};

use crate::tiles::Attachment;

/// A message carries at most this many files.
const MAX_FILES: usize = 5;
/// The field grows to this many lines, then scrolls.
const MAX_LINES: usize = 6;

/// Whether a turn is running. A compaction offers no stop.
pub(crate) fn running(status: TurnStatus) -> bool {
    !matches!(status, TurnStatus::Idle | TurnStatus::Compacting)
}

/// Everything the composer draws from the session and the settings, so a batch
/// of streamed text that changes none of it redraws nothing.
#[derive(Clone, PartialEq)]
struct Shown {
    session: String,
    project: String,
    empty_screen: bool,
    status: TurnStatus,
    thinking: bool,
    asking: bool,
    blocked: bool,
    editing: String,
    mode: WorkMode,
    offers_plan: bool,
    perm: PermMode,
    effort: Option<Effort>,
    todos: Vec<Todo>,
    steers: Vec<Steer>,
}

impl Shown {
    fn read(store: &Store, cx: &gpui::App) -> Shown {
        let app = store.app.read(cx);
        let s = store.session.read(cx);
        let asking = s.pending_question().is_some();
        let thinking = running(s.status)
            && s.answer_now
            && matches!(s.items.last(), Some(TranscriptItem::Reasoning(_)));
        Shown {
            session: s.id.clone(),
            project: app.project_path.clone(),
            empty_screen: s.items.is_empty(),
            status: s.status,
            thinking,
            asking,
            blocked: asking || s.blocking_permission().is_some(),
            editing: s.editing.clone(),
            mode: s.work_mode.clone(),
            offers_plan: app.offers_plan(s.toolset.as_ref(), &s.tools),
            perm: app.perm_mode(s.routine_mode.as_ref()),
            effort: s.effort.clone(),
            todos: s.todos.clone(),
            steers: s.steers.clone(),
        }
    }

    /// Sending with no session creates one, so the field only needs a project.
    fn disabled(&self) -> bool {
        self.blocked || (self.session.is_empty() && self.project.is_empty())
    }

    /// Where the draft being typed belongs.
    fn draft_key(&self) -> String {
        if self.session.is_empty() {
            format!("new:{}", self.project)
        } else {
            self.session.clone()
        }
    }

    fn placeholder(&self) -> &'static str {
        if self.asking {
            "Answer the card above first"
        } else if self.blocked {
            "Answer the permission card above first"
        } else if self.mode == WorkMode::Plan {
            "Describe the change to plan"
        } else if self.empty_screen {
            "Describe what you want to build"
        } else {
            "Message the agent, @ to quote a file"
        }
    }
}

#[derive(Default)]
struct Draft {
    text: String,
    files: Vec<Attachment>,
    /// Only those of a refused message wait here.
    quotes: Vec<Quote>,
}

/// What was being written, by where it belongs.
pub struct Drafts(HashMap<String, Draft>, Home);

/// The composer now on screen, where a refused message goes back to.
type Home = Rc<RefCell<WeakEntity<Composer>>>;

pub struct Composer {
    store: Store,
    home: Home,
    field: Entity<AreaState>,
    cards: Entity<CardDock>,
    /// Holds focus for anything inside the box.
    within: FocusHandle,
    shown: Shown,
    files: Vec<Attachment>,
    /// Drafts left behind in other sessions.
    drafts: HashMap<String, Draft>,
    kept: kept::Kept,
    /// What was typed before a queued message was taken in to be reworded.
    held: String,
    /// The first message of the empty screen, while it is on its way.
    first: Option<refused::First>,
    /// The sent message being recalled, counted from the newest, and the text
    /// it put in the field.
    recalled: Option<(usize, String)>,
    mention: Option<input::Mention>,
    search: Option<Task<()>>,
    menu: Option<chips::Menu>,
    queue_open: bool,
    todos_open: bool,
    quotes_seen: u64,
    /// The box's width in CSS pixels, as last laid out.
    width: Rc<Cell<f32>>,
    _subscriptions: Vec<Subscription>,
}

impl Composer {
    pub fn new(store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shown = Shown::read(&store, cx);
        let field = ui::input::area_state(shown.placeholder(), 1, MAX_LINES, window, cx);
        let cards = cx.new(|cx| CardDock::new(store.clone(), window, cx));
        let quotes_seen = store.quotes.read(cx).added;
        let composer = cx.entity().downgrade();
        let (kept, drafts) = kept::Kept::open(store.drafts_path());
        let subscriptions =
            vec![
                cx.observe_self(|this, cx| this.keep_soon(cx)),
                cx.on_app_quit(|this, cx| {
                    this.keep(cx);
                    async {}
                }),
                cx.subscribe(&store.session, |this, _, event: &SessionChanged, cx| {
                    if let SessionChanged::Deleted(id) = event {
                        this.drafts.remove(id);
                        this.keep_soon(cx);
                    }
                }),
                cx.subscribe_in(&field, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => this.typed(window, cx),
                        InputEvent::Blur => {
                            this.mention = None;
                            cx.notify();
                        }
                        InputEvent::Focus => cx.notify(),
                        InputEvent::PressEnter { .. } => {}
                    }
                }),
                cx.observe_in(&store.session, window, |this, _, window, cx| {
                    this.sync(window, cx)
                }),
                cx.observe_in(&store.app, window, |this, _, window, cx| {
                    this.sync(window, cx);
                    cx.notify();
                }),
                cx.observe(&store.dock, |_, _, cx| cx.notify()),
                cx.observe(&cards, |_, _, cx| cx.notify()),
                cx.observe_in(&store.quotes, window, |this, quotes, window, cx| {
                    let added = quotes.read(cx).added;
                    if added != this.quotes_seen {
                        this.quotes_seen = added;
                        this.focus(window, cx);
                    }
                    cx.notify();
                }),
                // Keys that answer from anywhere on the page.
                cx.intercept_keystrokes(move |event, window, cx| {
                    let Some(composer) = composer.upgrade() else {
                        return;
                    };
                    let taken =
                        composer.update(cx, |this, cx| this.page_key(&event.keystroke, window, cx));
                    if taken {
                        cx.stop_propagation();
                    }
                }),
            ];
        Composer {
            home: Rc::new(RefCell::new(cx.entity().downgrade())),
            store,
            field,
            cards,
            within: cx.focus_handle(),
            shown,
            files: Vec::new(),
            drafts,
            kept,
            held: String::new(),
            first: None,
            recalled: None,
            mention: None,
            search: None,
            menu: None,
            queue_open: true,
            todos_open: false,
            quotes_seen,
            width: Rc::new(Cell::new(820.0)),
            _subscriptions: subscriptions,
        }
    }

    /// Takes out everything being written, for a composer replacing this one.
    pub fn leave(&mut self, cx: &mut Context<Self>) -> Drafts {
        let text = if self.shown.editing.is_empty() {
            self.text(cx).to_string()
        } else {
            std::mem::take(&mut self.held)
        };
        let left = Draft {
            text,
            files: std::mem::take(&mut self.files),
            quotes: self.store.quotes.update(cx, |q, _| q.take()),
        };
        self.drafts.insert(self.shown.draft_key(), left);
        self.kept.stop();
        Drafts(std::mem::take(&mut self.drafts), self.home.clone())
    }

    /// Holds what another composer left, each to show where it was written.
    pub fn take_over(&mut self, drafts: Drafts, cx: &mut Context<Self>) {
        self.drafts = drafts.0;
        *drafts.1.borrow_mut() = cx.entity().downgrade();
        self.home = drafts.1;
    }

    /// Takes the caret.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.focus(window, cx));
    }

    /// The text in the field.
    pub fn text(&self, cx: &gpui::App) -> SharedString {
        self.field.read(cx).value()
    }

    pub(crate) fn set_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| {
            let end = text.len();
            f.set_value(text, window, cx);
            f.set_selected_range(end..end, cx);
        });
        self.mention = None;
    }

    /// Takes in what the session and the settings now say.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = Shown::read(&self.store, cx);
        if next == self.shown {
            return;
        }
        let was = std::mem::replace(&mut self.shown, next);
        let now = &self.shown;
        let (moved, key, old_key) = (was.session != now.session, now.draft_key(), was.draft_key());
        let (editing, placeholder, disabled) =
            (now.editing.clone(), now.placeholder(), now.disabled());

        // A quote belongs to the transcript it came from.
        if moved && !was.session.is_empty() {
            self.store.quotes.update(cx, |q, cx| {
                q.take();
                cx.notify();
            });
        }
        if key != old_key {
            // The session made by a first message keeps what was typed since.
            let made = was.session.is_empty() && moved && self.born();
            if !made {
                let text = if was.editing.is_empty() {
                    self.text(cx).to_string()
                } else {
                    std::mem::take(&mut self.held)
                };
                let files = std::mem::take(&mut self.files);
                let quotes = Vec::new();
                let left = Draft {
                    text,
                    files,
                    quotes,
                };
                self.drafts.insert(old_key, left);
                let draft = self.drafts.remove(&key).unwrap_or_default();
                self.files = draft.files;
                self.load_previews(cx);
                self.quote_first(draft.quotes, cx);
                if editing.is_empty() {
                    self.set_text(draft.text, window, cx);
                } else {
                    self.held = draft.text;
                }
            }
            self.recalled = None;
        }
        // A queued message taken in to be reworded fills the field. What was
        // typed comes back when the edit ends.
        if editing != was.editing {
            if editing.is_empty() {
                let held = std::mem::take(&mut self.held);
                self.set_text(held, window, cx);
            } else {
                if was.editing.is_empty() {
                    self.held = self.text(cx).to_string();
                }
                let text = self.store.session.read(cx).edit_text.clone();
                self.set_text(text, window, cx);
                self.focus(window, cx);
            }
        }
        self.field.update(cx, |f, cx| {
            f.set_placeholder(placeholder, window, cx);
            f.set_readonly(disabled, cx);
        });
        if disabled && !was.disabled() && self.field.read(cx).focus_handle(cx).is_focused(window) {
            window.blur(cx);
        }
        cx.notify();
    }

    /// The placeholder is the text colour at half strength, and half of that
    /// while the field is off.
    fn tint_placeholder(&self, cx: &mut Context<Self>) {
        let share = if self.shown.disabled() { 0.25 } else { 0.5 };
        let style = InputEditorStyle {
            muted_foreground: theme::fade(cx.theme().text, share),
            ..Default::default()
        };
        self.field.update(cx, |f, _| f.set_editor_style(style));
    }

    /// Replaces the text being written.
    pub fn set_draft(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text(text, window, cx);
        cx.notify();
    }

    /// The paths of the files waiting to be sent.
    pub fn attached(&self) -> Vec<String> {
        self.files.iter().map(|f| f.path.clone()).collect()
    }

    /// Nothing to send.
    fn is_empty(&self, cx: &gpui::App) -> bool {
        self.files.is_empty()
            && self.store.quotes.read(cx).items.is_empty()
            && self.field.read(cx).text().chars().all(char::is_whitespace)
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.is_empty(cx);
        if !self.shown.editing.is_empty() {
            if !empty {
                self.save_edit(window, cx);
            }
            return;
        }
        if self.shown.disabled() || empty {
            return;
        }
        let quotes = self.store.quotes.update(cx, |q, cx| {
            cx.notify();
            q.take()
        });
        let message = with_quotes(&quotes, &self.text(cx));
        let taken = self.taken(quotes, cx);
        let files = taken.message.files.iter().map(|f| f.path.clone()).collect();
        self.recalled = None;
        self.set_text(String::new(), window, cx);
        let reply = self.store.send(message, files, cx);
        self.give_back_if_refused(taken, reply, window, cx);
        cx.notify();
    }

    fn quotes(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let items = self.store.quotes.read(cx).items.clone();
        if items.is_empty() {
            return None;
        }
        let t = cx.theme();
        let (sunk, ink, ink_2, muted, hair) = (t.surface_2, t.text, t.text_2, t.muted, t.hair);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(u(6.0))
                .mb(u(7.0))
                .px(u(8.75))
                .pt(u(5.25))
                .children(items.into_iter().enumerate().map(|(i, quote)| {
                    div()
                        .flex()
                        .items_start()
                        .gap(u(8.0))
                        .py(u(7.0))
                        .pr(u(10.0))
                        .pl(u(12.0))
                        .rounded(u(10.0))
                        .bg(sunk)
                        .text_color(ink_2)
                        .text_size(u(12.5))
                        .line_height(u(18.125))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(u(3.0))
                                .child(div().line_clamp(3).child(SharedString::from(quote.text)))
                                .when(!quote.note.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .text_color(muted)
                                            .text_size(u(11.5))
                                            .line_height(u(16.675))
                                            .child(SharedString::from(quote.note)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("composer.quote_remove:{i}"))
                                .id(("quote-remove", i))
                                .size(u(20.0))
                                .flex_none()
                                .mt(u(-1.0))
                                .mr(u(-4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(u(6.0))
                                .text_color(muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hair).text_color(ink))
                                .child(Icon::X.size(12.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.store.quotes.update(cx, |q, cx| {
                                        q.remove(i);
                                        cx.notify();
                                    })
                                })),
                        )
                })),
        )
    }

    fn edit_badge(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.shown.editing.is_empty() {
            return None;
        }
        let t = cx.theme();
        let (ink, ink_2, muted, hair) = (t.text, t.text_2, t.muted, t.hair);
        Some(
            div()
                .flex()
                .items_center()
                .gap(u(6.0))
                .mb(u(8.0))
                .px(u(8.75))
                .pt(u(5.25))
                .text_size(u(12.0))
                .line_height(u(18.0))
                .text_color(muted)
                .child(
                    div()
                        .medium()
                        .text_color(ink_2)
                        .child("Editing queued message"),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .debug_selector(|| "composer.edit_cancel".into())
                        .id("edit-cancel")
                        .flex()
                        .items_center()
                        .gap(u(4.0))
                        .px(u(6.0))
                        .py(u(2.0))
                        .rounded(u(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hair).text_color(ink))
                        .child(Icon::X.size(11.0))
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.store.cancel_steer_edit(cx))),
                ),
        )
    }

    fn controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let empty = self.is_empty(cx);
        let running = running(self.shown.status);
        let disabled = self.shown.disabled();
        let mode_chip = self.shown.offers_plan.then(|| self.mode_chip(cx));
        let named = |name: &'static str, child: gpui::AnyElement| {
            div()
                .flex_none()
                .debug_selector(move || name.into())
                .child(child)
        };
        let send = |style: IconStyle, off: bool, cx: &mut Context<Self>| {
            named(
                "composer.send",
                IconButton::new("send", Icon::ArrowRight, "Send")
                    .style(style)
                    .no_tooltip()
                    .disabled(off)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    .into_any_element(),
            )
        };
        // Stop keeps its place while a turn runs, and a message typed against
        // that turn is sent from the button beside it.
        let beside = (running && !empty).then(|| send(IconStyle::Composer, false, cx));
        let answer = self.shown.thinking.then(|| {
            named(
                "composer.answer_now",
                Button::new("answer-now")
                    .variant(Variant::AnswerNow)
                    .icon(Icon::Lightning)
                    .label("Answer now")
                    .on_click(cx.listener(|this, _, _, cx| this.store.answer_now(cx)))
                    .into_any_element(),
            )
        });
        let last = if running {
            named(
                "composer.stop",
                IconButton::new("stop", Icon::Square, "Stop")
                    .style(IconStyle::Send)
                    .icon_size(12.0)
                    .no_tooltip()
                    .on_click(cx.listener(|this, _, _, cx| this.store.stop(cx)))
                    .into_any_element(),
            )
        } else {
            send(IconStyle::Send, disabled || empty, cx)
        };
        div()
            .flex()
            .items_center()
            .gap(u(5.25))
            .mt(u(8.75))
            .child(self.add_menu(disabled, window, cx))
            .children(mode_chip)
            .child(self.permission_chip(cx))
            .child(div().flex_1())
            .child(self.agent_chip(cx))
            .children(beside)
            .children(answer)
            .child(last)
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tint_placeholder(cx);
        let focused = self.within.contains_focused(window, cx);
        let queue = self.queue(window, cx);
        let todos = self.todos(window, cx);
        let badge = self.edit_badge(cx);
        let tiles = (!self.files.is_empty()).then(|| self.tiles(cx).into_any_element());
        let quotes = self.quotes(cx);
        let field = self.field_area(cx);
        let controls = self.controls(window, cx);

        // The width decides which words the chips can spare.
        let width = self.width.clone();
        let entity = cx.entity().downgrade();
        let zoom = cx.theme().zoom();
        let measure = canvas(
            move |bounds, window, _| {
                let now = f32::from(bounds.size.width) / zoom;
                let was = width.replace(now);
                if (was <= chips::NARROW) != (now <= chips::NARROW)
                    || (was <= chips::NARROWEST) != (now <= chips::NARROWEST)
                {
                    window.on_next_frame(move |_, cx| {
                        entity.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let panel = ui::composer_surface("composer", focused, window, cx)
            .debug_selector(|| "composer.root".into())
            .track_focus(&self.within)
            .relative()
            .w_full()
            .p(u(10.0))
            .child(measure)
            .children(todos)
            .children(badge)
            .children(tiles)
            .children(quotes)
            .child(field)
            .child(controls);

        div()
            .id("composer-drop")
            .flex()
            .flex_col()
            .w_full()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attach_paths(paths.paths().to_vec(), cx)
            }))
            .child(self.cards.clone())
            .children(queue)
            .child(panel)
    }
}
