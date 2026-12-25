//! The light along the bottom of the page: a band faded at both ends and a blurred pool
//! over it. Both drift slowly and lean toward the pointer. They hold still under reduced
//! motion and once the window has been inactive for a while; a covered window draws
//! nothing.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use gpui::{
    Bounds, Context, DispatchPhase, Edges, Gradient, GroupAnimation, GroupEffects, GroupPose, Hsla,
    IntoElement, MouseMoveEvent, Pixels, Render, Subscription, Task, Window, canvas, point,
    prelude::*, px, size,
};
use theme::{
    ActiveTheme as _, Theme,
    motion::{EASE_IN_OUT, EASE_OUT, GATHER_BAND, GATHER_POOL, GLOW_BAND, GLOW_POOL},
};

/// How often the drift asks for a new frame: 24 a second, with room for timer jitter.
/// Other work in the window is not held to it.
const FRAME: Duration = Duration::from_millis(40);
/// The same while it gathers, when it moves faster.
const GATHER_FRAME: Duration = Duration::from_millis(16);
/// How long it takes to gather, how strong it gets and how far it rises, in pixels.
const GATHER: Duration = Duration::from_millis(1400);
const GATHERED: f32 = 0.7;
const GATHER_RISE: f32 = 28.;
/// How long the window is inactive before the glow holds still.
const REST_AFTER: Duration = Duration::from_secs(10);
const BLUR: f32 = 56.;
/// The share of the remaining distance the lean covers in a sixtieth of a second.
const LEAN_STEP: f32 = 0.06;

/// Put this under the page's content. It fills its parent and takes no input.
pub struct Glow {
    motion: Arc<Mutex<Motion>>,
    resting: bool,
    held: bool,
    /// When it began to gather, on the clock the poses are given.
    gathering: Option<Arc<Mutex<Option<Duration>>>>,
    rest_timer: Option<Task<()>>,
    activation: Option<Subscription>,
    _theme: Subscription,
}

impl Glow {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            motion: Arc::default(),
            resting: false,
            held: false,
            gathering: None,
            rest_timer: None,
            activation: None,
            _theme: cx.observe_global::<Theme>(|_, cx| cx.notify()),
        }
    }

    /// The glow of a page still to come: it fades in from below and sways.
    pub fn gathering(cx: &mut Context<Self>) -> Self {
        Self {
            gathering: Some(Arc::default()),
            ..Self::new(cx)
        }
    }

    /// Holds the glow still at this point of its drift, for a capture to compare.
    pub fn hold_at(&mut self, at: Duration, cx: &mut Context<Self>) {
        self.held = true;
        let mut motion = lock(&self.motion);
        motion.seen = at;
        motion.rested = Duration::ZERO;
        drop(motion);
        cx.notify();
    }

    fn activation_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            self.rest_timer = None;
            if std::mem::take(&mut self.resting) {
                cx.notify();
            }
        } else {
            self.rest_timer = Some(cx.spawn(async move |glow, cx| {
                cx.background_executor().timer(REST_AFTER).await;
                glow.update(cx, |glow, cx| {
                    glow.resting = true;
                    lock(&glow.motion).rest();
                    cx.notify();
                })
                .ok();
            }));
        }
    }
}

impl Render for Glow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.activation.is_none() {
            self.activation = Some(cx.observe_window_activation(window, Self::activation_changed));
            self.activation_changed(window, cx);
        }
        let motion = self.motion.clone();
        let resting = self.resting || self.held;
        let gathering = self.gathering.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let now = cx.background_executor().now();
                let theme = cx.theme();
                let colors = theme.glow(now);
                if theme.fading(now) {
                    window.request_animation_frame();
                }
                let movement = if let Some(began) = &gathering {
                    Movement::Gathering(began, cx.reduce_motion())
                } else if cx.reduce_motion() {
                    Movement::None
                } else if resting {
                    Movement::Held(&motion)
                } else {
                    follow_pointer(&motion, bounds, window);
                    Movement::Running(&motion)
                };
                let zoom = theme.zoom();
                paint_band(bounds, colors.0, &movement, window);
                paint_pool(bounds, colors.1, zoom, &movement, window);
            },
        )
        .absolute()
        .size_full()
    }
}

/// The glow's own clock, which stops while it rests, and where the lean has got to.
#[derive(Default)]
struct Motion {
    /// The app's clock when a pose was last asked for, and how much of it was rested.
    seen: Duration,
    rested: Duration,
    resting: bool,
    /// Where the glow is and where the pointer asks it to be, from the middle of the page.
    at: f32,
    target: f32,
}

impl Motion {
    fn rest(&mut self) {
        self.resting = true;
    }

