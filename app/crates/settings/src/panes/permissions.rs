//! The permission mode and the commands allowed in the open project.

use client::protocol::PermMode;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use theme::{ActiveTheme, FontExt, u};
use ui::{Choose, EmptyState, Icon, IconButton, OptionPicker};

use super::SettingsDialog;
use crate::{css, leave};

fn modes() -> [(PermMode, &'static str, &'static str); 3] {
    [
        (
            PermMode::Ask,
            "Ask",
            "Every tool call is shown before it runs.",
        ),
        (
            PermMode::Allowlist,
            "Allowlist",
            "Writes and allowlisted commands run on their own; the rest ask.",
        ),
        (
            PermMode::Full,
            "Full auto",
            "Anything runs, anywhere, unreviewed.",
        ),
    ]
}

impl SettingsDialog {
    pub(super) fn permission_cards(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let selected = modes()
            .iter()
            .position(|m| m.0 == self.draft.config.permissions)
            .unwrap_or(0);
        let options = modes().iter().map(|m| Choose::new(m.1).hint(m.2)).collect();
        let this = cx.weak_entity();
        let picker = OptionPicker::new("permission-mode", "Permission mode", options, selected)
            .on_pick(move |i, window, cx| {
                let Some(mode) = modes().get(i).map(|m| m.0.clone()) else {
                    return;
                };
                let _ = this.update(cx, |d, cx| {
                    // The warning is asked as full is picked, before the draft
                    // takes it.
                    if mode == PermMode::Full {
                        leave::ask_full_auto(
                            state::notices::FULL_AUTO_EVERYWHERE,
                            window,
                            cx,
                            move |d: &mut Self, _, cx| {
                                d.draft.config.permissions = mode;
                                cx.notify();
                            },
                        );
                    } else {
                        d.draft.config.permissions = mode;
                        cx.notify();
                    }
                });
            });
        let policy = css::field_card(cx)
            .child(css::head("Policy"))
            .child(css::labeled("Permission mode", picker, None, cx));

        let t = cx.theme();
        let (fill, ink) = (t.surface_2, t.text_2);
        let allowed = self.store.app.read(cx).allowlist.clone();
        let mut list = div()
            .flex()
            .flex_col()
            .gap(u(7.0))
            .child(css::head("Allowlist for this project"));
        if allowed.is_empty() {
            list = list.child(
                EmptyState::new(
                    Icon::ShieldCheck,
                    "Nothing allowed yet",
                    "A prefix added from a permission card lands here.",
                )
                .compact(),
            );
        }
        for (i, prefix) in allowed.into_iter().enumerate() {
            let gone = prefix.clone();
            let label = format!("Remove {prefix}");
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(7.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(u(13.0))
                            .py(u(5.25))
                            .rounded(u(12.0))
                            .bg(fill)
                            .text_color(ink)
                            .mono(cx)
                            .text_size(u(12.0))
                            .line_height(u(18.6))
                            .child(prefix),
                    )
                    .child(IconButton::new(("allowed", i), Icon::X, label).on_click(
                        cx.listener(move |d, _, _, cx| d.store.remove_allowed(gone.clone(), cx)),
                    )),
            );
        }
        vec![
            policy.into_any_element(),
            css::field_card(cx).child(list).into_any_element(),
        ]
    }
}
