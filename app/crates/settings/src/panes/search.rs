//! The web search provider, its account and the limits.

use client::protocol::SearchProbeRequest;
use client::{SearchConfig, protocol::SearchAccount};
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div};
use state::{drafts, format};
use theme::{ActiveTheme, u};
use ui::{Button, Choose, OptionPicker, TextField};

use super::{SettingsDialog, View as PaneView};
use crate::css;
use crate::fields::{Line, Typed};

#[derive(Clone, Copy)]
enum Field {
    Url,
    Key,
    Hits,
    Chars,
    Timeout,
}

pub(super) struct View {
    url: Line,
    key: Line,
    hits: Line,
    chars: Line,
    timeout: Line,
    /// The provider the address and key were filled from.
    shown: String,
    testing: bool,
    tested: bool,
    works: bool,
}

fn account(s: &SearchConfig) -> Option<&SearchAccount> {
    s.providers.iter().find(|p| p.name == s.provider)
}

impl Field {
    fn saved(self, s: &SearchConfig) -> String {
        match self {
            Field::Url => account(s).map(|a| a.url.clone()).unwrap_or_default(),
            Field::Key => account(s).map(|a| a.key.clone()).unwrap_or_default(),
            Field::Hits => s.max_hits.to_string(),
            Field::Chars => s.max_chars.to_string(),
            Field::Timeout => s.timeout_s.to_string(),
        }
    }
}

impl View {
    pub(super) fn new(
        search: &SearchConfig,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> View {
        let mut make = |field: Field, placeholder: &str| {
            Line::new(
                placeholder,
                &field.saved(search),
                window,
                cx,
                move |this: &mut SettingsDialog, what, text, window, cx| {
                    this.search_typed(field, what, &text, window, cx);
                },
            )
        };
        let url = make(Field::Url, "https://api.exa.ai");
        let key = make(Field::Key, "The key for the account");
        let hits = make(Field::Hits, "");
        let chars = make(Field::Chars, "");
        let timeout = make(Field::Timeout, "");
        key.state.update(cx, |s, cx| s.set_masked(true, window, cx));
        View {
            url,
            key,
            hits,
            chars,
            timeout,
            shown: search.provider.clone(),
            testing: false,
            tested: false,
            works: false,
        }
    }

    fn line(&self, field: Field) -> &Line {
        match field {
            Field::Url => &self.url,
            Field::Key => &self.key,
            Field::Hits => &self.hits,
            Field::Chars => &self.chars,
            Field::Timeout => &self.timeout,
        }
    }
}

impl SettingsDialog {
    fn search_typed(
        &mut self,
        field: Field,
        what: Typed,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(PaneView::Search(view)) = &mut self.view else {
            return;
        };
        let search = &mut self.draft.search;
        match what {
            Typed::Change => {
                let name = search.provider.clone();
                let whole = |range, to: &mut i64| {
                    if let Some(n) = drafts::clamped(text, range) {
                        *to = n;
                    }
                };
                match field {
                    Field::Url | Field::Key => {
                        if let Some(a) = search.providers.iter_mut().find(|p| p.name == name) {
                            match field {
                                Field::Url => a.url = text.trim().to_owned(),
                                _ => a.key = text.to_owned(),
                            }
                            view.tested = false;
                            view.works = false;
                        }
                    }
                    Field::Hits => whole(drafts::SEARCH_HITS, &mut search.max_hits),
                    Field::Chars => whole(drafts::SEARCH_CHARS, &mut search.max_chars),
                    Field::Timeout => whole(drafts::SEARCH_TIMEOUT, &mut search.timeout_s),
                }
            }
            Typed::Blur => {
                if matches!(field, Field::Hits | Field::Chars | Field::Timeout) {
                    let kept = field.saved(search);
                    view.line(field).set(&kept, window, cx);
                }
            }
            Typed::Enter => {}
        }
        cx.notify();
    }

