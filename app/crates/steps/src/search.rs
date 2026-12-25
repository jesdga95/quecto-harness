//! What a search found: one card a page, its passages clamped to three lines.

use client::ToolItem;
use code::{Memory, MonoBlock};
use gpui::prelude::*;
use gpui::{
    App, ElementId, IntoElement, RenderOnce, SharedString, TextRun, Window, canvas, div, px,
};
use state::format::search_provider_label;
use state::search::{SearchHit, hits};
use theme::{ActiveTheme as _, FontExt as _, u};

fn child(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(id.clone().into(), name.into())
}

/// A link-like line that flips something.
fn more(id: ElementId, label: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let mode = cx.theme().mode;
    div()
        .id(id)
        .medium()
        .text_size(u(11.5))
        .line_height(u(17.25))
        .text_color(mode)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(label)
}

#[derive(IntoElement)]
pub struct SearchResults {
    id: ElementId,
    item: ToolItem,
}

impl SearchResults {
    /// `item` is a `web_search` call.
    pub fn new(id: impl Into<ElementId>, item: ToolItem) -> SearchResults {
        SearchResults {
            id: id.into(),
            item,
        }
    }
}

impl RenderOnce for SearchResults {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let item = self.item;
        let id = self.id;
        let found = hits(item.meta.as_ref(), &item.output);
        if found.is_empty() {
            // A search that found nothing, or failed, is its own sentence.
            return div().when(!item.output.is_empty(), |d| {
                d.child(MonoBlock::new(child(&id, "output"), item.output))
            });
        }
        let t = cx.theme();
        let (muted, border_2) = (t.muted, t.border_2);
        let meta = |k: &str| item.meta.as_ref().and_then(|m| m.get(k));
        let provider = meta("provider")
            .and_then(|v| v.as_str())
            .map(search_provider_label)
            .unwrap_or("")
            .to_owned();
        let dropped = meta("dropped").and_then(|v| v.as_i64()).unwrap_or(0);
        let count = format!(
            "{} {}",
            found.len(),
            if found.len() == 1 {
                "result"
            } else {
                "results"
            }
        );
        let raw_key: SharedString = format!("{id}-raw").into();
        let raw = Memory::is_open(&raw_key, cx);
        let note = |text: String| div().text_color(muted).child(text);

        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(u(7.0))
            .text_size(u(11.5))
            .line_height(u(17.25))
            .text_color(muted)
            .when(!provider.is_empty(), |d| {
                d.child(provider)
                    .child(div().text_color(border_2).child("\u{b7}"))
            })
            .child(count);
        let cards: Vec<_> = found
            .into_iter()
            .enumerate()
            .map(|(i, hit)| Card {
                id: child(&id, format!("hit{i}")),
                hit,
                index: i,
            })
            .collect();
        let toggle = raw_key.clone();
        let foot = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(u(10.0))
            .text_size(u(11.5))
            .line_height(u(17.25))
            .when(dropped > 0, |d| {
                let results = if dropped == 1 { "result" } else { "results" };
                d.child(note(format!(
                    "{dropped} {results} came back with no address and were dropped."
                )))
            })
            .when(item.truncated, |d| {
                d.child(note("Truncated, head and tail kept".into()))
            })
            .child(
                more(
                    child(&id, "raw"),
                    if raw {
                        "Hide what the model read"
                    } else {
                        "What the model read"
                    },
                    cx,
                )
                .on_click(move |_, window, cx| {
                    Memory::set_open(toggle.clone(), !raw, cx);
                    window.refresh();
                }),
            );
        div()
            .flex()
            .flex_col()
            .gap(u(8.0))
            .child(head)
            .children(cards)
            .child(foot)
            .when(raw, |d| {
                d.child(MonoBlock::new(child(&id, "output"), item.output))
            })
    }
}

#[derive(IntoElement)]
struct Card {
    id: ElementId,
    hit: SearchHit,
    index: usize,
}