    /// Moves to `elapsed` on the app's clock and gives the glow's own time.
    fn step(&mut self, elapsed: Duration) -> Duration {
        let passed = elapsed.saturating_sub(self.seen);
        self.seen = self.seen.max(elapsed);
        if std::mem::take(&mut self.resting) {
            self.rested += passed;
        } else {
            let share = 1. - (1. - LEAN_STEP).powf(passed.as_secs_f32() * 60.);
            self.at += (self.target - self.at) * share;
            if (self.target - self.at).abs() < 0.3 {
                self.at = self.target;
            }
        }
        self.time()
    }

    fn time(&self) -> Duration {
        self.seen.saturating_sub(self.rested)
    }
}

fn follow_pointer(motion: &Arc<Mutex<Motion>>, bounds: Bounds<Pixels>, window: &mut Window) {
    let motion = motion.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, _| {
        if phase == DispatchPhase::Capture {
            let middle = bounds.origin.x + bounds.size.width / 2.;
            lock(&motion).target = f32::from(event.position.x - middle);
        }
    });
}

fn lock(motion: &Mutex<Motion>) -> std::sync::MutexGuard<'_, Motion> {
    motion.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How far a CSS `ease-in-out infinite alternate` animation is from its start.
fn swing(elapsed: Duration, one_way: Duration) -> f32 {
    let way = (elapsed.as_secs_f64() / one_way.as_secs_f64()) % 2.;
    let forward = if way > 1. { 2. - way } else { way };
    EASE_IN_OUT.at(forward as f32)
}

fn between(from: f32, to: f32, at: f32) -> f32 {
    from + (to - from) * at
}

/// The band's drift for a band this wide, scaled about the middle of its bottom edge.
fn band_pose(elapsed: Duration, width: Pixels) -> GroupPose {
    let at = swing(elapsed, GLOW_BAND);
    GroupPose {
        translate: point(width * between(-0.05, 0.05, at), px(0.)),
        scale: size(1., between(0.9, 1.08, at)),
        opacity: between(0.75, 1., at),
        ..GroupPose::default()
    }
}

fn pool_pose(elapsed: Duration, width: Pixels) -> GroupPose {
    let at = swing(elapsed, GLOW_POOL);
    GroupPose {
        translate: point(width * between(-0.18, 0.12, at), px(0.)),
        opacity: between(0.6, 1., at),
        ..GroupPose::default()
    }
}

/// The entrance, and a sway that starts and ends each round at rest.
fn gather_pose(passed: Duration, one_way: Duration, x: f32, y: f32, grow: f32) -> GroupPose {
    let at = swing(passed, one_way);
    let here = EASE_OUT.at(passed.as_secs_f32() / GATHER.as_secs_f32());
    GroupPose {
        translate: point(px(x * at), px(y * at + GATHER_RISE * (1. - here))),
        scale: size(1. + grow * at, 1. + grow * at),
        opacity: GATHERED * here,
        ..GroupPose::default()
    }
}

/// It stands on the page's bottom edge, so it grows where the pool rises.
fn band_gathers(passed: Duration) -> GroupPose {
    gather_pose(passed, GATHER_BAND, 90., 0., 0.06)
}

fn pool_gathers(passed: Duration) -> GroupPose {
    gather_pose(passed, GATHER_POOL, -80., -20., 0.05)
}

/// How one of the two layers moves.
struct Layer {
    /// The share of the lean it carries.
    share: f32,
    drift: fn(Duration, Pixels) -> GroupPose,
    gather: fn(Duration) -> GroupPose,
}

const BAND: Layer = Layer {
    share: 0.35,
    drift: band_pose,
    gather: band_gathers,
};
const POOL: Layer = Layer {
    share: 0.7,
    drift: pool_pose,
    gather: pool_gathers,
};

