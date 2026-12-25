//! A time of day typed as text, with steppers and an AM and PM toggle.

use std::rc::Rc;

use gpui::{
    App, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use gpui_base::input::InputState;
use theme::{ActiveTheme, u};

use crate::input::{InputEvent, TextField, line_state};
use crate::{Button, Icon};

const STEP: i32 = 15;
const DAY: i32 = 24 * 60;

type Change = Rc<dyn Fn(String, &mut Window, &mut App)>;
type Pending = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

/// Minutes past midnight of an `HH:MM` value, nine o'clock when unreadable.
fn minutes(value: &str) -> i32 {
    value
        .split_once(':')
        .and_then(|(h, m)| Some(h.parse::<i32>().ok()? * 60 + m.parse::<i32>().ok()?))
        .unwrap_or(9 * 60)
}

fn stored(total: i32) -> String {
    let t = total.rem_euclid(DAY);
    format!("{:02}:{:02}", t / 60, t % 60)
}

fn shown(total: i32) -> String {
    let h = (total / 60) % 12;
    format!("{}:{:02}", if h == 0 { 12 } else { h }, total % 60)
}

/// Reads 9, 915, 9:15, 9p or 21:00. A 12 hour time with no suffix keeps the
/// half of the day already chosen.
pub fn read_time(typed: &str, pm: bool) -> Option<i32> {
    let text = typed.trim().to_ascii_lowercase();
    let digits_end = text
        .find(|c: char| !c.is_ascii_digit() && c != ':')
        .unwrap_or(text.len());
    let (number, rest) = text.split_at(digits_end);
    let suffix = match rest.trim_start() {
        "" => None,
        "a" | "a." | "am" | "a.m" | "a.m." | "am." => Some(false),
        "p" | "p." | "pm" | "p.m" | "p.m." | "pm." => Some(true),
        _ => return None,
    };
    let (h, m) = match number.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h, m),
        Some(_) => return None,
        None if number.len() > 2 => number.split_at(number.len() - 2),
        None => (number, "0"),
    };
    if h.is_empty() || h.len() > 2 || m.contains(':') {
        return None;
    }
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    if h > 23 || m > 59 || (suffix.is_some() && !(1..=12).contains(&h)) {
        return None;
    }
    if suffix.is_none() && (h == 0 || h > 12) {
        return Some(h * 60 + m);
    }
    let late = suffix.unwrap_or(pm);
    Some(((h % 12) + if late { 12 } else { 0 }) * 60 + m)
}

struct State {
    input: Entity<InputState>,
    /// The text last written from the value, so typing is not overwritten.
    written: String,
    pm: bool,
    on_change: Option<Change>,
    on_pending: Option<Pending>,
    _typed: Subscription,
}

#[derive(IntoElement)]
pub struct TimeField {
    id: ElementId,
    value: SharedString,
    pending: Option<SharedString>,
    on_change: Option<Change>,
    on_pending: Option<Pending>,
}

