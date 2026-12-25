//! The empty screen: the project as the title beside one tall brace, the
//! composer, and the keys.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, AnyView, App, Context, ElementId, InteractiveElement,
    IntoElement, ParentElement, PathBuilder, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, point,
    prelude::FluentBuilder, px,
};
use state::Store;
use theme::motion::{BRACE_IN, EASE_BRACE, EASE_RISE, RISE};
use theme::{ActiveTheme, FontExt, u, zoomed};
use ui::{Icon, MenuRow, Popover, focus_ring, focus_visible, key_cap};

use state::format::short_path;

pub struct Hero {
    store: Store,
    composer: Option<AnyView>,
    picking: bool,
    /// Which appearance this is, so the entrance plays again on each.
    appearance: usize,
    _subscriptions: Vec<Subscription>,
}

impl Hero {
    pub fn new(
        store: Store,
        composer: Option<AnyView>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![cx.observe(&store.app, |_, _, cx| cx.notify())];
        Self {
            store,
            composer,
            picking: false,
            appearance: 0,
            _subscriptions: subscriptions,
        }
    }

    /// Plays the entrance again, as the screen comes back.
    pub fn enter(&mut self, cx: &mut Context<Self>) {
        self.appearance += 1;
        self.picking = false;
        cx.notify();
    }

    fn rise(&self, order: u32, block: gpui::Div, cx: &App) -> AnyElement {
        if cx.reduce_motion() {
            return block.into_any_element();
        }
        let delay = Duration::from_millis(60 * u64::from(order));
        let total = RISE + delay;
        let lead = delay.as_secs_f32() / total.as_secs_f32();
        block
            .relative()
            .with_animation(
                ElementId::named_usize("rise", self.appearance * 3 + order as usize),
                Animation::new(total),
                move |block, progress| {
                    let t = EASE_RISE.at(((progress - lead) / (1.0 - lead)).clamp(0.0, 1.0));
                    block.top(u(8.0 * (1.0 - t))).group_opacity(t)
                },
            )
            .into_any_element()
    }