/// The lines a passage takes at `width` window pixels.
fn lines_of(text: &str, width: f32, size: f32, window: &mut Window) -> usize {
    let run = TextRun {
        len: text.len(),
        font: gpui::font(theme::SANS),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_text(
            text.to_owned().into(),
            px(size),
            &[run],
            Some(px(width)),
            None,
        )
        .map_or(1, |lines| {
            lines.iter().map(|l| l.wrap_boundaries().len() + 1).sum()
        })
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const CLAMP: usize = 3;
        let t = cx.theme();
        let zoom = t.zoom();
        let (ink, ink_2, muted, border_2, mode, hair, surface, surface_2) = (
            t.text,
            t.text_2,
            t.muted,
            t.border_2,
            t.mode,
            t.hair,
            t.surface,
            t.surface_2,
        );
        let (hit, id) = (self.hit, self.id);
        let key: SharedString = format!("{id}-open").into();
        let open = Memory::is_open(&key, cx);
        let sub: Vec<&str> = [
            if hit.url.is_none() {
                "No address"
            } else {
                &hit.host
            },
            &hit.published,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
        let sub = sub.join(" \u{b7} ");
        let title = if hit.title.is_empty() {
            hit.host.clone()
        } else {
            hit.title.clone()
        };
        let initial = [&hit.host, &hit.title]
            .iter()
            .find_map(|s| s.chars().next())
            .unwrap_or('?')
            .to_uppercase()
            .to_string();

        // The width the passages were given last frame decides what is cut.
        let width = window.use_keyed_state(child(&id, "width"), cx, |_, _| 0.0f32);
        let room = *width.read(cx);
        let mut lines = Vec::new();
        if room > 0.0 {
            for passage in &hit.body {
                lines.push(lines_of(passage, room, 12.5 * zoom, window));
            }
        }
        let over = lines.iter().sum::<usize>() > CLAMP;
        let mut left = CLAMP;
        let mut passages = Vec::new();
        for (i, passage) in hit.body.iter().enumerate() {
            if !open && left == 0 {
                break;
            }
            let takes = lines.get(i).copied().unwrap_or(left);
            passages.push(
                div()
                    .when(i > 0, |d| {
                        d.mt(u(7.0))
                            .pt(u(7.0))
                            .border_t(u(1.0))
                            .border_dashed()
                            .border_color(hair)
                    })
                    .child(
                        div()
                            .when(!open, |d| {
                                d.line_clamp(takes.min(left).max(1)).text_ellipsis()
                            })
                            .child(passage.clone()),
                    ),
            );
            left = left.saturating_sub(takes);
        }
        let measure = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let now = f32::from(bounds.size.width);
                if (*width.read(cx) - now).abs() > 0.5 {
                    width.update(cx, |w, _| *w = now);
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(0.0));

        let head = div()
            .flex()
            .items_start()
            .gap(u(9.0))
            .child(
                div()
                    .pt(u(4.0))
                    .mono(cx)
                    .text_size(u(11.0))
                    .line_height(u(16.5))
                    .text_color(border_2)
                    .child(format!("{}", self.index + 1)),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .size(u(22.0))
                    .mt(u(1.0))
                    .rounded(u(6.0))
                    .bg(surface_2)
                    .medium()
                    .text_size(u(11.0))
                    .line_height(u(16.5))
                    .text_color(ink_2)
                    .child(initial),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(u(1.0))
                    .child(
                        div()
                            .id(child(&id, "title"))
                            .medium()
                            .text_size(u(13.5))
                            .line_height(u(19.575))
                            .text_color(if hit.url.is_some() { ink } else { ink_2 })
                            .child(title)
                            .when_some(hit.url.clone(), |d, url| {
                                d.cursor_pointer()
                                    .hover(|s| s.text_color(mode).underline())
                                    .on_click(move |_, _, cx| cx.open_url(&url))
                            }),
                    )
                    .when(!sub.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(u(11.5))
                                .line_height(u(17.25))
                                .text_color(muted)
                                .child(sub),
                        )
                    }),
            );
        let toggle = key.clone();
        div()
            .pt(u(11.0))
            .px(u(13.0))
            .pb(u(12.0))
            .border(u(1.0))
            .border_color(hair)
            .rounded(u(14.0))
            .bg(surface)
            .hover(|s| s.border_color(border_2))
            .child(head)
            .when(!hit.body.is_empty(), |d| {
                d.child(
                    div()
                        .relative()
                        .mt(u(8.0))
                        .text_size(u(12.5))
                        .line_height(u(20.625))
                        .text_color(ink_2)
                        .child(measure)
                        .children(passages),
                )
            })
            .when(over, |d| {
                d.child(
                    div().flex().mt(u(6.0)).child(
                        more(
                            child(&id, "more"),
                            if open { "Show less" } else { "Read more" },
                            cx,
                        )
                        .on_click(move |_, window, cx| {
                            Memory::set_open(toggle.clone(), !open, cx);
                            window.refresh();
                        }),
                    ),
                )
            })
    }
}
