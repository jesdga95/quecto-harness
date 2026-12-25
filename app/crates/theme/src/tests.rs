use std::time::Instant;

use gpui::{Hsla, Rgba};

use super::{motion::*, *};

fn channels(color: Hsla) -> (u8, u8, u8, f32) {
    let c = Rgba::from(color);
    let byte = |v: f32| (v * 255.0).round() as u8;
    (byte(c.r), byte(c.g), byte(c.b), c.a)
}

#[test]
fn bezier_matches_css_at_known_points() {
    assert!((EASE.at(0.5) - 0.8024).abs() < 0.001);
    assert!((EASE_IN_OUT.at(0.5) - 0.5).abs() < 0.001);
    assert_eq!(EASE.at(0.0), 0.0);
    assert_eq!(EASE.at(1.0), 1.0);
}

#[test]
fn a_retargeted_fade_starts_from_the_colour_on_screen() {
    let start = Instant::now();
    let mut f = ColorFade::still(hex(0x000000));
    f.retarget(hex(0xffffff), GLOW_FADE, start);
    let half = start + GLOW_FADE / 2;
    let seen = f.value(half);
    f.retarget(hex(0x000000), GLOW_FADE, half);
    assert_eq!(channels(f.value(half)), channels(seen));
    assert!(f.done(half + GLOW_FADE));
}

#[test]
fn scheme_choice() {
    assert!(SchemePref::System.is_dark(true));
    assert!(!SchemePref::Light.is_dark(true));
    assert!(SchemePref::Dark.is_dark(false));
    for p in SchemePref::ALL {
        assert_eq!(SchemePref::from_name(p.name()), p);
    }
}

#[gpui::test]
fn mode_fades_the_glow(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Theme::new("Menlo".into()));
        set_plan(cx, true);
        let now = cx.background_executor().now();
        let t = cx.theme();
        assert!(t.fading(now));
        assert_eq!(t.mode, t.plan);
        let (first, _) = t.glow(now + GLOW_FADE);
        assert_eq!(channels(first), channels(t.glow_p1));
    });
}