    fn title(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focus = window
            .use_keyed_state("hero-title-focus", cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let ringed = focus_visible(&focus, window);
        let app = self.store.app.read(cx);
        let name: SharedString = app
            .projects
            .iter()
            .find(|p| p.path == app.project_path)
            .map_or("Choose a project".into(), |p| p.name.clone().into());
        let (projects, current) = (app.projects.clone(), app.project_path.clone());
        let tracking = zoomed(-1.2, cx);
        let t = cx.theme();
        let (ink, ink_2, muted, wash, accent) = (t.text, t.text_2, t.muted, t.wash, t.accent);
        let picking = self.picking;
        let button = div()
            .id("hero-title")
            .debug_selector(|| "empty.project".into())
            .group("hero-title")
            .relative()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(u(10.0))
            .max_w_full()
            .medium()
            .text_size(u(40.0))
            .line_height(u(44.0))
            .letter_spacing(tracking)
            .text_color(ink)
            .text_center()
            .cursor_pointer()
            .track_focus(&focus)
            .child(div().flex_shrink(1.0).min_w(px(0.0)).child(name))
            .child(
                div()
                    .flex()
                    // A name that wraps takes some of the caret's room, down
                    // to the icon.
                    .flex_shrink(1.0)
                    .min_w(u(16.0))
                    .items_center()
                    .justify_center()
                    .w(u(30.0))
                    .h(u(30.0))
                    .mt(u(4.0))
                    .rounded(u(9.0))
                    .text_color(if picking { ink } else { muted })
                    .when(picking, |d| d.bg(wash))
                    .group_hover("hero-title", move |s| s.bg(wash).text_color(ink))
                    .child(Icon::CaretDown.size(16.0)),
            )
            .when(ringed, |d| d.child(focus_ring(accent, 3.0, 0.0)))
            .on_click(cx.listener(|h, _, _, cx| {
                h.picking = !h.picking;
                cx.notify();
            }));
        let view = cx.entity();
        let rows = projects.into_iter().map(|project| {
            let (view, path) = (view.clone(), project.path.clone());
            let selector = format!("popover.item:{path}");
            MenuRow::new(
                SharedString::from(project.path.clone()),
                project.name.clone(),
            )
            .selector(selector)
            .hint(project.path.clone())
            .clip_hint()
            .checked(project.path == current)
            .on_click(move |_, _, cx| {
                view.update(cx, |h, cx| {
                    h.picking = false;
                    // The composer is only aimed at it. Opening its first
                    // conversation would leave the empty screen.
                    h.store.select_project(&path, false, cx);
                    cx.notify();
                })
            })
        });
        let add = view.clone();
        let close = view.clone();
        div()
            .w_full()
            .child(
                Popover::new("hero-projects", div().flex().w_full().child(button))
                    .open(picking)
                    .width(280.0)
                    .on_close(move |_, cx| {
                        close.update(cx, |h, cx| {
                            h.picking = false;
                            cx.notify();
                        })
                    })
                    .children(rows)
                    .child(
                        MenuRow::new("add-project", "Add project")
                            .selector("popover.item:add_project")
                            .icon(Icon::FolderPlus)
                            .ink(ink_2)
                            .on_click(move |_, _, cx| {
                                add.update(cx, |h, cx| {
                                    h.picking = false;
                                    h.store.pick_and_add_project(cx);
                                    cx.notify();
                                })
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// The two halves of an opening brace `height` tall, each from its point to
/// its end, as points to join.
fn brace(height: f32) -> [Vec<(f32, f32)>; 2] {
    const K: f32 = 1.05;
    const STROKE: f32 = 4.0;
    let (w, c, a) = (6.0 * K, 7.8 * K, 3.3 * K);
    let (xb, xm, xe) = (STROKE / 2.0, STROKE / 2.0 + w, STROKE / 2.0 + 2.0 * w);
    let (yt, ym, yb) = (STROKE / 2.0, height / 2.0, height - STROKE / 2.0);
    let half = |end: f32, dir: f32| {
        let mut points = Vec::with_capacity(34);
        let mut curve = |from: (f32, f32), p: (f32, f32), q: (f32, f32), to: (f32, f32)| {
            for i in 0..=16 {
                let t = i as f32 / 16.0;
                let s = 1.0 - t;
                let at = |a: f32, b: f32, c: f32, d: f32| {
                    s * s * s * a + 3.0 * s * s * t * b + 3.0 * s * t * t * c + t * t * t * d
                };
                points.push((at(from.0, p.0, q.0, to.0), at(from.1, p.1, q.1, to.1)));
            }
        };
        curve((xb, ym), (xb, ym), (xm, ym + dir * a), (xm, ym + dir * c));
        curve(
            (xm, end - dir * c),
            (xm, end - dir * a),
            (xm, end),
            (xe, end),
        );
        points
    };
    [half(yt, -1.0), half(yb, 1.0)]
}

/// The first `share` of a line, by length.
fn part(points: &[(f32, f32)], share: f32) -> Vec<(f32, f32)> {
    let length = |w: &[(f32, f32)]| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
    let mut left = points.windows(2).map(length).sum::<f32>() * share;
    let mut out = vec![points[0]];
    for pair in points.windows(2) {
        let l = length(pair);
        if left <= 0.0 {
            break;
        }
        let t = if l > left { left / l } else { 1.0 };
        out.push((
            pair[0].0 + (pair[1].0 - pair[0].0) * t,
            pair[0].1 + (pair[1].1 - pair[0].1) * t,
        ));
        left -= l;
    }
    out
}

fn paint_brace(
    origin: Point<Pixels>,
    zoom: f32,
    height: f32,
    drawn: f32,
    alpha: f32,
    window: &mut Window,
    cx: &App,
) {
    let mut color = cx.theme().brace_at(cx.background_executor().now());
    color.a *= alpha;
    let width = px(4.0 * zoom);
    let at = |p: (f32, f32)| origin + point(px(p.0 * zoom), px(p.1 * zoom));
    for half in brace(height) {
        let points = part(&half, drawn);
        if points.len() < 2 {
            continue;
        }
        let mut path = PathBuilder::stroke(width);
        path.move_to(at(points[0]));
        for p in &points[1..] {
            path.line_to(at(*p));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        for end in [points[0], points[points.len() - 1]] {
            let cap = gpui::Bounds::centered_at(at(end), gpui::size(width, width));
            window.paint_quad(gpui::fill(cap, color).corner_radii(width / 2.0));
        }
    }
}

impl Hero {
    /// The brace fills the height of the title block, drawn out from its point.
    fn brace(&self, cx: &App) -> AnyElement {
        let shape = |drawn: f32, alpha: f32| {
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let zoom = cx.theme().zoom();
                    if cx.theme().fading(cx.background_executor().now()) {
                        window.request_animation_frame();
                    }
                    let height = (f32::from(bounds.size.height) / zoom).round();
                    paint_brace(bounds.origin, zoom, height, drawn, alpha, window, cx);
                },
            )
            .size_full()
        };
        let frame = div()
            .absolute()
            .top(u(7.0))
            .bottom(u(3.0))
            .left_0()
            .w(u(17.0));
        if cx.reduce_motion() {
            return frame.child(shape(1.0, 1.0)).into_any_element();
        }
        frame
            .with_animation(
                ElementId::named_usize("brace", self.appearance),
                Animation::new(BRACE_IN),
                move |frame, progress| {
                    // Each keyframe interval takes the whole easing curve.
                    let alpha = EASE_BRACE.at((progress / 0.1).min(1.0));
                    frame.child(shape(EASE_BRACE.at(progress), alpha))
                },
            )
            .into_any_element()
    }
}

fn keys(cx: &App) -> gpui::Div {
    let t = cx.theme();
    let muted = t.muted;
    let hint = move |caps: &[&'static str], what: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(u(6.0))
            .children(
                caps.iter()
                    .enumerate()
                    .map(|(i, c)| key_cap(c, cx).when(i > 0, |d| d.ml(u(-2.0)))),
            )
            .child(what)
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_x(u(20.0))
        .gap_y(u(6.0))
        .mt(u(16.0))
        .text_size(u(12.0))
        .line_height(u(18.0))
        .text_color(muted)
        .child(hint(&["Enter"], "Send"))
        .child(hint(&["Shift", "Enter"], "New line"))
        .child(hint(&["Shift", "Tab"], "Switch mode"))
        .child(hint(&["@"], "Quote a file"))
}

impl Render for Hero {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.title(window, cx);
        let brace = self.brace(cx);
        let path = self.store.app.read(cx).project_path.clone();
        let muted = cx.theme().muted;
        let project = div()
            .relative()
            .flex()
            .flex_col()
            .items_start()
            .pl(u(32.0))
            .child(brace)
            .child(title)
            .when(!path.is_empty(), |d| {
                d.child(
                    div()
                        .mt(u(6.0))
                        .mono(cx)
                        .text_size(u(12.5))
                        .line_height(u(18.75))
                        .text_color(muted)
                        .child(short_path(&path)),
                )
            });
        let composer = div().mt(u(24.5)).children(self.composer.clone());
        let below = window.viewport_size().height * 0.05;
        let column = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(u(820.0))
            .child(self.rise(0, project, cx))
            .child(self.rise(1, composer, cx))
            .child(self.rise(2, keys(cx), cx));
        div()
            .debug_selector(|| "empty.root".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px(u(24.0))
            .pb(below)
            .child(column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brace_runs_from_its_point_to_its_ends() {
        let [upper, lower] = brace(100.0);
        assert_eq!(upper[0], (2.0, 50.0));
        assert_eq!(lower[0], (2.0, 50.0));
        assert!((upper.last().unwrap().1 - 2.0).abs() < 0.001);
        assert!((lower.last().unwrap().1 - 98.0).abs() < 0.001);
    }

    #[test]
    fn part_of_a_line_is_measured_by_length() {
        let line = [(0.0, 0.0), (10.0, 0.0), (10.0, 30.0)];
        assert_eq!(
            part(&line, 0.5),
            vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]
        );
        assert_eq!(part(&line, 1.0).len(), 3);
    }
}
