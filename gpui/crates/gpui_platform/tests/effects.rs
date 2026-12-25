//! Headless Metal render tests for groups, gradients and blurs.

#![cfg(target_os = "macos")]

mod support;

use gpui::{
    Edges, Gradient, InteractiveElement as _, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    PlatformInput, Window, black, div, point, prelude::*, px, rgb, rgba, size, white,
};
use std::{cell::Cell, f32::consts::PI, rc::Rc};
use support::*;

fn at(x: f32, y: f32, w: f32, h: f32) -> gpui::Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
}

fn gray(shot: &Shot, x: f32, y: f32) -> u8 {
    shot.at(x, y)[1]
}

#[track_caller]
fn assert_near(actual: u8, expected: u8, within: u8) {
    assert!(
        actual.abs_diff(expected) <= within,
        "got {actual}, expected {expected}"
    );
}

#[test]
fn rounded_clip_cuts_children_in_place() {
    let shot = shot(|_| {
        page()
            .child(
                at(20., 20., 100., 100.)
                    .rounded(px(30.))
                    .overflow_hidden()
                    .clip_rounded()
                    .child(div().size_full().bg(black())),
            )
            .into_any_element()
    });
    assert_eq!(gray(&shot, 22., 22.), 255);
    assert_eq!(gray(&shot, 118., 118.), 255);
    assert_eq!(gray(&shot, 70., 70.), 0);
    assert_eq!(gray(&shot, 22., 70.), 0);
}

#[test]
fn group_opacity_does_not_show_overlaps() {
    let shot = shot(|_| {
        page()
            .child(
                at(0., 0., 200., 100.)
                    .group_opacity(0.5)
                    .child(at(10., 10., 60., 60.).bg(black()))
                    .child(at(40., 10., 60., 60.).bg(black())),
            )
            .into_any_element()
    });
    assert_near(gray(&shot, 20., 40.), 127, 1);
    assert_near(gray(&shot, 55., 40.), 127, 1);
    assert_eq!(gray(&shot, 150., 40.), 255);
}

#[test]
fn nested_groups_multiply() {
    let shot = shot(|_| {
        page()
            .child(
                at(0., 0., 100., 100.).group_opacity(0.5).child(
                    at(10., 10., 60., 60.)
                        .group_opacity(0.5)
                        .child(div().size_full().bg(black())),
                ),
            )
            .into_any_element()
    });
    assert_near(gray(&shot, 40., 40.), 191, 2);
}

#[test]
fn transforms_move_pixels_and_hit_testing() {
    let clicks = Rc::new(Cell::new(0));
    let counter = clicks.clone();
    let mut cx = context();
    let (shot, window) = open(&mut cx, move |_| {
        let counter = counter.clone();
        page()
            .child(
                at(20., 20., 40., 40.)
                    .bg(black())
                    .transform_translate(px(50.), px(0.))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        counter.set(counter.get() + 1)
                    }),
            )
            .child(at(20., 100., 40., 40.).bg(black()).transform_scale(2.))
            .child(
                at(130., 100., 40., 40.)
                    .bg(black())
                    .transform_rotate(gpui::Radians(PI / 4.)),
            )
            .into_any_element()
    });
    assert_eq!(gray(&shot, 30., 40.), 255);
    assert_eq!(gray(&shot, 100., 40.), 0);
    // Scaled about its center to 80 by 80.
    assert_eq!(gray(&shot, 5., 85.), 0);
    assert_eq!(gray(&shot, 75., 155.), 0);
    // A square turned 45 degrees leaves its corners and reaches past its sides.
    assert_eq!(gray(&shot, 132., 102.), 255);
    assert_eq!(gray(&shot, 125., 120.), 0);
    for (x, hits) in [(30., 0), (100., 1)] {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: point(px(x), px(40.)),
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
        })
        .expect("the window is open");
        assert_eq!(clicks.get(), hits, "click at {x}");
    }
}

#[test]
fn edges_fade_out() {
    let shot = shot(|_| {
        page()
            .child(
                at(0., 0., 200., 100.)
                    .fade_edges(Edges {
                        left: px(100.),
                        ..Default::default()
                    })
                    .child(div().size_full().bg(black())),
            )
            .into_any_element()
    });
    assert_near(gray(&shot, 1., 50.), 253, 3);
    assert_near(gray(&shot, 50., 50.), 127, 3);
    assert_eq!(gray(&shot, 150., 50.), 0);
}

