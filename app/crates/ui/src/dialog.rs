//! Dialogs: the plain card, the titled modal and the list-beside-record split.
//! Focus moves in, Tab wraps inside, Escape closes the top one, and focus goes
//! back to what had it.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, anchored,
    deferred, div, point, prelude::FluentBuilder, px,
};
use theme::{ActiveTheme, FontExt, u};

use crate::base::{FocusNext, FocusPrevious};
use crate::floating::layer;
use crate::popover::narrow;
use crate::{Icon, IconButton, overlay};

/// The width below which a split dialog shows its list or its record.
const NARROW: f32 = 720.0;

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) struct Scope {
    pub focus: FocusHandle,
    pub handle: overlay::OverlayHandle,
}

/// The state an open dialog keeps: its place on the stack, its focus, and the
/// focus to give back when it goes.
pub(crate) fn scope(
    id: &ElementId,
    escape: Close,
    window: &mut Window,
    cx: &mut App,
) -> (FocusHandle, overlay::OverlayHandle) {
    let state = window.use_keyed_state(
        ElementId::NamedChild(id.clone().into(), "dialog".into()),
        cx,
        |window, cx| {
            let previous = window.focused(cx);
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let handle = overlay::push(window, cx, |_, _| {});
            let this = cx.entity();
            window
                .observe_release(&this, cx, move |_, window, cx| {
                    // What opened the dialog may be gone, as a menu's row is.
                    // Focus on it would leave the window's shortcuts dead.
                    if let Some(previous) = previous.filter(|p| p.is_rendered(window)) {
                        window.focus(&previous, cx);
                    }
                })
                .detach();
            Scope { focus, handle }
        },
    );
    let (focus, handle) = {
        let s = state.read(cx);
        (s.focus.clone(), s.handle.clone())
    };
    overlay::update(&handle, cx, move |w, cx| escape(w, cx));
    (focus, handle)
}

/// Moves focus one step and keeps going until it lands back inside `scope`.
fn step(scope: &FocusHandle, back: bool, window: &mut Window, cx: &mut App) {
    for _ in 0..512 {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        if scope.contains_focused(window, cx) {
            return;
        }
    }
    window.focus(scope, cx);
}

/// An invisible child that records the card's bounds on the stack.
fn region_probe(handle: overlay::OverlayHandle) -> impl IntoElement {
    gpui::canvas(
        move |bounds, _, _| handle.set_region(bounds),
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The scrim over the window with `card` in its middle.
pub(crate) fn scrim(
    card: gpui::Stateful<gpui::Div>,
    focus: &FocusHandle,
    handle: overlay::OverlayHandle,
    on_outside: Close,
    priority: usize,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let t = cx.theme();
    let view = window.viewport_size();
    // The plain dialog card takes a heavier dim in dark than a question does.
    let card_layer = priority == layer::DIALOG;
    let pad = if card_layer && narrow(window, cx, NARROW) {
        12.0
    } else {
        21.0
    };
    let dim = if card_layer && t.is_dark() {
        t.scrim_backdrop
    } else {
        t.scrim_dialog
    };
    let (next, previous) = (focus.clone(), focus.clone());
    let region_of = handle.clone();
    let card = card
        .track_focus(focus)
        .occlude()
        .on_action(move |_: &FocusNext, w, cx| step(&next, false, w, cx))
        .on_action(move |_: &FocusPrevious, w, cx| step(&previous, true, w, cx))
        .on_mouse_down_out(move |e, window, cx| {
            if e.button == MouseButton::Left
                && overlay::is_top(&handle, window, cx)
                && !overlay::covers(&handle, e.position, cx)
            {
                on_outside(window, cx);
            }
        });
    let region = region_probe(region_of);
    deferred(
        anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(view.width)
                .h(view.height)
                .p(u(pad))
                .occlude()
                .bg(dim)
                .child(card.relative().child(region)),
        ),
    )
    .with_priority(priority)
    .into_any_element()
}

/// The dialog card. Render it while the dialog is open; stop to close it.
#[derive(IntoElement)]
pub struct Dialog {
    id: ElementId,
    label: SharedString,
    width: f32,
    height: Option<f32>,
    row: bool,
    on_close: Close,
    children: Vec<AnyElement>,
}

impl Dialog {
    /// `label` names the dialog to a screen reader; the caller draws any title.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            width: 540.0,
            height: None,
            row: false,
            on_close: Rc::new(on_close),
            children: Vec::new(),
        }
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// A height of its own, for a dialog whose panes scroll.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// The panes sit side by side.
    pub fn row(mut self) -> Self {
        self.row = true;
        self
    }
}

