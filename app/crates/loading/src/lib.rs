//! What the window shows until the server's state has arrived: the logo opening over the
//! page's light. The page then fades in over it.

mod posed;

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use glow::Glow;
use gpui::{
    App, Context, Entity, Global, GroupAnimation, GroupPose, IntoElement, Render, Task, Window,
    div, point, prelude::*, px, relative,
};
use posed::Posed;
use theme::{
    ActiveTheme as _, FontExt as _, LINE_HEIGHT,
    motion::{Bezier, EASE_OUT},
    u, zoomed,
};
use ui::{WindowDrag as _, logo, tracked};

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// How often a pose is asked for while nothing else draws.
const FRAME: Duration = ms(16);
/// A wait longer than this says what is being waited for.
const SLOW: Duration = ms(1500);
/// How long [`Loading::leave`] needs, with room for a slow first frame of the page.
pub const LEAVING: Duration = ms(700);

const MARK: f32 = 64.;
const NAME: f32 = 17.;
/// How far each brace starts from its place, in the mark's own units of 104.
const CLOSED: f32 = 5.;
const EASE_OPEN: Bezier = Bezier(0.16, 1., 0.3, 1.);

/// The one being shown. The server and then its state are waited for by two different
/// screens, and the animation goes on from one to the other.
struct Current(Entity<Loading>);

impl Global for Current {}

/// The loading screen being shown, or a new one.
pub fn current(cx: &mut App) -> Entity<Loading> {
    if let Some(current) = cx.try_global::<Current>() {
        return current.0.clone();
    }
    let loading = cx.new(Loading::new);
    cx.set_global(Current(loading.clone()));
    loading
}

/// When each part started, on the clock the poses are given. Set by the first pose, so
/// a slow frame delays an animation rather than cutting its start.
#[derive(Default)]
struct Times {
    began: Option<Duration>,
    said: Option<Duration>,
    leaving: bool,
    left: Option<Duration>,
}

/// The share of `length` that has passed since `start` and `delay`.
fn share(now: Duration, start: Duration, delay: Duration, length: Duration) -> f32 {
    let passed = now.saturating_sub(start).saturating_sub(delay);
    (passed.as_secs_f32() / length.as_secs_f32()).min(1.)
}

impl Times {
    fn since_began(&mut self, now: Duration, delay: Duration, length: Duration) -> f32 {
        share(now, *self.began.get_or_insert(now), delay, length)
    }

    /// What is left of the logo, name and text.
    fn remaining(&mut self, now: Duration) -> f32 {
        if !self.leaving {
            return 1.;
        }
        let left = *self.left.get_or_insert(now);
        1. - EASE_OUT.at(share(now, left, ms(0), ms(160)))
    }

    fn plate(&mut self, now: Duration) -> f32 {
        EASE_OUT.at(self.since_began(now, ms(0), ms(350))) * self.remaining(now)
    }

    fn name(&mut self, now: Duration) -> f32 {
        EASE_OUT.at(self.since_began(now, ms(120), ms(500))) * self.remaining(now)
    }

    fn text(&mut self, now: Duration) -> f32 {
        let said = *self.said.get_or_insert(now);
        EASE_OUT.at(share(now, said, ms(0), ms(400))) * self.remaining(now)
    }

    /// How far the braces still have to open.
    fn closed(&mut self, now: Duration) -> f32 {
        1. - EASE_OPEN.at(self.since_began(now, ms(60), ms(700)))
    }

    fn page(&mut self, now: Duration) -> f32 {
        let left = *self.left.get_or_insert(now);
        EASE_OUT.at(share(now, left, ms(120), ms(380)))
    }
}

pub struct Loading {
    times: Arc<Mutex<Times>>,
    glow: Entity<Glow>,
    slow: bool,
    quiet: bool,
    leaving: bool,
    _slow: Task<()>,
}

