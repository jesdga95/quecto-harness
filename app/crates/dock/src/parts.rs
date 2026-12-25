//! What the sections share: the waiting line, file icons, links, and saving or
//! copying what is on screen.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, Window};
use state::{Store, files::Glyph, notices::ToastKind};
use theme::{ActiveTheme as _, u};
use ui::Icon;
pub(crate) use ui::{path_row, section, text};

/// Opens what a link or a file name in a rendered text points at. Only web
/// and mail addresses leave the app; any other address does nothing.
pub(crate) fn follow(store: Store) -> impl Fn(&text::Action, &mut Window, &mut App) + 'static {
    move |action, _, cx| match action {
        text::Action::Link(url) => {
            let lower = url.to_ascii_lowercase();
            if ["http:", "https:", "mailto:"]
                .iter()
                .any(|s| lower.starts_with(s))
            {
                cx.open_url(url);
            }
        }
        text::Action::File { path, line } => store.open_link(path, *line as i64, cx),
    }
}

/// What a box says while it has nothing to draw.
pub(crate) fn wait(message: impl Into<SharedString>, cx: &App) -> Div {
    text(13.0)
        .p(u(20.0))
        .text_color(cx.theme().muted)
        .child(message.into())
}

/// A line over the content, such as why a file was not sent.
pub(crate) fn note(message: impl Into<SharedString>, cx: &App) -> Div {
    text(12.5)
        .flex_shrink_0()
        .px(u(16.0))
        .py(u(10.0))
        .text_color(cx.theme().muted)
        .child(message.into())
}

/// The icon a file is known by wherever it is named.
pub(crate) fn file_icon(path: &str) -> Icon {
    match state::files::glyph_of(path) {
        Glyph::Image => Icon::FileImage,
        Glyph::Code => Icon::FileCode,
        Glyph::Text => Icon::FileText,
        Glyph::File => Icon::File,
    }
}

/// Asks where to put a copy of these bytes and writes them there.
pub(crate) fn save(store: &Store, name: &str, bytes: Vec<u8>, cx: &mut App) {
    let folder = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Downloads"))
        .unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(name));
    let store = store.clone();
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = chosen.await else {
            return;
        };
        let wrote = cx
            .background_spawn(async move { std::fs::write(&path, bytes) })
            .await;
        if let Err(e) = wrote {
            cx.update(|cx| {
                let message = format!("The file could not be saved: {e}");
                store.toast(&message, ToastKind::Error, false, cx);
            });
        }
    })
    .detach();
}