impl ParentElement for Dialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// `.card`: 16px corners, a hairline, the surface.
pub fn card(cx: &App) -> gpui::Div {
    let t = cx.theme();
    div()
        .rounded(u(16.0))
        .border(u(1.0))
        .border_color(t.hair)
        .bg(t.surface)
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (focus, handle) = scope(&self.id, self.on_close.clone(), window, cx);
        let t = cx.theme();
        let (dark, rim, ink, row) = (t.is_dark(), t.lift_2, t.text, self.row);
        let surface = card(cx)
            .debug_selector(|| "dialog.root".into())
            .id(self.id)
            .role(gpui::Role::Dialog)
            .aria_label(self.label)
            .flex()
            .map(|d| if row { d.flex_row() } else { d.flex_col() })
            .w_full()
            .max_w(u(self.width))
            .max_h_full()
            .when_some(self.height, |d, h| d.h(u(h)))
            .overflow_hidden()
            .clip_rounded()
            .when(dark, |d| d.border_color(rim))
            .when(!dark && row, |d| d.border_0())
            .text_color(ink)
            .children(self.children);
        scrim(
            surface,
            &focus,
            handle,
            self.on_close,
            layer::DIALOG,
            window,
            cx,
        )
    }
}

/// A dialog with a title bar and a close button.
#[derive(IntoElement)]
pub struct Modal {
    dialog: Dialog,
    title: SharedString,
}

impl Modal {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let title = title.into();
        Self {
            dialog: Dialog::new(id, title.clone(), on_close),
            title,
        }
    }

    pub fn width(mut self, width: f32) -> Self {
        self.dialog = self.dialog.width(width);
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.dialog = self.dialog.height(height);
        self
    }
}

impl ParentElement for Modal {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.dialog.extend(elements);
    }
}

impl RenderOnce for Modal {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let close = self.dialog.on_close.clone();
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px(u(17.5))
            .py(u(12.25))
            .border_b(u(1.0))
            .border_color(cx.theme().hair)
            .child(
                div()
                    .medium()
                    .text_size(u(15.0))
                    .line_height(u(22.5))
                    .child(self.title),
            )
            .child(
                IconButton::new("modal-close", Icon::X, "Close")
                    .icon_size(16.0)
                    .no_tooltip()
                    .on_click(move |_, w, cx| close(w, cx)),
            )
            .into_any_element();
        let mut dialog = self.dialog;
        dialog.children.insert(0, header);
        dialog
    }
}

/// The list on the left of a split dialog and the record on the right. A narrow
/// window shows one: the owner keeps `listing`, drops it when a row is picked,
/// and takes it back from `on_list`.
#[derive(IntoElement)]
pub struct SplitDialog {
    id: ElementId,
    label: SharedString,
    title: SharedString,
    summary: Option<SharedString>,
    listing: bool,
    rail: Vec<AnyElement>,
    add: Option<AnyElement>,
    detail: AnyElement,
    on_close: Close,
    on_back: Option<Close>,
    on_list: Option<Close>,
}

