//! Buttons, chips and icon buttons.

use std::{rc::Rc, time::Duration};

use gpui::{
    AnyElement, App, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::motion::{HOVER, SEND};
use theme::{ActiveTheme, FontExt, fade, u};

use crate::base::{focus_for, focus_ring, focus_visible, ring_color};
use crate::{Icon, Tooltip, transition};

pub(crate) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A state held for the gallery, which cannot hold a pointer over every control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Force {
    #[default]
    None,
    Hover,
    Focus,
    Active,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    Primary,
    /// Filled with the work mode's colour.
    Mode,
    #[default]
    Ghost,
    /// Ghost without its edge.
    Plain,
    /// Returns to the list in a narrow split dialog.
    Back,
    Danger,
    /// A composer menu button, with a caret.
    Toolbar,
    /// The tall filled button of the setup screen.
    Large,
    Chip,
    /// A chip with no edge or fill.
    ChipPlain,
    /// A chip filled at rest.
    ChipSolid,
    /// A chip in the work mode's colour.
    ChipMode,
    ChipBrand,
    /// A chip inside the composer: muted, with no caret.
    ChipBare,
    /// Ends the thinking of a running reply.
    AnswerNow,
}

#[derive(Clone, Copy)]
struct Look {
    bg: Option<Hsla>,
    fg: Hsla,
    border: Option<Hsla>,
    opacity: f32,
}

struct Shape {
    height: Option<f32>,
    px: f32,
    py: f32,
    radius: f32,
    text: f32,
    gap: f32,
    icon: f32,
    medium: bool,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    variant: Variant,
    small: bool,
    mono: bool,
    tall: bool,
    mode: bool,
    label: Option<SharedString>,
    icon: Option<Icon>,
    icon_color: Option<Hsla>,
    children: Vec<AnyElement>,
    disabled: bool,
    loading: bool,
    force: Force,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
    edged: bool,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            edged: false,
            id: id.into(),
            variant: Variant::Ghost,
            small: false,
            mono: false,
            tall: false,
            mode: false,
            label: None,
            icon: None,
            icon_color: None,
            children: Vec::new(),
            disabled: false,
            loading: false,
            force: Force::None,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    /// The smaller `.btn-sm` size.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// The label in the code face, for figures and clock halves.
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// 34px high, the height of the composer's send circle.
    pub fn tall(mut self) -> Self {
        self.tall = true;
        self
    }

    /// For a `ChipBare` that carries the work mode.
    pub fn in_mode(mut self) -> Self {
        self.mode = true;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn icon_color(mut self, color: Hsla) -> Self {
        self.icon_color = Some(color);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shows the spinner in place of the icon and ignores clicks.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn force(mut self, force: Force) -> Self {
        self.force = force;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    fn shape(&self) -> Shape {
        use Variant::*;
        let chip = Shape {
            height: self.tall.then_some(34.0),
            px: 11.0,
            py: 5.0,
            radius: 10.0,
            text: 12.5,
            gap: 6.0,
            icon: 14.0,
            medium: true,
        };
        match self.variant {
            Primary | Mode | Ghost | Plain | Danger => Shape {
                px: if self.small { 11.0 } else { 13.0 },
                py: if self.small { 4.0 } else { 7.0 },
                text: if self.small { 12.0 } else { 13.0 },
                icon: 15.0,
                ..chip
            },
            Back => Shape {
                height: None,
                px: 6.0,
                py: 4.0,
                radius: 8.0,
                text: 13.0,
                icon: 14.0,
                ..chip
            },
            Large => Shape {
                height: None,
                px: 34.0,
                py: 14.0,
                radius: 11.0,
                text: 15.0,
                gap: 6.0,
                icon: 15.0,
                medium: true,
            },
            Chip | ChipPlain | ChipSolid | ChipMode | ChipBrand => chip,
            Toolbar => Shape {
                height: Some(34.0),
                px: 10.0,
                ..chip
            },
            ChipBare => Shape {
                height: Some(34.0),
                px: 8.0,
                icon: 16.0,
                ..chip
            },
            AnswerNow => Shape {
                height: Some(34.0),
                px: 12.0,
                text: 13.0,
                gap: 7.0,
                icon: 15.0,
                ..chip
            },
        }
    }

    /// A danger button with its edge drawn.
    pub fn edged(mut self) -> Self {
        self.edged = true;
        self
    }

    /// The look at rest and under the pointer.
    fn looks(&self, cx: &App) -> (Look, Look) {
        use Variant::*;
        let t = cx.theme();
        let look = |bg: Option<Hsla>, fg: Hsla, border: Option<Hsla>| Look {
            bg,
            fg,
            border,
            opacity: 1.0,
        };
        let dim = |l: Look, opacity| Look { opacity, ..l };
        match self.variant {
            Primary => {
                let rest = look(Some(t.btn), t.btn_text, None);
                (rest, dim(rest, 0.86))
            }
            Mode => {
                let rest = look(Some(t.mode_btn), t.btn_text, None);
                (rest, rest)
            }
            Ghost | Plain => {
                let edge = (self.variant == Ghost).then_some(t.hair);
                (
                    look(None, t.text_2, edge),
                    look(Some(t.surface_2), t.text, edge),
                )
            }
            Back => (
                look(None, t.text, None),
                look(Some(t.surface_2), t.text, None),
            ),
            Danger => {
                let rest = look(None, t.crit, self.edged.then_some(t.crit));
                (rest, rest)
            }
            Large => {
                let rest = look(Some(t.btn), t.btn_text, None);
                (rest, dim(rest, 0.9))
            }
            Chip => (
                look(Some(t.surface), t.text_2, Some(t.hair)),
                look(Some(t.surface_2), t.text_2, Some(t.border_2)),
            ),
            ChipPlain => (
                look(None, t.text_2, None),
                look(Some(t.surface_2), t.text_2, Some(t.border_2)),
            ),
            ChipSolid => (
                look(Some(t.surface_2), t.text_2, None),
                look(Some(t.wash_3), t.text_2, None),
            ),
            ChipMode => {
                let rest = look(Some(t.mode_bg), t.mode, None);
                (rest, dim(rest, 0.88))
            }
            ChipBrand => {
                let fill = if self.mode { t.mode_btn } else { t.btn };
                let rest = look(Some(fill), t.btn_text, None);
                let edged = look(Some(fill), t.btn_text, Some(t.border_2));
                (rest, dim(edged, 0.88))
            }
            ChipBare | Toolbar if self.mode => {
                let rest = look(Some(t.mode_bg), t.mode, None);
                (rest, rest)
            }
            Toolbar => (
                look(None, t.text_2, None),
                look(Some(t.wash), t.text_2, None),
            ),
            ChipBare => (look(None, t.muted, None), look(Some(t.wash), t.text, None)),
            AnswerNow => {
                let rest = look(Some(t.mode_bg), t.mode, Some(t.mode_edge));
                // `filter: brightness(0.97)`.
                let darker = |c: Hsla| theme::motion::mix(c, fade(theme::hex(0), c.a), 0.03);
                (
                    rest,
                    look(
                        Some(darker(t.mode_bg)),
                        darker(t.mode),
                        Some(darker(t.mode_edge)),
                    ),
                )
            }
        }
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use Variant::*;
        let shape = self.shape();
        let (mut rest, mut hover) = self.looks(cx);
        let off = self.disabled || self.loading;
        // "Answer now" keeps its colour while disabled.
        if self.disabled && self.variant != AnswerNow {
            // In plan mode a card's button keeps the mode's fill, fainter.
            let tinted = self.variant == ChipBrand && self.mode && cx.theme().is_plan();
            rest.opacity = if tinted { 0.4 } else { 0.45 };
        }
        if off {
            hover = rest;
        }
        let (over, on_hover) = transition::hover(&self.id, window, cx);
        let forced = matches!(self.force, Force::Hover | Force::Active);
        let look = if forced || over { hover } else { rest };
        // Which properties ease for this kind of button.
        let (ease_bg, ease_fg, ease_edge, ease_opacity) = match self.variant {
            Primary | Mode | Ghost | Plain | Danger => (true, false, false, true),
            Large => (false, false, false, true),
            AnswerNow => (true, true, true, false),
            _ => (true, false, true, false),
        };
        let time = |eased| if eased { HOVER } else { Duration::ZERO };
        let clear = gpui::transparent_black();
        let id = &self.id;
        let mut ease = |name, on, colour| transition::color(id, name, colour, time(on), window, cx);
        let bg = ease("bg", ease_bg, look.bg.unwrap_or(clear));
        let fg = ease("fg", ease_fg, look.fg);
        let edge = ease("edge", ease_edge, look.border.unwrap_or(clear));
        let opacity =
            transition::number(id, "opacity", look.opacity, time(ease_opacity), window, cx);
        let focus = focus_for(&self.id, window, cx);
        let ringed = !off && (self.force == Force::Focus || focus_visible(&focus, window));
        let ring = ring_color(cx);
        let caret = matches!(self.variant, Variant::Toolbar);
        let caret_color = if self.mode {
            cx.theme().mode
        } else {
            cx.theme().muted
        };
        let icon_color = self.icon_color;
        let size = shape.icon;

        div()
            .id(self.id)
            .relative()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .gap(u(shape.gap))
            .px(u(shape.px))
            .when(self.variant == AnswerNow, |d| d.pr(u(14.0)))
            .py(u(if shape.height.is_some() {
                0.0
            } else {
                shape.py
            }))
            .when_some(shape.height, |d, h| d.h(u(h)))
            .when(self.variant == Variant::ChipBare, |d| d.min_w(u(34.0)))
            .rounded(u(shape.radius))
            .whitespace_nowrap()
            .text_size(u(shape.text))
            .line_height(u(shape.text * theme::LINE_HEIGHT))
            .when(!matches!(self.variant, Large | Back), |d| d.border(u(1.0)))
            .when(shape.medium, |d| d.medium())
            .when(self.mono, |d| d.mono(cx))
            .bg(bg)
            .border_color(edge)
            .text_color(fg)
            .group_opacity(opacity)
            .on_hover(on_hover)
            .when(!off, |d| d.track_focus(&focus).cursor_pointer())
            .when(self.disabled, |d| d.cursor_not_allowed())
            .when(self.loading, |d| d.child(crate::Spinner::new("loading")))
            .when_some(self.icon.filter(|_| !self.loading), |d, icon| {
                let icon = icon.size(size);
                d.child(match icon_color {
                    Some(c) => icon.color(c),
                    None => icon,
                })
            })
            .when_some(self.label, |d, label| d.child(label))
            .children(self.children)
            .when(caret, |d| {
                d.child(Icon::CaretDown.size(11.0).color(caret_color))
            })
            .when(ringed, |d| d.child(focus_ring(ring, shape.radius, 1.0)))
            .when_some(self.tooltip, |d, text| d.tooltip(Tooltip::text(text)))
            .when_some(self.on_click.filter(|_| !off), |d, f| {
                d.on_click(move |e, w, cx| f(e, w, cx))
            })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconStyle {
    /// 26px, no edge: toolbar and row actions.
    #[default]
    Plain,
    /// Turns red under the pointer.
    Danger,
    /// The composer's 32px bordered square.
    Outline,
    /// The composer's filled primary action.
    Send,
    /// A composer control: 34px, unfilled until hover.
    Composer,
}

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    style: IconStyle,
    icon_size: Option<f32>,
    size: Option<f32>,
    active: bool,
    copied: bool,
    color: Option<Hsla>,
    disabled: bool,
    loading: bool,
    force: Force,
    tooltip: bool,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    /// `label` names the button, which has no text, and is its tooltip.
    pub fn new(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            style: IconStyle::Plain,
            icon_size: None,
            size: None,
            active: false,
            copied: false,
            color: None,
            disabled: false,
            loading: false,
            force: Force::None,
            tooltip: true,
            on_click: None,
        }
    }

    pub fn style(mut self, style: IconStyle) -> Self {
        self.style = style;
        self
    }

    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Green, while a copy's tick stands.
    pub fn copied(mut self, copied: bool) -> Self {
        self.copied = copied;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn force(mut self, force: Force) -> Self {
        self.force = force;
        self
    }

    pub fn no_tooltip(mut self) -> Self {
        self.tooltip = false;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use IconStyle::*;
        let t = cx.theme();
        let (size, radius, icon) = match self.style {
            Plain | Danger => (26.0, 8.0, 15.0),
            Outline => (32.0, 10.0, 16.0),
            Send | Composer => (34.0, 10.0, 16.0),
        };
        let size = self.size.unwrap_or(size);
        let icon_size = self.icon_size.unwrap_or(icon);
        let clear = gpui::transparent_black();
        // Background, ink, edge and opacity, at rest and under the pointer.
        let (mut rest, mut hover) = match self.style {
            Plain => ((clear, t.muted, clear, 1.0), (t.border, t.text, clear, 1.0)),
            Danger => (
                (clear, t.muted, clear, 1.0),
                (t.crit_bg, t.crit, clear, 1.0),
            ),
            Outline => (
                (t.surface, t.text_2, t.hair, 1.0),
                (t.surface_2, t.text_2, t.hair, 1.0),
            ),
            Composer => (
                (clear, t.text_2, clear, 1.0),
                (t.wash, t.text_2, clear, 1.0),
            ),
            Send => (
                (t.mode_btn, t.btn_text, clear, 1.0),
                (t.mode_btn, t.btn_text, clear, 0.88),
            ),
        };
        if self.active {
            rest = (t.surface_2, t.text, rest.2, 1.0);
            hover = rest;
        }
        if self.copied {
            rest.1 = t.ok;
            hover.1 = t.ok;
        }
        if let Some(color) = self.color {
            rest.1 = color;
            hover.1 = color;
        }
        if self.disabled {
            if self.style == Send {
                rest = (fade(t.wash_2, 0.45), fade(t.muted, 0.55), clear, 1.0);
            } else {
                rest.3 = 0.4;
            }
        }
        let off = self.disabled || self.loading;
        if off {
            hover = rest;
        }
        let (over, on_hover) = transition::hover(&self.id, window, cx);
        let forced = matches!(self.force, Force::Hover | Force::Active);
        let look = if forced || over { hover } else { rest };
        let (fill_time, ink_time, opacity_time) = match self.style {
            Plain | Danger => (HOVER, HOVER, Duration::ZERO),
            Outline | Composer => (HOVER, Duration::ZERO, HOVER),
            Send => (SEND, SEND, HOVER),
        };
        let id = &self.id;
        let bg = transition::color(id, "bg", look.0, fill_time, window, cx);
        let fg = transition::color(id, "fg", look.1, ink_time, window, cx);
        let opacity = transition::number(id, "opacity", look.3, opacity_time, window, cx);
        let focus = focus_for(&self.id, window, cx);
        let ringed = !off && (self.force == Force::Focus || focus_visible(&focus, window));
        let ring = ring_color(cx);
        let label = self.label.clone();

        div()
            .id(self.id)
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(u(size))
            .rounded(u(radius))
            .border(u(1.0))
            .bg(bg)
            .text_color(fg)
            .border_color(look.2)
            .group_opacity(opacity)
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .on_hover(on_hover)
            .when(!off, |d| d.track_focus(&focus).cursor_pointer())
            .when(self.disabled, |d| d.cursor_not_allowed())
            .child(if self.loading {
                crate::Spinner::new("loading").into_any_element()
            } else {
                self.icon.size(icon_size).into_any_element()
            })
            .when(ringed, |d| d.child(focus_ring(ring, radius, 1.0)))
            .when(self.tooltip, |d| d.tooltip(Tooltip::text(label)))
            .when_some(self.on_click.filter(|_| !off), |d, f| {
                d.on_click(move |e, w, cx| f(e, w, cx))
            })
    }
}
