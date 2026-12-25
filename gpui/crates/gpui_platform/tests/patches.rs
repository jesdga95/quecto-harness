//! Headless Metal render tests for text and layout rounding.

#![cfg(target_os = "macos")]

mod support;

use gpui::{IntoElement, Window, div, prelude::*, px};
use std::{cell::RefCell, rc::Rc, time::Duration};
use support::*;

#[test]
fn text_weight_is_lighter_than_the_platform_draws_it() {
    let draw = |_: &mut Window| {
        page()
            .text_size(px(14.))
            .child("The quick brown fox jumps")
            .into_any_element()
    };
    let light = ink(&shot(draw));
    let mut cx = context();
    cx.update(|cx| cx.text_system().set_coverage_gamma(None));
    let stock = ink(&shot_in(&mut cx, draw));
    let ratio = stock as f64 / light as f64;
    assert!(
        (1.08..1.45).contains(&ratio),
        "stock is {ratio} times heavier"
    );
}

#[test]
fn fractional_boxes_do_not_drift() {
    let shot = shot(|_| {
        page()
            .gap(px(5.25))
            .children((0..20).map(|i| {
                div()
                    .h(px(3.))
                    .w(px(10.))
                    .debug_selector(move || format!("row{i}"))
            }))
            .into_any_element()
    });
    for i in 0..20 {
        let exact = i as f32 * 8.25;
        let top = f32::from(shot.bounds(&format!("row{i}")).origin.y);
        assert!((top - exact).abs() <= 0.25, "row {i}: {top} for {exact}");
    }
}

#[test]
fn line_heights_and_baselines_keep_fractions() {
    let shot = shot(|_| {
        page()
            .text_size(px(13.))
            .line_height(px(20.8))
            .children((0..8).map(|_| div().child("line")))
            .into_any_element()
    });
    let first = f32::from(shot.text[0].1.y);
    for (i, (_, origin, _)) in shot.text.iter().enumerate() {
        // Each exact baseline lands on its own device pixel, two to a CSS pixel here.
        let expected = first + (i as f32 * 20.8 * 2.).round() / 2.;
        assert_eq!(f32::from(origin.y), expected, "line {i}");
    }
}

#[test]
fn letter_spacing_widens_and_wraps() {
    let shot = shot(|_| {
        page()
            .text_size(px(10.))
            .child(div().child("abcdefghij"))
            .child(div().letter_spacing(px(2.)).child("abcdefghij"))
            .child(div().w(px(70.)).child("abcd efghij"))
            .child(div().w(px(70.)).letter_spacing(px(2.)).child("abcd efghij"))
            .into_any_element()
    });
    let widths: Vec<f32> = shot.text.iter().map(|line| line.2.into()).collect();
    assert!((widths[1] - widths[0] - 20.).abs() < 0.01, "{widths:?}");
    let lines: Vec<&str> = shot.text.iter().map(|line| line.0.as_str()).collect();
    assert_eq!(lines[2], "abcd efghij");
    assert_eq!(&lines[3..], ["abcd ", "efghij"]);
}

#[test]
fn a_registered_font_without_an_m_loads() {
    let mut cx = context();
    cx.update(|cx| {
        let text = cx.text_system().clone();
        text.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
            "fixtures/KaTeX_Size1-Regular.ttf"
        ))])
        .expect("the font registers");
        // A font that fails to load resolves to a fallback, which has an m.
        let id = text.resolve_font(&gpui::font("KaTeX_Size1"));
        assert!(text.advance(id, px(10.), 'm').is_err());
        assert_eq!(text.em_width(id, px(10.)).expect("falls back"), px(10.));
        assert_eq!(text.em_advance(id, px(10.)).expect("falls back"), px(10.));
        assert!(
            text.advance(id, px(10.), '(').is_ok(),
            "its own glyphs are used"
        );
    });
}

#[test]
fn items_baseline_aligns_text_and_custom_elements() {
    let shot = shot(|_| {
        let row = || div().flex().flex_row().items_baseline().gap(px(4.));
        page()
            .line_height(gpui::relative(1.5))
            .child(
                row()
                    .child(div().text_size(px(30.)).child("Big"))
                    .child(div().text_size(px(11.)).child("small"))
                    .child(
                        div()
                            .pt(px(7.))
                            .text_size(px(13.))
                            .child(div().child("nested"))
                            .child(div().child("second")),
                    )
                    .child(div().debug_selector(|| "measured".into()).child(Measured)),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .items_baseline()
                    .child(div().text_size(px(24.)).child("grid"))
                    .child(div().text_size(px(10.)).child("cell")),
            )
            .into_any_element()
    });
    let baseline = |name: &str| {
        let line = shot.text.iter().find(|line| line.0 == name);
        f32::from(line.expect("the text is painted").1.y)
    };
    for name in ["small", "nested"] {
        assert!(
            (baseline(name) - baseline("Big")).abs() <= 0.5,
            "{name}: {} against {}",
            baseline(name),
            baseline("Big")
        );
    }
    assert!((baseline("grid") - baseline("cell")).abs() <= 0.5);
    // The custom element reports a baseline 5 px below its top.
    let top = f32::from(shot.bounds("measured").origin.y);
    assert!((top + 5. - baseline("Big")).abs() <= 0.5, "{top}");
}

/// A leaf that draws nothing and reports a baseline.
struct Measured;