#[test]
fn gradients_interpolate_every_stop() {
    let shot =
        shot(|_| {
            let ramp = [(0., black()), (0.25, white()), (1., black())];
            page()
                .child(at(0., 0., 200., 40.).bg_gradient(Gradient::linear(90., ramp)))
                .child(at(0., 50., 100., 100.).bg_gradient(Gradient::radial(
                    point(0.5, 0.5),
                    size(0.5, 0.5),
                    [(0., black()), (1., white())],
                )))
                .child(at(100., 50., 100., 100.).bg_gradient(Gradient::conic(
                    point(0.5, 0.5),
                    0.,
                    [(0., black()), (1., white())],
                )))
                .child(at(0., 160., 40., 40.).bg_gradient(
                    Gradient::linear(180., [(0., black()), (1., black())]).ring(px(4.)),
                ))
                .into_any_element()
        });
    assert_near(gray(&shot, 25., 20.), 128, 3);
    assert_near(gray(&shot, 50., 20.), 254, 3);
    assert_near(gray(&shot, 125., 20.), 128, 3);
    assert_near(gray(&shot, 50., 100.), 2, 4);
    assert_near(gray(&shot, 75., 100.), 128, 4);
    // Clockwise from up: a quarter at the right, half at the bottom.
    assert_near(gray(&shot, 180., 100.), 64, 3);
    assert_near(gray(&shot, 150., 130.), 128, 3);
    assert_eq!(gray(&shot, 2., 180.), 0);
    assert_eq!(gray(&shot, 20., 180.), 255);
}

#[test]
fn backdrop_blur_softens_what_is_behind() {
    let draw = |_: &mut Window| {
        page()
            .child(at(0., 0., 100., 200.).bg(black()))
            .child(
                at(40., 40., 120., 80.)
                    .rounded(px(20.))
                    .backdrop_blur(px(12.)),
            )
            .into_any_element()
    };
    let mut cx = context();
    let (shot, window) = open(&mut cx, draw);
    // A Gaussian edge is half way at the edge and about 84% one deviation out.
    assert_near(gray(&shot, 100., 80.), 128, 6);
    assert_near(gray(&shot, 112., 80.), 215, 6);
    assert_near(gray(&shot, 88., 80.), 40, 6);
    assert_eq!(gray(&shot, 100., 150.), 255);
    assert_eq!(gray(&shot, 99., 150.), 0);
    assert_eq!(gray(&shot, 41., 41.), 0);
    let again = cx.capture_screenshot(window).expect("the scene renders");
    assert_eq!(again, shot.image, "a kept backdrop draws the same");
}

#[test]
fn backdrop_saturation_spreads_channels() {
    let shot = shot(|_| {
        page()
            .child(at(0., 0., 200., 200.).bg(rgb(0x996666)))
            .child(
                at(40., 40., 120., 80.)
                    .backdrop_blur(px(4.))
                    .backdrop_saturate(2.),
            )
            .child(at(40., 140., 40., 40.).bg(rgba(0x00000000)))
            .into_any_element()
    });
    let inside = shot.at(100., 80.);
    let outside = shot.at(100., 160.);
    assert!(
        inside[0] > outside[0] && inside[1] < outside[1],
        "{inside:?} {outside:?}"
    );
}

#[test]
fn element_blur_spreads_past_the_box() {
    let shot = shot(|_| {
        page()
            .child(at(50., 50., 100., 100.).bg(black()).blur(px(10.)))
            .into_any_element()
    });
    assert_near(gray(&shot, 100., 100.), 0, 1);
    assert_near(gray(&shot, 50., 100.), 128, 6);
    assert_near(gray(&shot, 40., 100.), 214, 6);
    assert_eq!(gray(&shot, 5., 100.), 255);
}

#[test]
fn text_in_a_group_keeps_its_weight() {
    let ink_of = |opacity: f32| {
        ink(&shot(move |_| {
            let text = div().text_size(px(14.)).child("The quick brown fox jumps");
            page()
                .child(if opacity < 1. {
                    text.group_opacity(opacity)
                } else {
                    text
                })
                .into_any_element()
        }))
    };
    let ratio = ink_of(0.999) as f64 / ink_of(1.) as f64;
    assert!((0.98..1.02).contains(&ratio), "ratio {ratio}");
}