impl TimeField {
    /// `value` is `HH:MM` on the 24 hour clock.
    pub fn new(id: impl Into<ElementId>, value: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
            pending: None,
            on_change: None,
            on_pending: None,
        }
    }

    /// What was typed and does not read as a time, shown until corrected.
    pub fn pending(
        mut self,
        pending: Option<SharedString>,
        on_pending: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.pending = pending;
        self.on_pending = Some(Rc::new(on_pending));
        self
    }

    pub fn on_change(mut self, f: impl Fn(String, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for TimeField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "time".into()),
            cx,
            |window, cx| {
                let input = line_state("", window, cx);
                let typed = cx.subscribe_in(
                    &input,
                    window,
                    |this: &mut State, input, event: &InputEvent, window, cx| {
                        if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            return;
                        }
                        let text = input.read(cx).value().to_string();
                        if text == this.written {
                            return;
                        }
                        match read_time(&text, this.pm) {
                            Some(total) => {
                                if let Some(f) = this.on_pending.clone() {
                                    f(None, window, cx);
                                }
                                if let Some(f) = this.on_change.clone() {
                                    f(stored(total), window, cx);
                                }
                                // Rewritten even when the value is unchanged.
                                this.written.clear();
                            }
                            None => match this.on_pending.clone() {
                                Some(f) => {
                                    this.written = text.trim().to_string();
                                    f(Some(this.written.clone()), window, cx);
                                }
                                None => this.written.clear(),
                            },
                        }
                        cx.notify();
                    },
                );
                State {
                    input,
                    written: String::new(),
                    pm: false,
                    on_change: None,
                    on_pending: None,
                    _typed: typed,
                }
            },
        );
        let total = minutes(&self.value);
        let pm = total >= DAY / 2;
        let text = self
            .pending
            .as_ref()
            .map(|p| p.to_string())
            .unwrap_or_else(|| shown(total));
        let (input, stale) = state.update(cx, |s, _| {
            s.pm = pm;
            s.on_change = self.on_change.clone();
            s.on_pending = self.on_pending.clone();
            let stale = s.written != text;
            s.written = text.clone();
            (s.input.clone(), stale)
        });
        if stale {
            input.update(cx, |i, cx| i.set_value(text.clone(), window, cx));
        }
        let bad = self.pending.is_some();
        let t = cx.theme();
        let crit = t.crit;
        let muted = t.muted;
        let (hover_bg, ink) = (t.surface_2, t.text);
        let put = {
            let (change, pending) = (self.on_change, self.on_pending);
            move |total: i32, window: &mut Window, cx: &mut App| {
                if let Some(f) = &pending {
                    f(None, window, cx);
                }
                if let Some(f) = &change {
                    f(stored(total), window, cx);
                }
            }
        };
        let stepper = |id: &'static str, icon: Icon, label: &'static str, delta: i32| {
            let put = put.clone();
            div()
                .id(id)
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(u(26.0))
                .rounded(u(7.0))
                .cursor_pointer()
                .text_color(muted)
                .hover(move |s| s.bg(hover_bg).text_color(ink))
                .aria_label(label)
                .tooltip(crate::Tooltip::text(label))
                .child(icon.size(13.0))
                .on_click(move |_, w, cx| put(total + delta, w, cx))
        };
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .min_w(gpui::px(0.0))
            .gap(u(5.25))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.0))
                    .child(
                        div().flex_1().min_w(gpui::px(0.0)).child(
                            TextField::new(&input)
                                .invalid(bad)
                                .trailing(stepper("earlier", Icon::Minus, "Earlier", -STEP))
                                .trailing(stepper("later", Icon::Plus, "Later", STEP)),
                        ),
                    )
                    .child(
                        div().w(u(56.0)).flex_shrink_0().child(
                            Button::new("half")
                                .label(if pm { "PM" } else { "AM" })
                                .tooltip("Switch AM and PM")
                                .tall()
                                .mono()
                                .on_click(move |_, w, cx| put(total + DAY / 2, w, cx)),
                        ),
                    ),
            )
            .when(bad, |d| {
                d.child(
                    div()
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(crit)
                        .child("Give a time such as 9:15 PM or 21:15"),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_times_read_as_the_web_field_reads_them() {
        let at = |h: i32, m: i32| Some(h * 60 + m);
        assert_eq!(read_time("9", false), at(9, 0));
        assert_eq!(read_time("9", true), at(21, 0));
        assert_eq!(read_time("915", false), at(9, 15));
        assert_eq!(read_time(" 9:15 ", false), at(9, 15));
        assert_eq!(read_time("9p", false), at(21, 0));
        assert_eq!(read_time("12 a.m.", true), at(0, 0));
        assert_eq!(read_time("21:00", false), at(21, 0));
        assert_eq!(read_time("0", true), at(0, 0));
        assert_eq!(read_time("12", false), at(0, 0));
        for bad in ["", "25", "9:75", "13p", "0a", "noon", "9:1", "12345"] {
            assert_eq!(read_time(bad, false), None, "{bad}");
        }
    }

    #[test]
    fn values_round_trip() {
        assert_eq!(minutes("21:05"), 21 * 60 + 5);
        assert_eq!(minutes("nonsense"), 9 * 60);
        assert_eq!(stored(-15), "23:45");
        assert_eq!(shown(0), "12:00");
        assert_eq!(shown(13 * 60 + 5), "1:05");
    }
}