impl SplitDialog {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        title: impl Into<SharedString>,
        detail: impl IntoElement,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            title: title.into(),
            summary: None,
            listing: true,
            rail: Vec::new(),
            add: None,
            detail: detail.into_any_element(),
            on_close: Rc::new(on_close),
            on_back: None,
            on_list: None,
        }
    }

    /// A line under the title when the list has the dialog to itself.
    pub fn summary(mut self, summary: impl Into<SharedString>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    pub fn listing(
        mut self,
        listing: bool,
        on_list: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.listing = listing;
        self.on_list = Some(Rc::new(on_list));
        self
    }

    /// Set when the dialog was opened from another, which back returns to.
    pub fn on_back(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_back = Some(Rc::new(f));
        self
    }

    /// Adds to the list, which scrolls.
    pub fn rail(mut self, child: impl IntoElement) -> Self {
        self.rail.push(child.into_any_element());
        self
    }

    /// The button under the list.
    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, button: RailRow) -> Self {
        self.add = Some(button.into_any_element());
        self
    }
}

impl RenderOnce for SplitDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let narrow = narrow(window, cx, NARROW);
        let t = cx.theme();
        let (term_bg, term_ink, ink, muted, hair, panel, surface) = (
            t.term_bg, t.term_ink, t.text, t.muted, t.hair, t.panel, t.surface,
        );
        let list_bg = if t.is_dark() { surface } else { panel };
        let close = self.on_close.clone();
        let show_rail = !narrow || self.listing;
        let show_detail = !narrow || !self.listing;
        let back = self.on_back;
        let title = self.title.clone();

        let head = div()
            .id("rail-head")
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(if narrow { 10.0 } else { 7.0 }))
            .medium()
            .map(|d| {
                if narrow {
                    d.pt(u(44.0))
                        .px(u(20.0))
                        .text_size(u(22.0))
                        .line_height(u(33.0))
                        .text_color(ink)
                } else {
                    d.pt(u(4.0))
                        .px(u(10.0))
                        .pb(u(12.0))
                        .text_size(u(13.0))
                        .line_height(u(19.5))
                        .text_color(term_ink)
                }
            })
            .when_some(back, |d, back| {
                d.cursor_pointer()
                    .child(Icon::ArrowLeft.size(if narrow { 18.0 } else { 14.0 }))
                    .on_click(move |_, w, cx| back(w, cx))
            })
            .child(title.clone());

        let rail = div()
            .flex()
            .flex_col()
            .relative()
            .min_h(px(0.0))
            .map(|d| {
                if narrow {
                    d.flex_1().w_full().min_w(px(0.0)).bg(list_bg)
                } else {
                    d.flex_shrink_0()
                        .w(u(216.0))
                        .gap(u(2.0))
                        .px(u(12.0))
                        .py(u(14.0))
                        .bg(term_bg)
                }
            })
            .child(head)
            .when_some(self.summary.filter(|_| narrow), |d, summary| {
                d.child(
                    div()
                        .px(u(20.0))
                        .pt(u(2.0))
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(muted)
                        .child(summary),
                )
            })
            .child(
                div().flex_1().min_h(px(0.0)).child(
                    crate::Scroll::new("rail-scroll").child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w(px(0.0))
                            .when(narrow, |d| d.gap(u(10.0)).p(u(16.0)))
                            .children(self.rail),
                    ),
                ),
            )
            .children(self.add)
            .when(narrow, |d| {
                let close = close.clone();
                d.child(
                    div()
                        .debug_selector(|| "dialog.close".into())
                        .absolute()
                        .top(u(12.0))
                        .right(u(12.0))
                        .child(
                            IconButton::new("rail-close", Icon::X, "Close")
                                .icon_size(16.0)
                                .no_tooltip()
                                .on_click(move |_, w, cx| close(w, cx)),
                        ),
                )
            });

        let close_button = {
            let close = close.clone();
            IconButton::new("split-close", Icon::X, "Close")
                .icon_size(16.0)
                .no_tooltip()
                .on_click(move |_, w, cx| close(w, cx))
        };
        let bar = |on_list: Option<Close>, close: IconButton| {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .h(u(48.0))
                .pl(u(10.0))
                .pr(u(12.0))
                .border_b(u(1.0))
                .border_color(hair)
                .child(
                    crate::Button::new("detail-back")
                        .variant(crate::Variant::Back)
                        .icon(Icon::CaretLeft)
                        .label(title)
                        .on_click(move |_, w, cx| {
                            if let Some(f) = &on_list {
                                f(w, cx)
                            }
                        }),
                )
                .child(close)
        };

        let mut dialog = Dialog::new(self.id, self.label, {
            let close = self.on_close;
            move |w, cx| close(w, cx)
        })
        .width(880.0)
        .height(620.0)
        .row();
        if show_rail {
            dialog = dialog.child(rail);
        }
        if show_detail {
            let detail = div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0));
            let detail = if narrow {
                detail
                    .child(bar(self.on_list, close_button))
                    .child(self.detail)
            } else {
                detail.child(self.detail).child(
                    div()
                        .absolute()
                        .top(u(12.25))
                        .right(u(14.0))
                        .child(close_button),
                )
            };
            dialog = dialog.child(detail);
        }
        dialog
    }
}