enum Movement<'a> {
    None,
    Held(&'a Mutex<Motion>),
    Running(&'a Arc<Mutex<Motion>>),
    /// Since when, and whether it is shown gathered and still.
    Gathering(&'a Arc<Mutex<Option<Duration>>>, bool),
}

impl Movement<'_> {
    /// Poses a layer: once while held, over time while running or gathering.
    fn apply(&self, effects: &mut GroupEffects, layer: &Layer, width: Pixels) {
        let (share, pose, gather) = (layer.share, layer.drift, layer.gather);
        match self {
            Movement::Gathering(_, true) => effects.opacity = GATHERED,
            Movement::Gathering(began, false) => {
                let began = Arc::clone(began);
                effects.animation = Some(GroupAnimation::new(GATHER_FRAME, move |elapsed| {
                    let mut began = began.lock().unwrap_or_else(PoisonError::into_inner);
                    gather(elapsed.saturating_sub(*began.get_or_insert(elapsed)))
                }));
            }
            Movement::None => {}
            Movement::Held(motion) => {
                let motion = lock(motion);
                let pose = pose(motion.time(), width);
                effects.translate = pose.translate + point(px(motion.at * share), px(0.));
                effects.scale = pose.scale;
                effects.opacity = pose.opacity;
            }
            Movement::Running(motion) => {
                let motion = Arc::clone(motion);
                effects.animation = Some(GroupAnimation::new(FRAME, move |elapsed| {
                    let mut motion = lock(&motion);
                    let mut pose = pose(motion.step(elapsed), width);
                    pose.translate.x += px(motion.at * share);
                    pose
                }));
            }
        }
    }
}

fn key(layer: &str, color: Hsla) -> u64 {
    let mut hasher = DefaultHasher::new();
    layer.hash(&mut hasher);
    for part in [color.h, color.s, color.l, color.a] {
        part.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

fn part(bounds: Bounds<Pixels>, x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(
        bounds.origin + point(bounds.size.width * x, bounds.size.height * y),
        size(bounds.size.width * width, bounds.size.height * height),
    )
}

fn paint_band(page: Bounds<Pixels>, color: Hsla, movement: &Movement, window: &mut Window) {
    let bounds = part(page, -0.15, 0.42, 1.3, 0.58);
    let side = bounds.size.width * 0.28;
    let gradient = Gradient::linear(
        0.,
        [
            (0., color),
            (0.22, color.opacity(0.55)),
            (0.55, color.opacity(0.18)),
            (1., color.opacity(0.)),
        ],
    );
    let mut effects = GroupEffects {
        origin: point(0.5, 1.),
        fade: Edges {
            left: side,
            right: side,
            ..Edges::default()
        },
        cache_key: Some(key("band", color)),
        smooth: true,
        ..GroupEffects::default()
    };
    movement.apply(&mut effects, &BAND, bounds.size.width);
    window.paint_group(bounds, &effects, |window| {
        window.paint_gradient(bounds, Default::default(), &gradient)
    });
}

fn paint_pool(
    page: Bounds<Pixels>,
    color: Hsla,
    zoom: f32,
    movement: &Movement,
    window: &mut Window,
) {
    let bounds = part(page, 0.18, 0.74, 0.64, 0.44);
    let gradient = Gradient::radial(
        point(0.5, 0.5),
        size(0.5, 0.5),
        [
            (0., color),
            (0.55, color.opacity(0.4)),
            (1., color.opacity(0.)),
        ],
    );
    let mut effects = GroupEffects {
        blur: px(BLUR * zoom),
        cache_key: Some(key("pool", color)),
        ..GroupEffects::default()
    };
    movement.apply(&mut effects, &POOL, bounds.size.width);
    window.paint_group(bounds, &effects, |window| {
        window.paint_gradient(bounds, Default::default(), &gradient)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_band_swings_between_the_two_keyframes() {
        let width = px(1000.);
        let at = |seconds: f32| band_pose(Duration::from_secs_f32(seconds), width);
        assert_eq!((at(0.).translate.x, at(0.).opacity), (px(-50.), 0.75));
        assert_eq!(at(15.).translate.x, px(50.));
        assert_eq!(at(15.).scale.height, 1.08);
        assert!(at(7.5).translate.x.abs() < px(0.01));
        // The way back mirrors the way there.
        assert!((at(3.75).translate.x - at(26.25).translate.x).abs() < px(0.01));
        assert_eq!(at(30.).translate.x, px(-50.));
    }

    #[test]
    fn the_gathering_band_never_leaves_the_bottom_edge() {
        assert_eq!(band_gathers(Duration::ZERO).opacity, 0.);
        for tenth in 0..200 {
            let pose = band_gathers(Duration::from_millis(100 * tenth));
            assert!(pose.translate.y >= px(0.) && pose.scale.height >= 1.);
        }
    }

    #[test]
    fn the_lean_covers_the_same_ground_at_any_frame_rate() {
        let run = |frames: u32| {
            let mut motion = Motion {
                target: 100.,
                ..Motion::default()
            };
            for frame in 1..=frames {
                motion.step(Duration::from_secs(1) * frame / (frames * 2));
            }
            motion.at
        };
        assert!((run(15) - run(60)).abs() < 0.5);
    }

    #[test]
    fn resting_does_not_move_the_clock() {
        let seconds = Duration::from_secs;
        let mut motion = Motion::default();
        assert_eq!(motion.step(seconds(3)), seconds(3));
        motion.rest();
        assert_eq!(motion.step(seconds(100)), seconds(3));
        assert_eq!(motion.step(seconds(101)), seconds(4));
    }
}