#[test]
fn what_is_painted_over_a_backdrop_stays_sharp() {
    let shot = shot(|_| {
        page()
            .child(at(0., 0., 100., 200.).bg(black()))
            .child(
                at(20., 20., 160., 160.)
                    .overflow_hidden()
                    .clip_rounded()
                    .rounded(px(10.))
                    .child(at(20., 20., 120., 80.).backdrop_blur(px(12.))),
            )
            .child(at(95., 60., 10., 10.).bg(black()))
            .into_any_element()
    });
    assert_near(gray(&shot, 112., 80.), 215, 6);
    assert_eq!(gray(&shot, 104., 65.), 0);
    assert!(gray(&shot, 106., 65.) > 100);
}

#[test]
fn offscreen_frames_are_timed() {
    gpui::frame_timing::take();
    shot(|_| {
        page()
            .child(at(0., 0., 100., 100.).bg(black()))
            .into_any_element()
    });
    let frames = gpui::frame_timing::take();
    assert!(
        frames
            .iter()
            .any(|frame| !frame.gpu.is_zero() && frame.to_gpu_end >= frame.cpu),
        "{frames:?}"
    );
}

#[test]
fn an_outer_shadow_is_cut_out_of_its_box() {
    let shot = shot(|_| {
        let shadow = gpui::BoxShadow::new(px(0.), px(4.), black()).spread_radius(px(8.));
        page()
            .child(at(40., 40., 80., 80.).rounded(px(20.)).shadow(vec![shadow]))
            .into_any_element()
    });
    // Inside the box nothing shows, though the shadow's shape covers it.
    assert_eq!(gray(&shot, 80., 80.), 255);
    assert_eq!(gray(&shot, 41., 80.), 255);
    // Outside it does, also where the rounded corner leaves the box.
    assert_eq!(gray(&shot, 36., 80.), 0);
    assert_eq!(gray(&shot, 80., 126.), 0);
    assert_eq!(gray(&shot, 42., 42.), 0);
}

#[test]
fn an_svg_is_painted_on_a_whole_css_pixel() {
    const SQUARE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16"/></svg>"#;
    let shot = shot(|_| {
        let icon = gpui::canvas(
            |_, _, _| (),
            |bounds, _, window, cx| {
                window
                    .paint_svg(
                        bounds,
                        "square".into(),
                        Some(SQUARE),
                        Default::default(),
                        black(),
                        cx,
                    )
                    .expect("the square rasterizes");
            },
        );
        page()
            .child(at(10.5, 20.75, 16., 16.).child(icon.size_full()))
            .into_any_element()
    });
    let dark = |x: u32, y: u32| shot.image.get_pixel(x, y).0[1] < 128;
    // 10.5 and 20.75 go to 11 and 21, in device pixels 22 and 42.
    assert!(!dark(21, 50) && dark(22, 50) && dark(53, 50) && !dark(54, 50));
    assert!(!dark(30, 41) && dark(30, 42) && dark(30, 73) && !dark(30, 74));
}

#[test]
fn quads_keep_their_depth_after_a_group_or_gradient() {
    for gradient in [false, true] {
        let shot = shot(move |_| {
            // Something at the left edge, drawn before the quads below.
            let first = at(0., 0., 100., 40.);
            let first = if gradient {
                first.bg_gradient(Gradient::linear(0., [(0., black()), (1., black())]))
            } else {
                first
                    .group_opacity(0.5)
                    .child(div().size_full().bg(black()))
            };
            page()
                .child(first)
                .child(
                    at(10., 10., 80., 80.)
                        .rounded(px(10.))
                        .border_4()
                        .border_color(black()),
                )
                .child(at(100., 100., 60., 60.).bg(rgba(0x00000080)))
                .child(at(100., 100., 60., 60.).bg(white()))
                .into_any_element()
        });
        // The rounded border shows, and the white box still covers the one under it.
        assert_eq!(gray(&shot, 50., 88.), 0);
        assert_eq!(gray(&shot, 130., 130.), 255);
    }
}
