//! The colour scheme button and its menu.

use gpui::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    Window, div, prelude::FluentBuilder,
};
use state::Store;
use state::prefs::ThemePref;
use theme::ActiveTheme;
use ui::{Align, Icon, IconButton, MenuRow, Placement, Popover};

const CHOICES: [(ThemePref, &str, &str, Icon); 3] = [
    (
        ThemePref::System,
        "System",
        "Follow the operating system.",
        Icon::Monitor,
    ),
    (
        ThemePref::Light,
        "Light",
        "The light palette, whatever the operating system is set to.",
        Icon::Sun,
    ),
    (
        ThemePref::Dark,
        "Dark",
        "The ink palette, whatever the operating system is set to.",
        Icon::Moon,
    ),
];

#[derive(IntoElement)]
pub(crate) struct ThemeButton;

impl RenderOnce for ThemeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(ElementId::from("theme-open"), cx, |_, _| false);
        let is_open = *open.read(cx);
        let pref = cx.global::<Store>().prefs.read(cx).theme;
        let (_, label, _, icon) = CHOICES
            .into_iter()
            .find(|c| c.0 == pref)
            .unwrap_or(CHOICES[0]);
        let toggle = open.clone();
        let button = IconButton::new(
            "theme",
            icon,
            SharedString::from(format!("Colour scheme: {label}")),
        )
        .no_tooltip()
        // An explicit choice takes the accent.
        .when(pref != ThemePref::System, |b| b.color(cx.theme().accent))
        .on_click(move |_, _, cx| {
            toggle.update(cx, |v, cx| {
                *v = !*v;
                cx.notify();
            })
        });
        let close = open.clone();
        let rows = CHOICES.into_iter().map(|(value, label, hint, _)| {
            let open = open.clone();
            MenuRow::new(label, label)
                .hint(hint)
                .accent(value == pref)
                .on_click(move |_, _, cx| {
                    open.update(cx, |v, cx| {
                        *v = false;
                        cx.notify();
                    });
                    let store = cx.global::<Store>().clone();
                    store.set_theme(value, cx);
                })
        });
        Popover::new(
            "theme-menu",
            div().debug_selector(|| "header.theme".into()).child(button),
        )
        .open(is_open)
        .placement(Placement::Up)
        .align(Align::Right)
        .width(250.0)
        .on_close(move |_, cx| {
            close.update(cx, |v, cx| {
                *v = false;
                cx.notify();
            })
        })
        .children(rows)
    }
}
