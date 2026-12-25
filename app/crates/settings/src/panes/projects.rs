//! The project folders. They are written as they are changed, so nothing here
//! is part of the draft.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use state::format;
use theme::{ActiveTheme, u};
use ui::{Button, EmptyState, Icon, IconButton, Tooltip};

use super::SettingsDialog;
use crate::{css, leave};

impl SettingsDialog {
    fn remove_project(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.store.app.read(cx);
        let name = app
            .projects
            .iter()
            .find(|p| p.path == path)
            .map_or_else(|| path.clone(), |p| p.name.clone());
        let count = app.sessions_of(&path).len();
        let lost = match count {
            0 => String::new(),
            1 => "Its 1 conversation is deleted. ".to_owned(),
            n => format!("Its {n} conversations are deleted. "),
        };
        leave::ask(
            format!("Remove {name}?"),
            format!(
                "{lost}The folder and the files in it are left alone, and its allowlist rules are \
                 kept for when you add it back."
            ),
            if count > 0 {
                "Remove and delete"
            } else {
                "Remove"
            },
            window,
            cx,
            move |d, _, cx| d.store.remove_project(path, cx),
        );
    }

    pub(super) fn project_cards(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let projects = self.store.app.read(cx).projects.clone();
        let muted = cx.theme().muted;
        let mut card = css::field_card(cx).child(css::head_row(
            css::head("Projects"),
            Button::new("add-project")
                .small()
                .label("Add project")
                .on_click(cx.listener(|d, _, _, cx| d.store.pick_and_add_project(cx))),
        ));
        if projects.is_empty() {
            card = card.child(
                EmptyState::new(
                    Icon::FolderOpen,
                    "No projects yet",
                    "Add one to start a conversation in it.",
                )
                .compact(),
            );
        }
        for (i, project) in projects.into_iter().enumerate() {
            let path = project.path.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.75))
                    .child(Icon::FolderOpen.size(15.0).color(muted))
                    .child(
                        div()
                            .id(("project-path", i))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(css::text(13.0, format::short_path(&project.path)).truncate())
                            .tooltip(Tooltip::text(project.path.clone())),
                    )
                    .child(
                        IconButton::new(
                            ("remove-project", i),
                            Icon::X,
                            format!("Remove {}", project.name),
                        )
                        .on_click(cx.listener(move |d, _, window, cx| {
                            d.remove_project(path.clone(), window, cx);
                        })),
                    ),
            );
        }
        vec![card.into_any_element()]
    }
}
