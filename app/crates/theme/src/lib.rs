//! The theme: colour tokens, the scheme and work mode in force, fonts and the
//! zoom every size follows.

pub mod motion;
mod tokens;

use std::{borrow::Cow, ops::Deref, time::Instant};

use gpui::{
    App, BoxShadow, Global, Hsla, Rems, SharedString, Styled, Subscription, Window,
    WindowAppearance, px, rems,
};

use motion::ColorFade;
pub use tokens::{Shadow, Tokens, fade, hex, rgba};

pub const SANS: &str = "Poppins";
/// The 500 weight registers as a family of its own. Asking for weight 500 of
/// [`SANS`] silently gives 400.
pub const SANS_MEDIUM: &str = "Poppins Medium";

/// The monospace stack, first installed wins.
const MONO_STACK: [&str; 2] = ["SF Mono", "Menlo"];

pub const FONT_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Poppins-400.ttf");
pub const FONT_MEDIUM: &[u8] = include_bytes!("../../../assets/fonts/Poppins-500.ttf");

/// The base font size in CSS pixels.
pub const FONT_SIZE: f32 = 14.0;
pub const LINE_HEIGHT: f32 = 1.5;
/// One Tailwind spacing step, a quarter of the root font size.
pub const STEP: f32 = 3.5;

const REM: f32 = 16.0;
const ZOOM_MIN: f32 = 0.5;
const ZOOM_MAX: f32 = 3.0;

/// A length given in CSS pixels, scaled by the window's zoom. Every size in the
/// interface goes through this or [`zoomed`].
pub fn u(css_px: f32) -> Rems {
    rems(css_px / REM)
}

/// A CSS length in window pixels, for painting, shadows and arithmetic.
pub fn zoomed(css_px: f32, cx: &App) -> gpui::Pixels {
    px(css_px * cx.theme().zoom)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SchemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl SchemePref {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// The stored form.
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

pub struct Theme {
    tokens: Tokens,
    pref: SchemePref,
    system_dark: bool,
    plan_mode: bool,
    zoom: f32,
    mono: SharedString,
    glow: [ColorFade; 2],
    brace: ColorFade,
}

impl Global for Theme {}

impl Deref for Theme {
    type Target = Tokens;

    fn deref(&self) -> &Tokens {
        &self.tokens
    }
}

impl Theme {
    fn new(mono: SharedString) -> Self {
        let tokens = Tokens::new(false, false);
        Self {
            tokens,
            pref: SchemePref::System,
            system_dark: false,
            plan_mode: false,
            zoom: 1.0,
            mono,
            glow: [
                ColorFade::still(tokens.mode_glow_1),
                ColorFade::still(tokens.mode_glow_2),
            ],
            brace: ColorFade::still(tokens.mode_brace),
        }
    }

    pub fn pref(&self) -> SchemePref {
        self.pref
    }

    pub fn is_dark(&self) -> bool {
        self.pref.is_dark(self.system_dark)
    }

    pub fn is_plan(&self) -> bool {
        self.plan_mode
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn mono(&self) -> SharedString {
        self.mono.clone()
    }

    /// The two glow colours at `now`, which fade when the mode or scheme changes.
    pub fn glow(&self, now: Instant) -> (Hsla, Hsla) {
        (self.glow[0].value(now), self.glow[1].value(now))
    }

    /// The colour of the empty screen's brace at `now`.
    pub fn brace_at(&self, now: Instant) -> Hsla {
        self.brace.value(now)
    }

    /// Whether a colour is still moving, so the caller asks for another frame.
    pub fn fading(&self, now: Instant) -> bool {
        !self.glow[0].done(now) || !self.brace.done(now)
    }

    fn resolve(&mut self, reduce_motion: bool, now: Instant) {
        self.tokens = Tokens::new(self.is_dark(), self.plan_mode);
        let time = |d| {
            if reduce_motion { Default::default() } else { d }
        };
        self.glow[0].retarget(self.tokens.mode_glow_1, time(motion::GLOW_FADE), now);
        self.glow[1].retarget(self.tokens.mode_glow_2, time(motion::GLOW_FADE), now);
        self.brace
            .retarget(self.tokens.mode_brace, time(motion::BRACE_COLOR), now);
    }

    /// A box shadow at the window's zoom. GPUI takes the Gaussian's deviation
    /// where CSS takes twice that.
    pub fn box_shadow(&self, shadow: Shadow) -> Vec<BoxShadow> {
        let at = |v: f32| px(v * self.zoom);
        vec![
            BoxShadow::new(at(shadow.x), at(shadow.y), shadow.color)
                .blur_radius(at(shadow.blur / 2.0))
                .spread_radius(at(shadow.spread)),
        ]
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

/// The text families, as style methods.
pub trait FontExt: Styled + Sized {
    fn sans(self) -> Self {
        self.font_family(SANS)
    }

    /// The 500 weight, for headings, buttons and the wordmark.
    fn medium(self) -> Self {
        self.font_family(SANS_MEDIUM)
    }

    fn mono(self, cx: &App) -> Self {
        self.font_family(cx.theme().mono())
    }
}

impl<T: Styled> FontExt for T {}

/// Registers the bundled fonts and the theme. Call once before any window opens.
pub fn init(cx: &mut App) -> anyhow::Result<()> {
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(FONT_REGULAR),
        Cow::Borrowed(FONT_MEDIUM),
    ])?;
    let installed = cx.text_system().all_font_names();
    let mono = MONO_STACK
        .into_iter()
        .find(|name| installed.iter().any(|f| f == name))
        .unwrap_or("Menlo");
    cx.set_global(Theme::new(mono.into()));
    Ok(())
}

fn update(cx: &mut App, change: impl FnOnce(&mut Theme)) {
    let reduce = cx.reduce_motion();
    // The app's clock, which a capture or test moves by hand.
    let now = cx.background_executor().now();
    let theme = cx.global_mut::<Theme>();
    change(theme);
    theme.resolve(reduce, now);
    cx.refresh_windows();
}

pub fn set_pref(cx: &mut App, pref: SchemePref) {
    update(cx, |t| t.pref = pref);
}

pub fn set_system_dark(cx: &mut App, dark: bool) {
    update(cx, |t| t.system_dark = dark);
}

pub fn set_plan(cx: &mut App, plan: bool) {
    update(cx, |t| t.plan_mode = plan);
}

/// Sets the factor every [`u`] and [`zoomed`] size follows.
pub fn set_zoom(cx: &mut App, zoom: f32) {
    update(cx, |t| t.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX));
}

/// Applies the zoom to a window. A root view calls this as it renders.
pub fn apply_zoom(window: &mut Window, cx: &App) {
    window.set_rem_size(px(REM * cx.theme().zoom));
}

fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Takes the system's appearance from a window and follows its changes. Keep
/// the subscription for as long as the window is open.
pub fn follow_system(window: &mut Window, cx: &mut App) -> Subscription {
    set_system_dark(cx, is_dark(window.appearance()));
    window.observe_window_appearance(|window, cx| {
        set_system_dark(cx, is_dark(window.appearance()));
    })
}

#[cfg(test)]
mod tests;
