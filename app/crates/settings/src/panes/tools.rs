//! The MCP servers in brief, the tool preset, and what a turn sends.

use std::{collections::BTreeSet, f32::consts::FRAC_PI_2};

use client::protocol::{McpState, ToolSpec, Toolset};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, TextRun, Window, div, prelude::FluentBuilder,
    px,
};
use state::Store;
use theme::{ActiveTheme, FontExt, u};
use ui::{Button, Choose, Icon, Label, OptionPicker, Switch, Variant};

use super::{SettingsDialog, View as PaneView};
use crate::css;

#[derive(Default)]
pub(super) struct View {
    open: BTreeSet<String>,
}

impl View {
    /// Both are read on each visit; the last answer stays drawn meanwhile.
    pub(super) fn new(store: &Store, cx: &mut Context<SettingsDialog>) -> View {
        store.load_tool_debug(cx);
        store.load_mcp(cx);
        View::default()
    }
}

const PRESETS: [(Toolset, &str, &str, &str); 3] = [
    (
        Toolset::Full,
        "full",
        "Full",
        "Every tool the harness ships with.",
    ),
    (
        Toolset::Minimal,
        "minimal",
        "Minimal",
        "Reads and edits files, runs commands.",
    ),
    (
        Toolset::ReadOnly,
        "readonly",
        "Read only",
        "Looks around and asks. Changes nothing.",
    ),
];