/// A row of a split dialog's dark list.
#[derive(IntoElement)]
pub struct RailRow {
    id: ElementId,
    label: SharedString,
    sub: Option<SharedString>,
    icon: Option<Icon>,
    active: bool,
    add: bool,
    narrow_only: bool,
    off: bool,
    warn: bool,
    selector: Option<SharedString>,
    sub_element: Option<AnyElement>,
    meta: Option<AnyElement>,
    on_click: Option<Close>,
}

impl RailRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            sub: None,
            icon: None,
            active: false,
            add: false,
            narrow_only: false,
            off: false,
            warn: false,
            selector: None,
            sub_element: None,
            meta: None,
            on_click: None,
        }
    }

    /// The button that adds a record.
    pub fn add(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        let mut row = Self::new(id, label);
        row.add = true;
        row.icon = Some(Icon::Plus);
        row
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The second line, shown in a narrow window.
    pub fn subtitle(mut self, sub: impl Into<SharedString>) -> Self {
        self.sub = Some(sub.into());
        self
    }

    /// An icon on a tile in a narrow window, and nothing in a wide one.
    pub fn narrow_icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self.narrow_only = true;
        self
    }

    /// A record that is switched off: a dull tile and dimmed text.
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// The tile in the warning colours.
    pub fn warn(mut self, warn: bool) -> Self {
        self.warn = warn;
        self
    }

    /// The second line as an element, for one in two faces.
    pub fn subtitle_element(mut self, sub: impl IntoElement) -> Self {
        self.sub_element = Some(sub.into_any_element());
        self
    }

    /// A name a test finds the row by.
    pub fn selector(mut self, name: impl Into<SharedString>) -> Self {
        self.selector = Some(name.into());
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn meta(mut self, meta: impl IntoElement) -> Self {
        self.meta = Some(meta.into_any_element());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for RailRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = crate::base::focus_for(&self.id, window, cx);
        let ringed = crate::base::focus_visible(&focus, window);
        let narrow = narrow(window, cx, NARROW);
        let t = cx.theme();
        let (accent, chevron) = (t.accent, t.border_2);
        let (rest, ink, lift, lit) = (t.term_muted, t.term_ink, t.lift_1, t.lift_3);
        let (lift_2, btn, btn_text) = (t.lift_2, t.btn, t.btn_text);
        let (text, muted, accent_bg, hover) = (
            t.text,
            t.muted,
            t.accent_bg,
            if t.is_dark() {
                t.card_edge
            } else {
                t.surface_2
            },
        );
        let (add, active) = (self.add, self.active);
        let (tile_bg, tile_ink) = if self.off {
            (t.surface_2, t.muted)
        } else if self.warn {
            (t.warn_bg, t.warn)
        } else {
            (accent_bg, accent)
        };
        let base = div()
            .when_some(self.selector, |d, name| {
                d.debug_selector(move || name.to_string())
            })
            .id(self.id)
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .cursor_pointer()
            .track_focus(&focus);
        let row = if add {
            base.justify_center()
                .gap(u(7.0))
                .medium()
                .text_size(u(if narrow { 14.0 } else { 13.0 }))
                .line_height(u(19.5))
                .map(|d| {
                    if narrow {
                        d.h(u(44.0))
                            .mx(u(16.0))
                            .mt(u(12.0))
                            .mb(u(16.0))
                            .rounded(u(12.0))
                            .bg(btn)
                            .text_color(btn_text)
                            .hover(|s| s.opacity(0.92))
                    } else {
                        d.w_full()
                            .p(u(9.0))
                            .rounded(u(9.0))
                            .bg(lift_2)
                            .text_color(ink)
                            .hover(move |s| s.bg(lit))
                    }
                })
        } else if narrow {
            base.gap(u(12.0))
                .px(u(14.0))
                .py(u(12.0))
                .medium()
                .text_size(u(14.0))
                .line_height(u(21.0))
                .text_color(text)
                .hover(move |s| s.bg(hover))
        } else {
            base.gap(u(9.0))
                .w_full()
                .px(u(10.0))
                .py(u(8.0))
                .mb(u(6.0))
                .rounded(u(9.0))
                .text_size(u(13.0))
                .line_height(u(19.5))
                .text_color(if active { ink } else { rest })
                .when(active, |d| d.bg(lit).medium())
                .when(!active, |d| d.hover(move |s| s.bg(lift).text_color(ink)))
        };
        let ring = accent;
        let shown = self.icon.filter(|_| narrow || !self.narrow_only);
        row.when_some(shown, |d, icon| {
            if narrow && !add {
                d.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(u(36.0))
                        .rounded(u(10.0))
                        .bg(tile_bg)
                        .child(icon.size(18.0).color(tile_ink)),
                )
            } else {
                d.child(icon.size(if add { 14.0 } else { 15.0 }))
            }
        })
        .child(
            div()
                .flex()
                .flex_col()
                .min_w(px(0.0))
                .when(!add, |d| d.flex_1())
                .when(self.off, |d| d.group_opacity(0.55))
                .child(div().truncate().child(self.label))
                .when_some(self.sub_element.filter(|_| narrow), |d, sub| {
                    d.child(second_line(muted).child(sub))
                })
                .when_some(self.sub.filter(|_| narrow), |d, sub| {
                    d.child(second_line(muted).child(sub))
                }),
        )
        .children(self.meta)
        .when(narrow && !add, |d| {
            d.child(Icon::CaretRight.size(14.0).color(chevron))
        })
        .when(ringed, |d| d.child(crate::base::focus_ring(ring, 9.0, 0.0)))
        .when_some(self.on_click, |d, f| d.on_click(move |_, w, cx| f(w, cx)))
    }
}

