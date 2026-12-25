//! The controls and overlays every screen is made of. Sizes are CSS pixels
//! and follow the window's zoom.

mod assets;
mod badge;
mod base;
mod button;
mod confirm;
mod copy;
mod dialog;
mod empty_state;
mod floating;
mod icon;
pub mod input;
mod layout;
pub mod logo;
mod marks;
mod menu;
pub mod overlay;
mod picker;
mod popover;
mod scroll;
mod slider;
mod spell;
mod switch;
mod time_field;
mod toast;
mod tooltip;
pub mod transition;

use gpui::{App, IntoElement, KeyBinding, ParentElement, Styled, Window, div};
use theme::{ActiveTheme, Theme};

pub use assets::Assets;
pub use badge::{CodeBadge, Label, Pill, Tone, key_cap};
pub use base::{
    FocusNext, FocusPrevious, NewSession, SearchSessions, ShowRoutines, WindowDrag,
    composer_surface, focus_outline, focus_ring, focus_visible, tracked,
};
pub use button::{Button, Force, IconButton, IconStyle, Variant};
pub use confirm::{Choice, ConfirmRequest, answer, confirm};
pub use copy::CopyButton;
pub use dialog::{Dialog, Modal, RailGroup, RailRow, SplitDialog, card};
pub use empty_state::EmptyState;
pub use floating::layer;
pub use icon::{Icon, IconElement};
pub use input::{FieldStyle, Pasted, TextField, TextState, box_placeholder};
pub use layout::{path_row, section, text};
pub use logo::Logo;
pub use marks::{Mark, MarkKind, Spinner, TodoMark, todo_box};
pub use menu::{
    ContextMenuExt, MenuItem, MenuRow, RowMenu, close_context_menu, open_context_menu, raised,
};
pub use picker::{Choose, OptionPicker, Picker};
pub use popover::{Align, Placement, Popover, separator, surface};
pub use scroll::{Scroll, scrollbar};
pub use slider::{SamplingSlider, Slider};
pub use spell::MacSpellChecker;
pub use switch::Switch;
pub use time_field::{TimeField, read_time};
pub use toast::{Toast, ToastCard, ToastKind, dismiss_connection_toasts, dismiss_toast, toast};
pub use tooltip::Tooltip;

/// The colours the input engine paints with, taken from the theme.
fn project(cx: &mut App) {
    let t = cx.theme();
    let (ink, muted, surface, border, accent, btn_text) =
        (t.text, t.muted, t.surface, t.border, t.accent, t.btn_text);
    let selection = if t.is_dark() {
        theme::hex(0x3f638b)
    } else {
        theme::hex(0xb4d7fe)
    };
    let dark = t.is_dark();
    let base = gpui_base::Theme::global_mut(cx);
    base.appearance = if dark {
        gpui_base::ThemeAppearance::Dark
    } else {
        gpui_base::ThemeAppearance::Light
    };
    let colors = &mut base.tokens.colors;
    colors.foreground = ink;
    colors.muted_foreground = muted;
    colors.background = gpui::transparent_black();
    colors.surface = surface;
    colors.surface_foreground = ink;
    colors.primary = accent;
    colors.primary_foreground = btn_text;
    colors.border = border;
    colors.ring = accent;
    colors.selection = selection;
}

/// Moves focus along the Tab order. Deferred, since the window that sent the
/// action cannot be updated until it has been dispatched.
fn step_focus(back: bool, cx: &mut App) {
    let Some(window) = cx.active_window() else {
        return;
    };
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            if back {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
        });
    });
}

/// Sets up the input engine, the overlay stack and the Tab keys. Call after
/// `theme::init`.
pub fn init(cx: &mut App) {
    gpui_base::init(cx);
    overlay::init(cx);
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
        KeyBinding::new("cmd-n", NewSession, None),
        KeyBinding::new("cmd-r", ShowRoutines, None),
        KeyBinding::new("cmd-k", SearchSessions, None),
    ]);
    cx.on_action(|_: &FocusNext, cx| step_focus(false, cx));
    cx.on_action(|_: &FocusPrevious, cx| step_focus(true, cx));
    project(cx);
    cx.observe_global::<Theme>(project).detach();
}

/// The open context menu, question and toasts. A root view adds this as its
/// last child.
pub fn overlays(_: &mut Window, cx: &mut App) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .child(menu::context_menu_host(cx))
        .child(confirm::ConfirmHost)
        .child(toast::ToastHost)
}
