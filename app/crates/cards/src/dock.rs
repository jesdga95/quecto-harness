//! The cards docked over the composer: every permission waiting, then the
//! question the turn is open on.

use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{Context, Entity, Window, div};
use state::client::{PermissionItem, ToolItem, tools};
use state::{SessionChanged, Store};
use theme::u;

use crate::{Arrival, PermissionCard, QuestionCard};

/// A key the composer passes on while it is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKey {
    /// Allows the oldest card once.
    Enter,
    /// Denies it.
    Escape,
}

pub struct CardDock {
    store: Store,
    cards: HashMap<String, Entity<PermissionCard>>,
    /// Card ids, oldest first.
    order: Vec<String>,
    question: Option<(String, Entity<QuestionCard>)>,
    /// The key now going down is the repeat of one held.
    held: bool,
    /// When a card last left.
    left: Arrival,
}

impl CardDock {
    pub fn new(store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_in(&store.session, window, |this, _, window, cx| {
            this.sync(window, cx)
        })
        .detach();
        cx.subscribe(&store.session, |this, _, event: &SessionChanged, cx| {
            if matches!(event, SessionChanged::Reset) {
                this.cards.clear();
                this.question = None;
                cx.notify();
            }
        })
        .detach();
        let mut dock = CardDock {
            store,
            cards: HashMap::new(),
            order: Vec::new(),
            question: None,
            held: false,
            left: Arrival::default(),
        };
        // Registered before the composer's, so it is told of a press first.
        let weak = cx.weak_entity();
        cx.intercept_keystrokes(move |event, _, cx| {
            weak.update(cx, |dock, _| dock.held = event.is_held).ok();
        })
        .detach();
        dock.sync(window, cx);
        dock
    }

    /// Whether there is no card to show.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.question.is_none()
    }

    /// Answers the oldest permission card. False when there is none. The repeat
    /// of a held key is taken and does nothing.
    pub fn answer_key(&mut self, key: CardKey, cx: &mut Context<Self>) -> bool {
        let Some(card) = self.order.first().and_then(|id| self.cards.get(id)) else {
            return false;
        };
        if !self.held {
            card.update(cx, |card, cx| match key {
                CardKey::Enter => card.allow_once(cx),
                CardKey::Escape => card.deny(cx),
            });
        }
        true
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.store.session.read(cx);
        let open: Vec<PermissionItem> = session.open_permissions().cloned().collect();
        // A plan is approved from its card in the transcript.
        let question: Option<ToolItem> = session
            .pending_question()
            .filter(|t| t.name == tools::ASK_USER_QUESTION)
            .cloned();
        let order: Vec<String> = open.iter().map(|p| p.id.clone()).collect();
        // What is left may have moved under a pointer, and what comes at once
        // stands in the place of what went.
        let gone = self.order.iter().any(|id| !order.contains(id))
            || self
                .question
                .as_ref()
                .is_some_and(|(id, _)| question.as_ref().is_none_or(|q| q.id != *id));
        if gone {
            self.left.mark(cx);
            for card in self.cards.values() {
                card.update(cx, |c, cx| c.arrival.mark(cx));
            }
        }
        let just_left = self.left.recent(cx);
        let mut changed = order != self.order;
        self.cards.retain(|id, _| order.contains(id));
        for (i, item) in open.into_iter().enumerate() {
            match self.cards.get(&item.id) {
                Some(card) => card.update(cx, |c, cx| c.set(&item, i == 0, cx)),
                None => {
                    let store = self.store.clone();
                    let id = item.id.clone();
                    let card = cx.new(|cx| {
                        let mut card = PermissionCard::new(store, item.clone(), window, cx);
                        card.set(&item, i == 0, cx);
                        if just_left {
                            card.arrival.mark(cx);
                        }
                        card
                    });
                    self.cards.insert(id, card);
                }
            }
        }
        self.order = order;
        match question {
            Some(item) => match &self.question {
                Some((id, card)) if *id == item.id => card.update(cx, |c, cx| c.set(&item, cx)),
                _ => {
                    let store = self.store.clone();
                    let id = item.id.clone();
                    let card = cx.new(|cx| {
                        let mut card = QuestionCard::new(store, item, window, cx);
                        if just_left {
                            card.arrival.mark(cx);
                        }
                        card
                    });
                    self.question = Some((id, card));
                    changed = true;
                }
            },
            None => changed |= self.question.take().is_some(),
        }
        if changed {
            cx.notify();
        }
    }
}

impl Render for CardDock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_empty() {
            return div().into_any_element();
        }
        let max = window.viewport_size().height * 0.45;
        let cards = self
            .order
            .iter()
            .filter_map(|id| self.cards.get(id))
            .cloned();
        let cards: Vec<_> = cards.collect();
        let question = self.question.as_ref().map(|q| q.1.clone());
        div()
            .id("card-dock")
            .flex()
            .flex_col()
            .gap(u(8.0))
            .max_h(max)
            .mb(u(8.0))
            .overflow_y_scroll()
            .children(cards)
            .children(question.map(|q| crate::card(cx).px(u(14.0)).py(u(10.5)).child(q)))
            .into_any_element()
    }
}