    /// One billed request, sent with what is on screen, so a key can be tried
    /// before it is saved.
    fn test_key(&mut self, cx: &mut Context<Self>) {
        let Some(PaneView::Search(view)) = &mut self.view else {
            return;
        };
        let provider = self.draft.search.provider.clone();
        if provider.is_empty() || view.testing {
            return;
        }
        view.testing = true;
        view.tested = true;
        view.works = false;
        let at = SearchProbeRequest {
            provider,
            url: Some(view.url.text(cx).trim().to_owned()),
            key: Some(view.key.text(cx)),
        };
        let reply = self.store.probe_search(at, cx);
        cx.spawn(async move |this, cx| {
            let works = matches!(reply.await, Ok(Ok(r)) if r.ok);
            let _ = this.update(cx, |this, cx| {
                if let Some(PaneView::Search(view)) = &mut this.view {
                    view.testing = false;
                    view.works = works;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn search_cards(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let search = self.draft.search.clone();
        let muted = cx.theme().muted;
        let (ok, crit) = (cx.theme().ok, cx.theme().crit);
        let Some(PaneView::Search(view)) = &self.view else {
            return Vec::new();
        };
        let why = if search.provider.is_empty() {
            "Off leaves web_search out of every request."
        } else if search.paused {
            "Turned off in the composer's + menu, which turns it back on."
        } else if !search.ready {
            "Named but no working key yet: the tool is not offered until a key is saved."
        } else {
            "The harness offers web_search to every turn."
        };
        let names: Vec<String> = std::iter::once(String::new())
            .chain(search.known.iter().cloned())
            .collect();
        let options = names
            .iter()
            .map(|name| {
                if name.is_empty() {
                    Choose::new("Off").hint("Off leaves web_search out of every request.")
                } else {
                    Choose::new(format::search_provider_label(name).to_owned())
                        .hint(format::search_provider_hint(name))
                }
            })
            .collect();
        let selected = names
            .iter()
            .position(|n| *n == search.provider)
            .unwrap_or(0);
        let this = cx.weak_entity();
        let picker = OptionPicker::new("search-provider", "Search provider", options, selected)
            .inline()
            .on_pick(move |i, _, cx| {
                if let Some(name) = names.get(i) {
                    let name = name.clone();
                    let _ = this.update(cx, |d, cx| {
                        d.draft.search.provider = name;
                        cx.notify();
                    });
                }
            });
        let provider = css::field_card(cx).child(css::head_row(
            css::titled(css::head("Provider"), css::muted(12.0, why, cx)),
            picker,
        ));
        let mut cards = vec![provider.into_any_element()];

        if account(&search).is_some() {
            let status = if view.testing {
                Some(css::waiting("search-test", "Testing the key", cx))
            } else if view.works {
                Some(css::text(12.0, "The key works.").text_color(ok))
            } else if view.tested {
                Some(
                    css::text(
                        12.0,
                        "The search provider did not answer. Check the address and the key.",
                    )
                    .text_color(crit),
                )
            } else {
                None
            };
            let mut foot = div().flex().flex_col().gap(u(5.25));
            if let Some(status) = status {
                foot = foot.child(status);
            }
            let test = css::named(
                "settings.search_test",
                Button::new("search-test-key")
                    .small()
                    .label(if view.testing { "Testing" } else { "Test key" })
                    .disabled(view.testing)
                    .tooltip("Sends one billed search with what is in the fields below")
                    .on_click(cx.listener(|d, _, _, cx| d.test_key(cx))),
            );
            cards.push(
                css::field_card(cx)
                    .child(css::head_row(
                        css::head(format::search_provider_label(&search.provider).to_owned()),
                        test,
                    ))
                    .child(css::grid(
                        2,
                        vec![
                            css::labeled(
                                "Address",
                                css::named("settings.search_url", TextField::new(&view.url.state)),
                                None,
                                cx,
                            ),
                            css::labeled(
                                "API key",
                                css::named("settings.search_key", TextField::new(&view.key.state)),
                                None,
                                cx,
                            ),
                        ],
                    ))
                    .child(
                        foot.child(
                            css::text(11.5, "One search is billed, including this test.")
                                .text_color(muted),
                        ),
                    )
                    .into_any_element(),
            );
        }

        let limit = |label: &'static str, line: &Line, hint: &'static str| {
            css::labeled(label, TextField::new(&line.state), Some(hint.into()), cx)
        };
        cards.push(
            css::field_card(cx)
                .child(css::head("Limits"))
                .child(css::grid(
                    3,
                    vec![
                        limit(
                            "Results",
                            &view.hits,
                            "1 to 25. Ten is one request; past ten each result is billed on its \
                             own.",
                        ),
                        limit(
                            "Characters",
                            &view.chars,
                            "What one search may carry in total, shared across its results. The \
                             output limit caps it.",
                        ),
                        limit("Timeout", &view.timeout, "Seconds, 1 to 120."),
                    ],
                ))
                .into_any_element(),
        );
        cards
    }

    /// Shows the account of the provider now named.
    pub(super) fn follow_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PaneView::Search(view)) = &mut self.view else {
            return;
        };
        if view.shown == self.draft.search.provider {
            return;
        }
        view.shown.clone_from(&self.draft.search.provider);
        if account(&self.draft.search).is_none() {
            return;
        }
        view.url
            .set(&Field::Url.saved(&self.draft.search), window, cx);
        view.key
            .set(&Field::Key.saved(&self.draft.search), window, cx);
        view.tested = false;
        view.works = false;
    }
}
