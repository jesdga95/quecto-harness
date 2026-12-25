//! The wait for the model: its clock, and the row it has before a turn has one.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, canvas, div, fill, point, px, size,
};
use state::client::TurnStatus;
use state::derived::{WAIT_CLOCK_FROM, wait_clock, waited_seconds};
use state::session::SessionData;
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::Spinner;

/// The seconds a wait has taken, once they are worth saying.
pub fn clock(session: &SessionData) -> Option<AnyElement> {
    let waited = waited_seconds(session, state::client::clock::now_ms());
    (waited >= WAIT_CLOCK_FROM).then(|| {
        div()
            .flex_shrink_0()
            .font_features(gpui::FontFeatures(std::sync::Arc::new(vec![(
                "tnum".into(),
                1,
            )])))
            .font_family("Menlo")
            .text_size(u(12.0))
            .line_height(u(18.0))
            .child(wait_clock(waited))
            .into_any_element()
    })
}

pub fn row(session: &SessionData, cx: &App) -> AnyElement {
    let t = cx.theme();
    let (muted, ink, mode_spin) = (t.muted, t.text, t.mode_spin);
    let compacting = session.status == TurnStatus::Compacting;
    div()
        .flex()
        .items_center()
        .gap(u(6.0))
        .w_full()
        .pt(u(6.0))
        .pb(u(10.0))
        .border_b(u(1.0))
        .border_color(gpui::transparent_black())
        .text_size(u(14.0))
        .line_height(u(21.0))
        .text_color(muted)
        .map(|d| {
            if compacting {
                d.child(squeeze(cx))
            } else {
                d.child(Spinner::new("wait-spinner").color(mode_spin))
            }
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .medium()
                .text_color(ink)
                .child(if compacting {
                    "Compacting"
                } else {
                    "Working on it"
                }),
        )
        .children(clock(session))
        .into_any_element()
}

/// The CSS `cubic-bezier` curve.
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let curve = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..16 {
        let mid = (low + high) / 2.0;
        if curve(x1, x2, mid) < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    curve(y1, y2, low)
}

/// Full until 45%, squeezed from 70% to 84%, full again at the end.
fn squash(t: f32) -> f32 {
    let ease = |t: f32| bezier(0.6, 0.0, 0.3, 1.0, t);
    if t < 0.45 {
        1.0
    } else if t < 0.70 {
        1.0 - 0.84 * ease((t - 0.45) / 0.25)
    } else if t < 0.84 {
        0.16
    } else {
        0.16 + 0.84 * ease((t - 0.84) / 0.16)
    }
}

/// The compaction mark: four lines squeezed into one.
fn squeeze(cx: &App) -> impl IntoElement {
    let t = cx.theme();
    let (line, last) = (t.border_2, t.accent);
    div().w(u(24.0)).h(u(17.0)).flex_shrink_0().with_animation(
        "squeeze",
        Animation::new(Duration::from_millis(2600)).repeat(),
        move |d, turn| {
            d.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let unit = f32::from(bounds.size.width) / 24.0;
                        let scale = squash(turn);
                        let middle = 8.5;
                        for (i, width) in [24.0, 18.0, 21.0, 14.0].into_iter().enumerate() {
                            let top = middle + (i as f32 * 4.0 - middle) * scale;
                            let at = bounds.origin + point(px(0.0), px(top * unit));
                            let size = size(px(width * unit), px(2.5 * scale * unit));
                            window.paint_quad(
                                fill(Bounds::new(at, size), if i == 3 { last } else { line })
                                    .corner_radii(px(2.0 * unit)),
                            );
                        }
                    },
                )
                .size_full(),
            )
        },
    )
}
