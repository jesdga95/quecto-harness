//! The cards a turn waits on: a permission, a question and a plan. The first
//! two are docked over the composer by [`CardDock`]; a plan sits in the
//! transcript.

mod dock;
mod permission;
mod plan;
mod question;

pub use dock::{CardDock, CardKey};
pub use permission::PermissionCard;
pub use plan::PlanCard;
pub use question::QuestionCard;

use std::time::{Duration, Instant};

use gpui::{App, Div, InteractiveElement, ParentElement, Styled, div};
use theme::{ActiveTheme as _, u};

/// A card that has just taken another's place, which takes no answer by key or
/// by mouse until it has been there long enough to be seen.
#[derive(Default)]
struct Arrival(Option<Instant>);

impl Arrival {
    const SEEN: Duration = Duration::from_millis(500);

    fn mark(&mut self, cx: &App) {
        self.0 = Some(cx.background_executor().now());
    }

    fn recent(&self, cx: &App) -> bool {
        self.0.is_some_and(|at| {
            cx.background_executor().now().saturating_duration_since(at) < Self::SEEN
        })
    }
}

/// The `.card` box.
fn card(cx: &gpui::App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .w_full()
        .flex_shrink_0()
        .overflow_hidden()
        .rounded(u(16.0))
        .border(u(1.0))
        .border_color(t.hair)
        .bg(t.surface)
}

/// Names a control for captures.
fn named(name: impl Into<String>, child: impl gpui::IntoElement) -> Div {
    let name = name.into();
    div()
        .flex()
        .flex_none()
        .debug_selector(move || name.clone())
        .child(child)
}
