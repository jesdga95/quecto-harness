//! The line under the reply that ends a turn: copy, what the turn spent, how
//! long it ran and when it ended.

use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, div, px};
use state::client::{AssistantItem, TurnCost};
use state::derived::reply_text;
use state::format::{duration, full, k};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{CopyButton, Icon, Placement, Popover, Tooltip};

use crate::time;
use crate::view::TranscriptView;

/// The line's height with the space above it, in CSS px.
pub const HEIGHT: f32 = 30.0;

fn calls(n: i64) -> String {
    format!("{n} {}", if n == 1 { "call" } else { "calls" })
}

/// Which calls the totals leave out.
fn missing(cost: &TurnCost) -> String {
    let uncounted = cost.unrecorded.unwrap_or(0);
    let cut = cost.stopped.unwrap_or(0);
    if uncounted == 0 {
        String::new()
    } else if cut == uncounted {
        format!("{} stopped, not counted", calls(uncounted))
    } else if cut > 0 {
        format!(
            "{} not counted, {} of them stopped",
            calls(uncounted),
            calls(cut)
        )
    } else {
        format!("{} with no usage report", calls(uncounted))
    }
}

impl TranscriptView {
    pub(crate) fn footer(
        &mut self,
        i: usize,
        reply: &AssistantItem,
        cost: TurnCost,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = reply.id.clone();
        let text = {
            let items = &self.store.session.read(cx).items;
            if i < items.len() {
                reply_text(items, i)
            } else {
                String::new()
            }
        };
        let total = cost.input.unwrap_or(0) + cost.tokens;
        let counted = cost.tokens > 0 || cost.unrecorded.unwrap_or(0) == 0;
        let open = self.cost_open.as_ref() == Some(&id);
        let t = cx.theme();
        let (muted, ink, border) = (t.muted, t.text, t.border);

        let chip = |icon: Icon, label: String| {
            div()
                .flex()
                .items_center()
                .gap(u(6.0))
                .px(u(8.0))
                .py(u(3.0))
                .border(u(1.0))
                .border_color(gpui::transparent_black())
                .rounded(u(8.0))
                .text_size(u(12.5))
                .line_height(u(18.75))
                .text_color(muted)
                .child(icon.size(15.0))
                .child(div().mono(cx).whitespace_nowrap().child(label))
        };
        let label = if counted {
            format!("{} tokens", k(total))
        } else {
            "No usage".to_owned()
        };
        let toggle = id.clone();
        let selector = format!("transcript.cost:{id}");
        let trigger = chip(Icon::Database, label)
            .id(SharedString::from(format!("cost:{id}")))
            .debug_selector(move || selector.clone())
            .cursor_pointer()
            .hover(|s| s.bg(border).text_color(ink))
            .when(open, |d| d.bg(border).text_color(ink))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.cost_open = (v.cost_open.as_ref() != Some(&toggle)).then(|| toggle.clone());
                cx.notify();
            }));
        let view = cx.entity().downgrade();
        let popover = Popover::new(SharedString::from(format!("stats:{id}")), trigger)
            .open(open)
            .placement(Placement::FloatUp)
            .width(300.0)
            .on_close(move |_, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.cost_open = None;
                    cx.notify();
                });
            })
            .when(open, |p| p.child(card(&cost, total, counted, cx)));

        let took = div()
            .id(SharedString::from(format!("took:{id}")))
            .tooltip(Tooltip::text(
                "Wall clock from the message to the answer, tool calls included",
            ))
            .child(chip(
                Icon::Clock,
                format!("Took {}", duration(cost.ms as f64)),
            ));
        let copy_selector = format!("transcript.copy:{id}");
        let has_text = !text.is_empty();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(u(4.0))
            .mt(u(10.0))
            .ml(u(-5.0))
            .when(has_text, |d| {
                d.child(
                    div()
                        .debug_selector(move || copy_selector.clone())
                        .child(CopyButton::new(
                            SharedString::from(format!("copy:{id}")),
                            text,
                            "Copy reply",
                        )),
                )
                .child(div().w(u(1.0)).h(u(16.0)).mx(u(6.0)).bg(border))
            })
            .child(div().when(!has_text, |d| d.ml(u(-4.0))).child(popover))
            .child(took)
            .when_some(reply.at, |d, at| {
                d.child(
                    div()
                        .id(SharedString::from(format!("at:{id}")))
                        .tooltip(Tooltip::text(time::full_stamp(at)))
                        .px(u(6.0))
                        .min_w(px(0.0))
                        .mono(cx)
                        .text_size(u(12.5))
                        .line_height(u(18.75))
                        .text_color(muted)
                        .child(time::time_of(at)),
                )
            })
            .into_any_element()
    }
}

