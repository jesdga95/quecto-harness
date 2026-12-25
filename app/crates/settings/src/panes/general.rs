//! Agents, the listening address, commands and context.

use client::Config;
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div};
use state::drafts::{self, Range};
use theme::{ActiveTheme, u};
use ui::{Button, Switch, TextField};

use super::{SettingsDialog, View};
use crate::css;
use crate::fields::{Line, Typed};

#[derive(Clone, Copy)]
enum Field {
    Listen,
    Shell,
    Timeout,
    After,
    Limit,
    MaxCalls,
    CompactAt,
}

impl Field {
    fn saved(self, c: &Config) -> String {
        match self {
            Field::Listen => c.listen.clone(),
            Field::Shell => c.shell.clone(),
            Field::Timeout => c.command_timeout_s.to_string(),
            Field::After => c.background_after_s.to_string(),
            Field::Limit => c.output_limit_bytes.to_string(),
            Field::MaxCalls => c.max_tool_calls.to_string(),
            Field::CompactAt => c.compact_at.to_string(),
        }
    }

    /// Writes what was typed into the draft, if it passes.
    fn commit(self, text: &str, c: &mut Config) {
        let whole = |range: Range, to: &mut i64| {
            if let Some(n) = drafts::clamped(text, range) {
                *to = n;
            }
        };
        match self {
            Field::Listen => c.listen = text.trim().to_owned(),
            Field::Shell => c.shell = text.trim().to_owned(),
            Field::Timeout => whole(drafts::COMMAND_TIMEOUT, &mut c.command_timeout_s),
            Field::After => whole(drafts::BACKGROUND_AFTER, &mut c.background_after_s),
            Field::Limit => whole(drafts::OUTPUT_LIMIT, &mut c.output_limit_bytes),
            Field::MaxCalls => whole(drafts::MAX_TOOL_CALLS, &mut c.max_tool_calls),
            Field::CompactAt => {
                if let Some(v) = drafts::compact_at(number_prefix(text)) {
                    c.compact_at = v;
                }
            }
        }
    }
}

/// The number the text starts with, so that "0.5 of it" reads as 0.5.
fn number_prefix(text: &str) -> &str {
    let text = text.trim();
    (1..=text.len())
        .rev()
        .filter_map(|end| text.get(..end))
        .find(|head| head.parse::<f64>().is_ok())
        .unwrap_or_default()
}

pub(super) struct Fields {
    listen: Line,
    shell: Line,
    timeout: Line,
    after: Line,
    limit: Line,
    max_calls: Line,
    compact_at: Line,
}

impl Fields {
    pub(super) fn new(
        config: &Config,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Fields {
        let mut make = |field: Field| {
            Line::new(
                "",
                &field.saved(config),
                window,
                cx,
                move |this: &mut SettingsDialog, what, text, window, cx| {
                    match what {
                        Typed::Change => field.commit(&text, &mut this.draft.config),
                        // Leaving a field shows what the draft took from it.
                        Typed::Blur => {
                            let kept = field.saved(&this.draft.config);
                            if let Some(View::General(f)) = &this.view {
                                f.line(field).set(&kept, window, cx);
                            }
                        }
                        Typed::Enter => {}
                    }
                    cx.notify();
                },
            )
        };
        Fields {
            listen: make(Field::Listen),
            shell: make(Field::Shell),
            timeout: make(Field::Timeout),
            after: make(Field::After),
            limit: make(Field::Limit),
            max_calls: make(Field::MaxCalls),
            compact_at: make(Field::CompactAt),
        }
    }

    fn line(&self, field: Field) -> &Line {
        match field {
            Field::Listen => &self.listen,
            Field::Shell => &self.shell,
            Field::Timeout => &self.timeout,
            Field::After => &self.after,
            Field::Limit => &self.limit,
            Field::MaxCalls => &self.max_calls,
            Field::CompactAt => &self.compact_at,
        }
    }
}

impl SettingsDialog {
    pub(super) fn general_cards(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(View::General(f)) = &self.view else {
            return Vec::new();
        };
        let app = self.store.app.read(cx);
        let answering = app
            .agents
            .iter()
            .find(|a| a.id == self.draft.config.agent)
            .map_or_else(
                || "No agent yet.".to_owned(),
                |a| format!("{} is answering.", a.name),
            );
        let field = |label: &'static str, name: &'static str, line: &Line, hint: Option<&str>| {
            css::labeled(
                label,
                css::named(name, TextField::new(&line.state)),
                hint.map(|h| SharedString::from(h.to_owned())),
                cx,
            )
        };
        let agents = css::field_card(cx).child(css::head_row(
            css::titled(css::head("Agents"), css::muted(12.0, answering, cx)),
            Button::new("manage-agents")
                .small()
                .label("Manage agents")
                .on_click(cx.listener(|d, _, w, cx| d.manage(false, w, cx))),
        ));
        let connection = css::field_card(cx)
            .child(css::head("Connection"))
            .child(css::grid(
                2,
                vec![
                    field(
                        "Listen address",
                        "settings.listen",
                        &f.listen,
                        Some("Changes take effect on restart."),
                    ),
                    field("Shell", "settings.field:shell", &f.shell, None),
                ],
            ));
        let commands = css::field_card(cx)
            .child(css::head("Commands"))
            .child(css::grid(
                2,
                vec![
                    field(
                        "Command timeout",
                        "settings.timeout",
                        &f.timeout,
                        Some("Seconds, 1 to 3600"),
                    ),
                    field(
                        "Background after",
                        "settings.background",
                        &f.after,
                        Some(
                            "Seconds a command is waited on before it moves to the background, \
                             0 for never",
                        ),
                    ),
                    field(
                        "Output limit",
                        "settings.output",
                        &f.limit,
                        Some("Bytes a tool result may be, 1024 to 4194304"),
                    ),
                ],
            ));
        let this = cx.weak_entity();
        let subagents = css::field_card(cx).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(u(21.0))
                .child(css::titled(
                    css::text(13.0, "Wait for subagents"),
                    css::text(
                        12.0,
                        "A subagent call starts in the background unless it says otherwise, and \
                         the result arrives as a message. On makes a call wait for the result.",
                    )
                    .text_color(cx.theme().muted),
                ))
                .child(
                    Switch::new(
                        "subagent-wait",
                        self.draft.config.subagent_wait,
                        "Wait for subagents",
                    )
                    .on_change(move |v, _, cx| {
                        let _ = this.update(cx, |d, cx| {
                            d.draft.config.subagent_wait = v;
                            cx.notify();
                        });
                    }),
                ),
        );
        let context = css::field_card(cx)
            .child(css::head("Context"))
            .child(css::grid(
                2,
                vec![
                    field(
                        "Compact at",
                        "settings.compact",
                        &f.compact_at,
                        Some("Fraction of the context window, 0.05 to 0.95"),
                    ),
                    field(
                        "Max tool calls",
                        "settings.max_calls",
                        &f.max_calls,
                        Some("Tool calls one turn may make. 0 is no limit."),
                    ),
                ],
            ));
        [agents, connection, commands, subagents, context]
            .into_iter()
            .map(IntoElement::into_any_element)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::number_prefix;

    #[test]
    fn a_number_is_read_up_to_where_it_ends() {
        for (typed, read) in [
            (" 0.5 ", "0.5"),
            ("0.5abc", "0.5"),
            (".7,", ".7"),
            ("1e-1x", "1e-1"),
            ("a0.5", ""),
            ("", ""),
        ] {
            assert_eq!(number_prefix(typed), read, "{typed}");
        }
    }
}
