//! Rows in a popover, and the context and row menus made of them.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, Global, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, RenderOnce, ScrollEvent, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, deferred, div, prelude::FluentBuilder, px,
};
use theme::{ActiveTheme, FontExt, u};

use crate::Icon;
use crate::base::{focus_for, focus_ring, focus_visible, ring_color};
use crate::button::{ClickHandler, Force};
use crate::floating::{Floated, Floating, at_pointer, layer};
use crate::popover::surface;
use crate::{Align, Placement, Popover, overlay};

#[derive(IntoElement)]
pub struct MenuRow {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    hint: Option<SharedString>,
    tile: bool,
    checked: bool,
    on: bool,
    danger: bool,
    disabled: bool,
    accent: bool,
    ink: Option<Hsla>,
    check_color: Option<Hsla>,
    selector: Option<SharedString>,
    meta: Option<AnyElement>,
    note: Option<SharedString>,
    size: f32,
    clip_hint: bool,
    force: Force,
    on_click: Option<ClickHandler>,
    handle: Option<gpui::FocusHandle>,
}

impl MenuRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            hint: None,
            tile: false,
            checked: false,
            on: false,
            danger: false,
            disabled: false,
            accent: false,
            ink: None,
            check_color: None,
            selector: None,
            meta: None,
            note: None,
            clip_hint: false,
            size: 13.0,
            force: Force::None,
            on_click: None,
            handle: None,
        }
    }

    /// A focus handle of the caller's, to move focus to the row.
    pub(crate) fn handle(mut self, handle: gpui::FocusHandle) -> Self {
        self.handle = Some(handle);
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The icon on a square that spans the label and its hint.
    pub fn tile(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self.tile = true;
        self
    }

    /// The sentence under the label.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Ticked at the right edge.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Filled, for the row the arrows are on.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The label in the accent, for the picked choice.
    pub fn accent(mut self, accent: bool) -> Self {
        self.accent = accent;
        self
    }

    /// The label's colour, over the accent and danger ones.
    pub fn ink(mut self, ink: Hsla) -> Self {
        self.ink = Some(ink);
        self
    }

    /// The tick's colour.
    pub fn check_color(mut self, color: Hsla) -> Self {
        self.check_color = Some(color);
        self
    }

    /// A name a test finds the row by.
    pub fn selector(mut self, name: impl Into<SharedString>) -> Self {
        self.selector = Some(name.into());
        self
    }

    /// Keeps the hint to one line, ending it in an ellipsis: for a path.
    pub fn clip_hint(mut self) -> Self {
        self.clip_hint = true;
        self
    }

    /// The label's size in CSS pixels, for a row set in another face.
    pub fn label_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// A muted word on the label's line, right after it.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Drawn at the right edge.
    pub fn meta(mut self, meta: impl IntoElement) -> Self {
        self.meta = Some(meta.into_any_element());
        self
    }

    pub fn force(mut self, force: Force) -> Self {
        self.force = force;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for MenuRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self
            .handle
            .clone()
            .unwrap_or_else(|| focus_for(&self.id, window, cx));
        let ringed =
            !self.disabled && (self.force == Force::Focus || focus_visible(&focus, window));
        let ring = ring_color(cx);
        let t = cx.theme();
        let ink = match (self.danger, self.accent) {
            (true, _) => t.crit,
            (false, true) => t.accent,
            (false, false) => t.text,
        };
        let tick = self.check_color.unwrap_or(t.accent);
        let ink = self.ink.unwrap_or(ink);
        let (muted, fill) = (t.muted, t.surface_2);
        let filled = self.on || self.force == Force::Hover;

        div()
            .when_some(self.selector, |d, name| {
                d.debug_selector(move || name.to_string())
            })
            .id(self.id)
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(if self.tile { 10.0 } else { 8.0 }))
            .w_full()
            .px(u(9.0))
            .py(u(7.0))
            .rounded(u(10.0))
            .text_color(ink)
            .text_size(u(self.size))
            .line_height(u(self.size * 1.5))
            .when(filled, |d| d.bg(fill))
            .when(self.on, |d| d.medium())
            .when(self.disabled, |d| {
                d.group_opacity(0.45).cursor_not_allowed()
            })
            .when(!self.disabled, |d| {
                d.track_focus(&focus)
                    .cursor_pointer()
                    .hover(move |s| s.bg(fill))
            })
            .when_some(self.icon, |d, icon| {
                if self.tile {
                    d.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(u(28.0))
                            .rounded(u(8.0))
                            .bg(fill)
                            .child(icon.size(15.0).color(muted)),
                    )
                } else {
                    d.child(icon.size(15.0).color(muted))
                }
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(match self.note {
                        None => div().truncate().child(self.label),
                        Some(note) => div()
                            .flex()
                            .items_baseline()
                            .child(div().min_w(px(0.0)).truncate().child(self.label))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .ml(u(4.0 + 3.5))
                                    .text_size(u(11.0))
                                    .line_height(u(16.5))
                                    .text_color(muted)
                                    .child(note),
                            ),
                    })
                    .when_some(self.hint, |d, hint| {
                        d.child(
                            div()
                                .sans()
                                .text_size(u(12.0))
                                .line_height(u(18.0))
                                .text_color(muted)
                                .when(self.clip_hint, |d| d.truncate())
                                .child(hint),
                        )
                    }),
            )
            .children(self.meta)
            .when(self.checked, |d| {
                d.child(Icon::Check.size(14.0).color(tick))
            })
            .when(ringed, |d| d.child(focus_ring(ring, 10.0, 0.0)))
            .when_some(self.on_click.filter(|_| !self.disabled), |d, f| {
                d.on_click(move |e, w, cx| f(e, w, cx))
            })
    }
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Toggle = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    icon: Icon,
    danger: bool,
    run: Run,
}

