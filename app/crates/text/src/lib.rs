//! Model output: markdown, code, math, tables, streaming, selection and copy.
//! Call [`init`] once after `theme::init`. Put the transcript in [`area`], keep
//! a [`ProseState`] per reply, give it the source with [`ProseState::set_text`]
//! and render it with [`Prose`]. [`copy_selection`] handles the copy key and
//! [`prepare`] lays a reply out off the main thread.

mod area;
mod ascii_breaks;
mod block;
mod breaks;
mod display;
mod doc;
mod flow;
mod math;
mod paint_math;
mod select;
mod selection;
mod stream;
mod style;
mod view;

pub use area::{Area, CopySelection, SelectAll, area, drag_step};
pub use block::{Params, Variant};
pub use display::Action;
pub use doc::{DocLayout, Placed, VisualLine};
pub use select::write_rich;
pub use selection::{
    Place, Row, Selected, TextId, clear_selection, paint_line, remove_row, select_all, selection,
    selection_anchor, set_document, set_row,
};
pub use view::{Prose, ProseState};

use gpui::{App, TextSystem};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

/// Parses, highlights and shapes a whole reply on any thread, for
/// [`ProseState::set_layout`]. Unchanged blocks are kept from `previous`, the
/// layout of an earlier state of the same source.
pub fn prepare(
    system: &Arc<TextSystem>,
    source: &str,
    files: bool,
    params: Params,
    previous: Option<&DocLayout>,
) -> DocLayout {
    let blocks = text_md::parse(source, text_md::Options { files });
    DocLayout::new(system, blocks, params, previous)
}

/// [`prepare`] for text shown with [`ProseState::set_plain`].
pub fn prepare_plain(
    system: &Arc<TextSystem>,
    source: &str,
    files: bool,
    params: Params,
) -> DocLayout {
    let blocks = text_md::plain(source, text_md::Options { files });
    DocLayout::new(system, blocks, params, None)
}

/// Copies the selection as plain text and as HTML. False when nothing is
/// selected, or when the keyboard is in something beside the area, such as a
/// text box with its own copy, so the caller can let the key through.
pub fn copy_selection(window: &mut gpui::Window, cx: &mut App) -> bool {
    if selection::focus_elsewhere(window, cx) {
        return false;
    }
    let Some((plain, html)) = selection(window, cx) else {
        return false;
    };
    write_rich(&plain, &html, cx);
    true
}

/// How long a grammar stays after the last code block using it has gone. Long enough
/// that going back to a session does not draw its code plain first.
const KEEP_GRAMMAR: Duration = Duration::from_secs(15 * 60);

struct Ready;

impl gpui::Global for Ready {}

/// Registers the slanted and math faces, and frees grammars out of use. Once for
/// the app: a later call, as from a reopened window, does nothing.
pub fn init(cx: &mut App) -> anyhow::Result<()> {
    if cx.has_global::<Ready>() {
        return Ok(());
    }
    cx.set_global(Ready);
    cx.bind_keys([
        gpui::KeyBinding::new("cmd-a", SelectAll, Some(area::CONTEXT)),
        gpui::KeyBinding::new("cmd-c", CopySelection, Some(area::CONTEXT)),
    ]);
    let clock = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            loop {
                clock.timer(KEEP_GRAMMAR / 2).await;
                text_highlight::trim(KEEP_GRAMMAR);
            }
        })
        .detach();
    let mut fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/Poppins-400-oblique.ttf")),
        Cow::Borrowed(include_bytes!("../assets/Poppins-500-oblique.ttf")),
    ];
    for name in [
        "AMS-Regular",
        "Caligraphic-Bold",
        "Caligraphic-Regular",
        "Fraktur-Bold",
        "Fraktur-Regular",
        "Main-Bold",
        "Main-BoldItalic",
        "Main-Italic",
        "Main-Regular",
        "Math-BoldItalic",
        "Math-Italic",
        "SansSerif-Bold",
        "SansSerif-Italic",
        "SansSerif-Regular",
        "Script-Regular",
        "Size1-Regular",
        "Size2-Regular",
        "Size3-Regular",
        "Size4-Regular",
        "Typewriter-Regular",
    ] {
        if let Some(bytes) = ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf")) {
            fonts.push(bytes);
        }
    }
    cx.text_system().add_fonts(fonts)
}