impl Loading {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            times: Arc::default(),
            glow: cx.new(Glow::gathering),
            slow: false,
            quiet: false,
            leaving: false,
            _slow: cx.spawn(async |loading, cx| {
                cx.background_executor().timer(SLOW).await;
                let _ = loading.update(cx, |loading, cx| {
                    loading.slow = true;
                    cx.notify();
                });
            }),
        }
    }

    /// Says nothing more, for a wait that has failed.
    pub fn hush(&mut self, cx: &mut Context<Self>) {
        if !self.quiet {
            self.quiet = true;
            cx.notify();
        }
    }

    /// Starts giving way to the page, which is drawn through [`Self::reveal`] for as long
    /// as [`LEAVING`]. The next wait gets a loading screen of its own.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.leaving = true;
        self.lock().leaving = true;
        if cx.has_global::<Current>() {
            cx.remove_global::<Current>();
        }
        cx.notify();
    }

    /// The page, fading in.
    pub fn reveal(&self, page: impl IntoElement) -> impl IntoElement {
        self.fade(page, Times::page)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Times> {
        self.times.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn posed(
        &self,
        child: impl IntoElement,
        pose: impl Fn(&mut Times, Duration) -> GroupPose + Send + Sync + 'static,
    ) -> Posed {
        let times = self.times.clone();
        Posed::new(
            child,
            GroupAnimation::new(FRAME, move |now| {
                pose(
                    &mut times.lock().unwrap_or_else(PoisonError::into_inner),
                    now,
                )
            }),
        )
    }

    fn fade(&self, child: impl IntoElement, opacity: fn(&mut Times, Duration) -> f32) -> Posed {
        self.posed(child, move |times, now| GroupPose {
            opacity: opacity(times, now),
            ..GroupPose::default()
        })
    }

    fn mark(&self, cx: &App) -> impl IntoElement {
        let reach = zoomed(CLOSED * MARK / 104., cx);
        let [left, right] = logo::halves(MARK);
        let slide = |half, way: f32| {
            self.posed(half, move |times, now| GroupPose {
                translate: point(reach * way * times.closed(now), px(0.)),
                ..GroupPose::default()
            })
        };
        let plate = logo::plate(MARK)
            .relative()
            .child(slide(left, 1.))
            .child(slide(right, -1.));
        self.fade(plate, Times::plate)
    }
}

impl Render for Loading {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (page, ink, muted) = (t.page, t.text, t.muted);
        let name = div()
            .mt(u(20.))
            .medium()
            .text_size(u(NAME))
            .line_height(u(NAME * LINE_HEIGHT))
            .text_color(ink)
            // The tracking after the last letter comes back off.
            .mr(u(-0.18 * NAME))
            .child(tracked("QUECTO", NAME, 0.18, cx));
        let text = div()
            .debug_selector(|| "app.loading.text".into())
            .mt(u(12.))
            .text_size(u(13.5))
            .line_height(u(20.))
            .text_color(muted)
            .child("Starting the server");
        div()
            .debug_selector(|| "app.loading".into())
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(page)
            .child(self.glow.clone())
            .child(
                div()
                    .absolute()
                    .top(relative(0.5))
                    .left_0()
                    .right_0()
                    .mt(u(-78.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(self.mark(cx))
                    .child(self.fade(name, Times::name))
                    .when(self.slow && !self.quiet, |d| {
                        d.child(self.fade(text, Times::text))
                    }),
            )
            // Under the page, a press belongs to the page.
            .when(!self.leaving, |d| d.window_drag())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_takes_over_from_wherever_the_entrance_is() {
        let mut times = Times::default();
        assert_eq!((times.plate(ms(5000)), times.closed(ms(5000))), (0., 1.));
        let half = times.plate(ms(5150));
        assert!(half > 0. && half < 1.);
        times.leaving = true;
        assert_eq!(times.page(ms(5150)), 0.);
        assert!(times.plate(ms(5250)) < half);
        assert_eq!(times.plate(ms(5310)), 0.);
        assert_eq!(times.page(ms(5650)), 1.);
    }

    #[gpui::test]
    fn one_wait_has_one_loading_screen(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            theme::init(cx).unwrap();
            let first = current(cx);
            assert_eq!(current(cx), first);
            first.update(cx, |l, cx| l.leave(cx));
            assert_ne!(current(cx), first);
        });
    }
}