impl MenuItem {
    pub fn new(
        label: impl Into<SharedString>,
        icon: Icon,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon,
            danger: false,
            run: Rc::new(run),
        }
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

struct Open {
    at: Point<Pixels>,
    items: Vec<MenuItem>,
    handle: overlay::OverlayHandle,
}

/// The one context menu on screen.
#[derive(Default)]
struct ContextMenu(Option<Open>);

impl Global for ContextMenu {}

pub fn close_context_menu(cx: &mut App) {
    if cx.default_global::<ContextMenu>().0.take().is_some() {
        cx.refresh_windows();
    }
}

/// Opens the menu at the pointer. Call from a right mouse down with the items
/// that describe what is under it now; none leaves the click alone.
pub fn open_context_menu(
    at: Point<Pixels>,
    items: Vec<MenuItem>,
    window: &mut Window,
    cx: &mut App,
) {
    if items.is_empty() {
        return;
    }
    cx.stop_propagation();
    let handle = overlay::push(window, cx, |_, cx| close_context_menu(cx));
    cx.default_global::<ContextMenu>().0 = Some(Open { at, items, handle });
    window.refresh();
}

/// Draws the open context menu. Part of [`crate::overlays`].
pub(crate) fn context_menu_host(cx: &mut App) -> AnyElement {
    let Some(open) = cx.default_global::<ContextMenu>().0.as_ref() else {
        return div().into_any_element();
    };
    let (at, items, handle) = (open.at, open.items.clone(), open.handle.clone());
    // The menu closes when anything under it scrolls. Two fingers resting on a
    // trackpad, as for a right click, report a scroll that goes nowhere.
    let watch = canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|event: &ScrollEvent, phase, window, cx| {
                let moved = event.delta.pixel_delta(window.line_height()) != Point::default();
                if phase.capture() && moved {
                    close_context_menu(cx);
                }
            });
        },
    )
    .size_0();
    Floating::new(watch.into_any_element(), layer::POPOVER)
        .content(move |_, window, cx| {
            let view = window.viewport_size();
            let content = surface(cx)
                .id("context-menu")
                .role(gpui::Role::Menu)
                .occlude()
                .min_w(u(180.0))
                .children(items.into_iter().enumerate().map(|(i, item)| {
                    let run = item.run;
                    let row = MenuRow::new(("menu-item", i), item.label)
                        .icon(item.icon)
                        .on_click(move |_, window, cx| {
                            close_context_menu(cx);
                            run(window, cx);
                        });
                    if item.danger { row.danger() } else { row }
                }))
                .on_mouse_down_out(|_, _, cx| close_context_menu(cx))
                .into_any_element();
            Floated {
                content,
                width: None,
                place: Box::new(move |size, _| {
                    let origin = at_pointer(at, size, view);
                    handle.set_region(gpui::Bounds { origin, size });
                    origin
                }),
            }
        })
        .into_any_element()
}