/// The turn's figures.
fn card(cost: &TurnCost, total: i64, counted: bool, cx: &gpui::App) -> AnyElement {
    let t = cx.theme();
    let (muted, ink, hair) = (t.muted, t.text, t.hair);
    let who: Vec<&str> = [&cost.agent, &cost.model]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    let input = cost.input;
    let hit = match (input, cost.cached) {
        (Some(input), Some(cached)) if input > 0 => Some(cached as f64 / input as f64 * 100.0),
        _ => None,
    };
    let tile = |name: &'static str, value: String, unit: &'static str| {
        div()
            .flex()
            .flex_col()
            .gap(u(2.0))
            .min_w(px(0.0))
            .child(
                div()
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(muted)
                    .child(name),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .mono(cx)
                    .text_size(u(19.0))
                    .line_height(u(28.5))
                    .text_color(ink)
                    .child(value)
                    .when(!unit.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(u(12.0))
                                .line_height(u(22.0))
                                .text_color(muted)
                                .child(unit),
                        )
                    }),
            )
    };
    let note = |text: String| {
        div()
            .mt(u(14.0))
            .pt(u(10.0))
            .border_t(u(1.0))
            .border_color(hair)
            .text_size(u(12.0))
            .line_height(u(18.0))
            .text_color(muted)
            .child(text)
    };
    let mut tiles = Vec::new();
    if counted {
        tiles.push(tile("Tokens", k(total), ""));
        if let Some(hit) = hit {
            tiles.push(tile("From cache", format!("{}%", hit.round()), ""));
        }
        tiles.push(tile("Generated", k(cost.tokens), ""));
        if cost.tok_per_s > 0.0 {
            tiles.push(tile(
                "Speed",
                format!("{}", cost.tok_per_s.round()),
                "tok/s",
            ));
        }
    }
    let mut pairs = Vec::new();
    let mut tiles = tiles.into_iter().peekable();
    while tiles.peek().is_some() {
        let row = div()
            .flex()
            .gap(u(16.0))
            .children(tiles.by_ref().take(2).map(|t| t.flex_1()));
        pairs.push(row);
    }
    let missing = missing(cost);
    div()
        .flex()
        .flex_col()
        .px(u(10.0))
        .pt(u(8.0))
        .pb(u(6.0))
        .child(
            div()
                .medium()
                .text_size(u(13.0))
                .line_height(u(19.5))
                .child("This turn"),
        )
        .when(!who.is_empty(), |d| {
            d.child(
                div()
                    .mt(u(2.0))
                    .text_size(u(12.0))
                    .line_height(u(18.0))
                    .text_color(muted)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(who.join(" / ")),
            )
        })
        .when(!pairs.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(14.0))
                    .mt(u(14.0))
                    .children(pairs),
            )
        })
        .when(cost.requests > 0, |d| {
            let calls = format!(
                "{} model {}",
                cost.requests,
                if cost.requests == 1 { "call" } else { "calls" }
            );
            d.child(note(match input {
                Some(input) => format!("{calls}, {} prompt tokens", full(input)),
                None => calls,
            }))
        })
        .when(!missing.is_empty(), |d| d.child(note(missing)))
        .into_any_element()
}