impl SettingsDialog {
    /// The names the draft sends.
    fn tools_on(&self, cx: &gpui::App) -> BTreeSet<String> {
        let config = &self.draft.config;
        if config.toolset == Toolset::Custom {
            return config.tools.iter().cloned().collect();
        }
        let key = PRESETS
            .iter()
            .find(|p| p.0 == config.toolset)
            .map_or("full", |p| p.1);
        self.store
            .app
            .read(cx)
            .tool_debug
            .as_ref()
            .and_then(|d| d.sent.get(key))
            .map(|list| list.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// A pick that matches a preset is that preset. The last tool stays on.
    fn toggle_tool(&mut self, name: &str, wanted: bool, cx: &mut Context<Self>) {
        let mut next = self.tools_on(cx);
        let Some(data) = &self.store.app.read(cx).tool_debug else {
            return;
        };
        let group = data
            .linked
            .iter()
            .find(|g| g.iter().any(|n| n == name))
            .cloned()
            .unwrap_or_else(|| vec![name.to_owned()]);
        for n in group {
            if wanted {
                next.insert(n);
            } else {
                next.remove(&n);
            }
        }
        if next.is_empty() {
            return;
        }
        let same = PRESETS.iter().find(|p| {
            data.sent.get(p.1).is_some_and(|list| {
                list.len() == next.len() && list.iter().all(|n| next.contains(n))
            })
        });
        if let Some(preset) = same {
            self.draft.config.toolset = preset.0.clone();
        } else {
            self.draft.config.toolset = Toolset::Custom;
            self.draft.config.tools = data
                .tools
                .iter()
                .map(|t| t.name.clone())
                .filter(|n| next.contains(n))
                .collect();
        }
        cx.notify();
    }

    fn flip_tool_card(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(PaneView::Tools(view)) = &mut self.view {
            if !view.open.remove(name) {
                view.open.insert(name.to_owned());
            }
            cx.notify();
        }
    }

    pub(super) fn tool_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = self.store.app.read(cx);
        let servers = app.mcp.len();
        let running = app
            .mcp
            .iter()
            .filter(|s| s.state == McpState::Running)
            .count();
        let data = app.tool_debug.clone();
        let mcp_line = if servers == 0 {
            "None yet. An enabled server's tools reach every agent.".to_owned()
        } else {
            let noun = if servers == 1 { "server" } else { "servers" };
            let up = if running > 0 {
                format!(", {running} running")
            } else {
                String::new()
            };
            format!("{servers} {noun}{up}.")
        };
        let mcp = css::field_card(cx).child(css::head_row(
            css::titled(css::head("MCP servers"), css::muted(12.0, mcp_line, cx)),
            Button::new("manage-mcp")
                .variant(Variant::Ghost)
                .small()
                .label("Manage servers")
                .on_click(cx.listener(|d, _, w, cx| d.manage(true, w, cx))),
        ));

        let config = &self.draft.config;
        let custom = config.toolset == Toolset::Custom || !config.tools.is_empty();
        let mut values: Vec<Toolset> = PRESETS.iter().map(|p| p.0.clone()).collect();
        let mut options: Vec<Choose> = PRESETS.iter().map(|p| Choose::new(p.2).hint(p.3)).collect();
        if custom {
            values.push(Toolset::Custom);
            options.push(Choose::new("Custom").hint("Your own pick."));
        }
        let selected = values
            .iter()
            .position(|v| *v == config.toolset)
            .unwrap_or(0);
        let this = cx.weak_entity();
        let picker = OptionPicker::new("tool-preset", "Preset", options, selected).on_pick(
            move |i, _, cx| {
                if let Some(value) = values.get(i) {
                    let value = value.clone();
                    let _ = this.update(cx, |d, cx| {
                        d.draft.config.toolset = value;
                        cx.notify();
                    });
                }
            },
        );
        let preset = css::field_card(cx).child(
            div()
                .flex()
                .flex_col()
                .gap(u(5.25))
                .child(css::head("Preset"))
                .child(css::muted(
                    11.5,
                    "Which tools the model can reach for. Applies to new sessions: a session keeps \
                     the tools it was started with.",
                    cx,
                ))
                .child(picker),
        );
        let mut cards = vec![mcp.into_any_element(), preset.into_any_element()];
        let Some(data) = data else {
            cards.push(
                css::field_card(cx)
                    .child(Label::new("Loading the tool list…"))
                    .into_any_element(),
            );
            return cards;
        };

        let on = self.tools_on(cx);
        let tokens: i64 = data
            .tools
            .iter()
            .filter(|t| on.contains(&t.name))
            .map(|t| t.tokens)
            .sum();
        let count = format!(
            "{} of {} tools · about {:.1}k tokens",
            on.len(),
            data.tools.len(),
            tokens as f64 / 1000.0
        );
        let mut debug = css::field_card(cx)
            .child(css::head_row(
                css::head("What a turn sends"),
                css::muted(11.5, count, cx),
            ))
            .child(css::muted(
                11.5,
                "In the order the model sees them. Open a card for its parameters.",
                cx,
            ));
        for (i, spec) in data.tools.iter().enumerate() {
            let others: Vec<String> = data
                .linked
                .iter()
                .find(|g| g.contains(&spec.name))
                .map(|g| g.iter().filter(|n| **n != spec.name).cloned().collect())
                .unwrap_or_default();
            debug =
                debug.child(self.tool_card(i, spec, on.contains(&spec.name), others, window, cx));
        }
        cards.push(debug.into_any_element());
        cards
    }

    fn tool_card(
        &self,
        i: usize,
        spec: &ToolSpec,
        on: bool,
        others: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = cx.theme();
        let (hair, fill, text_2) = (t.hair, t.surface_2, t.text_2);
        let open = matches!(&self.view, Some(PaneView::Tools(v)) if v.open.contains(&spec.name));
        let params = spec.params.as_deref().unwrap_or_default();
        let noun = if params.len() == 1 {
            "parameter"
        } else {
            "parameters"
        };
        let name = spec.name.clone();
        let flip = spec.name.clone();
        let this = cx.weak_entity();
        let row_name = format!("settings.tool_row:{}", spec.name);
        let switch_name = format!("settings.tool:{}", spec.name);
        let (focus, ringed) = css::stop(("tool-focus", i), window, cx);
        let ring = cx.theme().accent;
        let summary = div()
            .id(("tool", i))
            .relative()
            .track_focus(&focus)
            .when(ringed, |d| d.child(ui::focus_ring(ring, 10.0, 0.0)))
            .debug_selector(move || row_name.clone())
            .flex()
            .items_center()
            .gap(u(9.0))
            .px(u(12.0))
            .py(u(9.0))
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .on_click(cx.listener(move |d, _, _, cx| d.flip_tool_card(&flip, cx)))
            .child(Icon::Chevron.size(13.0).color(text_2).rotate(if open {
                FRAC_PI_2
            } else {
                0.0
            }))
            .child(
                div()
                    .mono(cx)
                    .text_size(u(13.0))
                    .line_height(u(19.5))
                    .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                    .when(!on, |d| d.text_color(text_2))
                    .child(spec.name.clone()),
            )
            .child(
                div().flex_1().min_w(px(0.0)).flex().justify_end().child(
                    css::text(
                        11.5,
                        format!("{} {noun} · {} tokens", params.len(), spec.tokens),
                    )
                    .text_color(text_2)
                    .whitespace_nowrap(),
                ),
            )
            .child(
                css::named(
                    switch_name,
                    Switch::new(("tool-on", i), on, spec.name.clone()).on_change(
                        move |v, _, cx| {
                            let _ = this.update(cx, |d, cx| d.toggle_tool(&name, v, cx));
                        },
                    ),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        let card = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w_full()
            .border(u(1.0))
            .border_color(hair)
            .rounded(u(10.0))
            .overflow_hidden()
            .child(summary);
        if !open {
            return card.into_any_element();
        }
        let desc = |s: String| {
            div()
                .text_size(u(12.0))
                .line_height(u(18.0))
                .text_color(text_2)
                .child(s)
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(u(9.0))
            .px(u(12.0))
            .pt(u(11.0))
            .pb(u(12.0))
            .border_t(u(1.0))
            .border_color(hair)
            .bg(fill);
        if !others.is_empty() {
            body = body.child(desc(format!(
                "Switches together with {}.",
                others.join(", ")
            )));
        }
        body = body.child(desc(spec.description.clone()));
        if !params.is_empty() {
            // As a table does, the columns share the width by their widest cell.
            let mono = cx.theme().mono();
            let width = |family: &SharedString, weight, size: f32, text: String| {
                let mut font = gpui::font(family.clone());
                font.weight = weight;
                let run = TextRun {
                    len: text.len(),
                    font,
                    color: gpui::black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(text.into(), px(size), &[run], None);
                f32::from(line.width)
            };
            let sans = SharedString::from(theme::SANS);
            let medium = SharedString::from(theme::SANS_MEDIUM);
            let widest = |head: &str, cells: &mut dyn Iterator<Item = f32>| {
                let tracked = head.len() as f32 * 11.0 * 0.02;
                let head = width(&medium, FontWeight::NORMAL, 11.0, head.into()) + tracked;
                cells.fold(head, f32::max) + 8.0
            };
            let name_w = widest(
                "PARAMETER",
                &mut params.iter().map(|p| {
                    let star = if p.required { "*" } else { "" };
                    let name = format!("{}{star}", p.name);
                    width(&mono, FontWeight::MEDIUM, 12.0, name)
                }),
            );
            let kind_w = widest(
                "TYPE",
                &mut params.iter().map(|p| {
                    let min = p
                        .minimum
                        .map_or_else(String::new, |m| format!(" · min {m}"));
                    width(&mono, FontWeight::NORMAL, 12.0, format!("{}{min}", p.kind))
                }),
            );
            let desc_w = widest(
                "DESCRIPTION",
                &mut params
                    .iter()
                    .map(|p| width(&sans, FontWeight::NORMAL, 12.0, p.description.clone())),
            );
            // Padding goes inside, or it would count on top of a column's share.
            let column = move |share: f32, content: gpui::Div| {
                let mut cell = div().flex_basis(px(0.0)).min_w(px(0.0));
                cell.style().flex_grow = Some(share);
                cell.child(content.pr(u(8.0)))
            };
            let head = |s: &'static str| {
                div()
                    .text_size(u(11.0))
                    .line_height(u(16.5))
                    .medium()
                    .text_color(text_2)
                    .child(ui::tracked(s, 11.0, 0.02, cx))
            };
            let mut table = div().flex().flex_col().child(
                div()
                    .flex()
                    .pb(u(5.0))
                    .child(column(name_w, head("PARAMETER")))
                    .child(column(kind_w, head("TYPE")))
                    .child(column(desc_w, head("DESCRIPTION"))),
            );
            for p in params {
                let mut name = p.name.clone();
                if p.required {
                    name.push('*');
                }
                let mut kind = p.kind.clone();
                if let Some(min) = p.minimum {
                    kind.push_str(&format!(" · min {min}"));
                }
                table = table.child(
                    div()
                        .flex()
                        .items_start()
                        .py(u(5.0))
                        .border_t(u(1.0))
                        .border_color(hair)
                        .text_size(u(12.0))
                        .line_height(u(17.4))
                        .child(column(
                            name_w,
                            div().mono(cx).font_weight(FontWeight::MEDIUM).child(name),
                        ))
                        .child(column(
                            kind_w,
                            div().mono(cx).text_color(text_2).child(kind),
                        ))
                        .child(column(
                            desc_w,
                            div().text_color(text_2).child(p.description.clone()),
                        )),
                );
            }
            body = body.child(table);
        }
        card.child(body).into_any_element()
    }
}