/// Adds a right click that opens the context menu.
pub trait ContextMenuExt: InteractiveElement + Sized {
    fn context_items(
        self,
        items: impl Fn(&mut Window, &mut App) -> Vec<MenuItem> + 'static,
    ) -> Self {
        self.on_mouse_down(MouseButton::Right, move |e, window, cx| {
            let items = items(window, cx);
            open_context_menu(e.position, items, window, cx);
        })
    }
}

impl<T: InteractiveElement> ContextMenuExt for T {}

/// A row's "..." button with Rename and Delete under it.
#[derive(IntoElement)]
pub struct RowMenu {
    id: ElementId,
    delete_label: SharedString,
    on_rename: Option<Run>,
    on_delete: Run,
    on_toggle: Option<Toggle>,
}

impl RowMenu {
    pub fn new(
        id: impl Into<ElementId>,
        on_delete: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            delete_label: "Delete".into(),
            on_rename: None,
            on_delete: Rc::new(on_delete),
            on_toggle: None,
        }
    }

    pub fn on_rename(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_rename = Some(Rc::new(f));
        self
    }

    /// Told when the menu opens and closes.
    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }

    pub fn delete_label(mut self, label: impl Into<SharedString>) -> Self {
        self.delete_label = label.into();
        self
    }
}

impl RenderOnce for RowMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "open".into()),
            cx,
            |_, _| false,
        );
        let focus = focus_for(&self.id, window, cx);
        let ringed = focus_visible(&focus, window);
        let ring = ring_color(cx);
        let is_open = *open.read(cx);
        let t = cx.theme();
        let (muted, ink, wash) = (t.muted, t.text, t.wash_2);
        let toggle = open.clone();
        let (told, closed) = (self.on_toggle.clone(), self.on_toggle);
        let trigger = div()
            .id(self.id.clone())
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(u(22.0))
            .rounded(u(7.0))
            .cursor_pointer()
            .track_focus(&focus)
            .aria_label("Row options")
            .text_color(if is_open { ink } else { muted })
            .when(is_open, |d| d.bg(wash))
            .when(!is_open, |d| d.group_opacity(0.55))
            .hover(move |s| s.bg(wash).text_color(ink).group_opacity(1.0))
            .child(Icon::DotsThree.size(15.0))
            .when(ringed, |d| d.child(focus_ring(ring, 7.0, 0.0)))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let now = toggle.update(cx, |v, cx| {
                    *v = !*v;
                    cx.notify();
                    *v
                });
                if let Some(f) = &told {
                    f(now, window, cx);
                }
            });
        let close = {
            let open = open.clone();
            move |window: &mut Window, cx: &mut App| {
                open.update(cx, |v, cx| {
                    *v = false;
                    cx.notify();
                });
                if let Some(f) = &closed {
                    f(false, window, cx);
                }
            }
        };
        let close = Rc::new(close);
        let (dismiss, renamed, deleted) = (close.clone(), close.clone(), close);
        let delete_name: String = self
            .delete_label
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("_");
        let delete = self.on_delete;
        Popover::new(
            ElementId::NamedChild(self.id.into(), "menu".into()),
            trigger,
        )
        .open(is_open)
        .placement(Placement::Float)
        .align(Align::Right)
        .width(180.0)
        .on_close(move |window, cx| dismiss(window, cx))
        .when_some(self.on_rename, |p, rename| {
            p.child(
                MenuRow::new("rename", "Rename")
                    .icon(Icon::PencilSimple)
                    .selector("menu.item:rename")
                    .on_click(move |_, window, cx| {
                        renamed(window, cx);
                        rename(window, cx);
                    }),
            )
        })
        .child(
            MenuRow::new("delete", self.delete_label)
                .icon(Icon::Trash)
                .danger()
                .selector(format!("menu.item:{delete_name}"))
                .on_click(move |_, window, cx| {
                    deleted(window, cx);
                    delete(window, cx);
                }),
        )
    }
}

/// A block painted above the page at a priority, for a screen's own floating
/// panel.
pub fn raised(child: impl IntoElement) -> gpui::Deferred {
    deferred(child).with_priority(layer::PANEL)
}
