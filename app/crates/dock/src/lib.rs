//! The panel beside the conversation: the view of the section it is on. A
//! section's view lives while the section shows and the panel is open.

mod attachments;
mod crumbs;
mod files;
mod parts;
mod picture;
mod plan;

use std::rc::Rc;

use gpui::{
    AnyView, App, AppContext as _, Context, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, div, px,
};
use state::{Store, dock::Section};

pub use attachments::AttachmentsPane;
pub use files::FilesPane;
pub use plan::PlanPane;

/// Builds a section's view, filling the box it is given.
pub type Mount = Rc<dyn Fn(&mut Window, &mut App) -> AnyView>;

/// The sections drawn elsewhere.
#[derive(Clone, Default)]
pub struct Panels {
    pub context: Option<Mount>,
    pub agents: Option<Mount>,
    pub processes: Option<Mount>,
}

enum Shown {
    Files(gpui::Entity<FilesPane>),
    Attachments(gpui::Entity<AttachmentsPane>),
    Plan(gpui::Entity<PlanPane>),
    Other(AnyView),
}

pub struct Dock {
    store: Store,
    panels: Panels,
    shown: Option<(Section, Shown)>,
    focus: FocusHandle,
    _watch: Subscription,
}

impl Dock {
    pub fn new(panels: Panels, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.global::<Store>().clone();
        let watch = cx.observe_in(&store.dock, window, |this, dock, window, cx| {
            // A closed panel is torn down, and whatever it held gives up the keys.
            if !dock.read(cx).panel
                && this.shown.take().is_some()
                && this.focus.contains_focused(window, cx)
            {
                window.blur(cx);
            }
            cx.notify();
        });
        Self {
            store,
            panels,
            shown: None,
            focus: cx.focus_handle(),
            _watch: watch,
        }
    }

    /// The files section, while it shows.
    pub fn files(&self) -> Option<&gpui::Entity<FilesPane>> {
        match &self.shown {
            Some((_, Shown::Files(view))) => Some(view),
            _ => None,
        }
    }

    /// The attachments section, while it shows.
    pub fn attachments(&self) -> Option<&gpui::Entity<AttachmentsPane>> {
        match &self.shown {
            Some((_, Shown::Attachments(view))) => Some(view),
            _ => None,
        }
    }

    /// How far the section on show has scrolled.
    pub fn scroll_offset(&self, cx: &App) -> f32 {
        match &self.shown {
            Some((_, Shown::Files(view))) => view.read(cx).scroll_offset(),
            Some((_, Shown::Attachments(view))) => view.read(cx).scroll_offset(),
            Some((_, Shown::Plan(view))) => view.read(cx).scroll_offset(),
            _ => 0.0,
        }
    }

    fn build(
        &self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Shown> {
        let store = self.store.clone();
        let mount = |mount: &Option<Mount>, window: &mut Window, cx: &mut App| {
            mount.as_ref().map(|m| Shown::Other(m(window, cx)))
        };
        match section {
            Section::Files => Some(Shown::Files(cx.new(|cx| FilesPane::new(store, window, cx)))),
            Section::Attachments => Some(Shown::Attachments(
                cx.new(|cx| AttachmentsPane::new(store, window, cx)),
            )),
            Section::Plan => Some(Shown::Plan(cx.new(|cx| PlanPane::new(store, cx)))),
            Section::Git => Some(Shown::Other(
                cx.new(|cx| git::GitView::new(window, cx)).into(),
            )),
            Section::Context => mount(&self.panels.context, window, cx),
            Section::Agents => mount(&self.panels.agents, window, cx),
            Section::Processes => mount(&self.panels.processes, window, cx),
        }
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = self.store.dock.read(cx).section;
        if self.shown.as_ref().is_none_or(|(s, _)| *s != section) {
            self.shown = self.build(section, window, cx).map(|view| (section, view));
        }
        div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.0))
            .children(self.shown.as_ref().map(|(_, shown)| match shown {
                Shown::Files(view) => AnyView::from(view.clone()),
                Shown::Attachments(view) => AnyView::from(view.clone()),
                Shown::Plan(view) => AnyView::from(view.clone()),
                Shown::Other(view) => view.clone(),
            }))
    }
}
