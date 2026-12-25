//! The screens around the conversation: the sidebar, the session header, the
//! empty screen and first-run setup.

mod header;
mod hero;
mod onboarding;
mod sidebar;
mod theme_button;

pub use header::Header;
pub use hero::Hero;
pub use onboarding::{AgentForm, Onboarding};
pub use sidebar::{Sidebar, SidebarEvent};

use gpui::{Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div};

/// The sidebar's width in CSS pixels.
pub const SIDEBAR_WIDTH: f32 = 276.0;

/// A box that carries the name a capture finds an element by.
fn named(name: impl Into<SharedString>, child: impl IntoElement) -> Div {
    let name = name.into();
    div()
        .flex()
        .flex_shrink_0()
        .debug_selector(move || name.to_string())
        .child(child)
}