impl gpui::Element for Measured {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _: &mut gpui::App,
    ) -> (gpui::LayoutId, ()) {
        let id = window.request_measured_layout(Default::default(), |_, _, window, _| {
            window.report_baseline(px(5.));
            gpui::size(px(10.), px(10.))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut gpui::App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut gpui::App,
    ) {
    }
}

#[test]
fn clipped_text_is_not_recorded_as_painted() {
    let shot = shot(|_| {
        page()
            .line_height(px(20.))
            .child(
                div()
                    .w(px(100.))
                    .h(px(20.))
                    .overflow_hidden()
                    .child(div().child("shown"))
                    .child(div().child("below"))
                    .child(div().absolute().top_0().left(px(120.)).child("beside")),
            )
            .into_any_element()
    });
    let painted: Vec<&str> = shot.text.iter().map(|(text, ..)| text.as_str()).collect();
    assert_eq!(painted, ["shown"]);
}

#[test]
fn a_space_does_not_wrap_the_word_before_it() {
    let shot = shot(|window| {
        let width = |text: &'static str| {
            let mut style = window.text_style();
            style.font_family = "Menlo".into();
            let run = style.to_run(text.len());
            window
                .text_system()
                .shape_line(text.into(), px(13.), &[run], None)
                .width
        };
        let fits = width("aaaa bbbb") + (width("aaaa bbbb ") - width("aaaa bbbb")) / 2.;
        page()
            .text_size(px(13.))
            .child(div().w(fits).child("aaaa bbbb cccc"))
            .into_any_element()
    });
    let lines: Vec<&str> = shot.text.iter().map(|(text, ..)| text.as_str()).collect();
    assert_eq!(lines, ["aaaa bbbb ", "cccc"]);
}

#[test]
fn painted_text_records_size_and_colour() {
    let mut cx = context();
    let (shot, window) = open(&mut cx, |_| {
        page()
            .text_size(px(13.))
            .text_color(gpui::rgb(0xff0000))
            .child("styled")
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    |bounds, _, window, _| {
                        let origin = bounds.origin + gpui::point(px(0.), px(10.));
                        window.record_painted_text("by hand", origin, px(40.));
                    },
                )
                .w(px(100.))
                .h(px(20.)),
            )
            .into_any_element()
    });
    let styles = cx
        .update_window(window, |_, window, _| window.painted_text_styles())
        .expect("the window is open");
    assert!(gpui::RECORDS_PAINTED_TEXT);
    let texts: Vec<&str> = shot.text.iter().map(|(text, ..)| text.as_str()).collect();
    assert_eq!(texts, ["styled", "by hand"]);
    assert_eq!(styles[0], (px(13.), gpui::rgb(0xff0000).into()));
    assert_eq!(styles[1].0, px(0.));
}

#[test]
fn a_hanging_space_does_not_move_centred_text() {
    let shot = shot(|window| {
        let mut style = window.text_style();
        style.font_family = "Menlo".into();
        let run = style.to_run(10);
        let fits = window
            .text_system()
            .shape_line("aaaa bbbb ".into(), px(13.), &[run], None)
            .width;
        page()
            .text_size(px(13.))
            .child(div().w(fits).text_center().child("aaaa bbbb cccccccc"))
            .child(div().w(fits).text_center().child("aaaa bbbb"))
            .into_any_element()
    });
    assert_eq!(shot.text[0].0, "aaaa bbbb ");
    assert_eq!(shot.text[0].1.x, shot.text[2].1.x);
}

#[test]
fn a_keystroke_interceptor_is_told_of_a_repeat() {
    let mut cx = context();
    let window = cx
        .open_window(gpui::size(px(100.), px(100.)), |_, cx| {
            gpui::AppContext::new(cx, |_| Empty)
        })
        .expect("a window opens");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = seen.clone();
    let _intercept = cx.update(|cx| {
        cx.intercept_keystrokes(move |event, _, _| record.borrow_mut().push(event.is_held))
    });
    cx.update_window(window.into(), |_, window, cx| {
        for is_held in [false, true, false] {
            let event = gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("enter").expect("a key"),
                is_held,
                prefer_character_input: false,
            };
            window.dispatch_event(gpui::PlatformInput::KeyDown(event), cx);
        }
    })
    .expect("the window is open");
    assert_eq!(*seen.borrow(), [false, true, false]);
}

struct Empty;

impl gpui::Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

#[test]
fn a_capture_shows_the_pose_of_the_test_clock() {
    let still = |_: &mut Window| page().child("still").into_any_element();
    let moving = |_: &mut Window| {
        let pose = gpui::GroupAnimation::new(Duration::from_millis(16), |elapsed| {
            let mut pose = gpui::GroupPose::default();
            pose.translate.x = px(elapsed.as_secs_f32() * 40.);
            pose
        });
        let effects = gpui::GroupEffects {
            animation: Some(pose),
            ..Default::default()
        };
        let square = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                window.paint_group(bounds, &effects, |window| {
                    let square = gpui::Bounds::new(bounds.origin, gpui::size(px(10.), px(10.)));
                    window.paint_quad(gpui::fill(square, gpui::black()));
                });
            },
        )
        .size(px(100.));
        page().child(square).into_any_element()
    };
    for (draw, moves) in [(still as fn(&mut Window) -> _, false), (moving, true)] {
        let mut cx = context();
        let (before, window) = open(&mut cx, draw);
        cx.background_executor()
            .advance_clock(Duration::from_secs(1));
        let after = cx.capture_screenshot(window).expect("the scene renders");
        assert_eq!(before.image != after, moves);
    }
}