fn second_line(ink: gpui::Hsla) -> gpui::Div {
    div()
        .sans()
        .truncate()
        .mt(u(1.0))
        .text_size(u(12.0))
        .line_height(u(18.0))
        .text_color(ink)
}

/// Rows of a split dialog's list that belong together. A narrow window draws
/// them as one card with hairlines between, under the label.
#[derive(IntoElement, Default)]
pub struct RailGroup {
    label: Option<SharedString>,
    rows: Vec<AnyElement>,
}

impl RailGroup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shown in a narrow window.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
}

impl ParentElement for RailGroup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(elements);
    }
}

impl RenderOnce for RailGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !narrow(window, cx, NARROW) {
            return div().flex().flex_col().flex_shrink_0().children(self.rows);
        }
        let t = cx.theme();
        let (edge, hair, muted) = (t.card_edge, t.hair, t.muted);
        let fill = if t.is_dark() { t.surface_2 } else { t.surface };
        let card = div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .clip_rounded()
            .rounded(u(14.0))
            .border(u(1.0))
            .border_color(edge)
            .bg(fill)
            .children(self.rows.into_iter().enumerate().map(|(i, row)| {
                div()
                    .when(i > 0, |d| d.border_t(u(1.0)).border_color(hair))
                    .child(row)
            }));
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(u(10.0))
            .when_some(self.label, |d, label| {
                d.child(
                    div()
                        .medium()
                        .pt(u(8.0))
                        .px(u(4.0))
                        .text_size(u(10.5))
                        .line_height(u(15.75))
                        .text_color(muted)
                        .child(crate::tracked(label.to_uppercase(), 10.5, 0.08, cx)),
                )
            })
            .child(card)
    }
}
