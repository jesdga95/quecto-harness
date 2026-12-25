//! A drag over a code box selects its lines and copies them as written, also
//! when a larger selectable area holds it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use client::protocol::{DiffKind, DiffLine, GitHunk};
use code::{DiffBlock, Doc, FileBlock, Kind, LogView, MonoBlock, Row};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Modifiers, MouseButton, Pixels, Point, ScrollHandle, TestAppContext,
    VisualTestContext, Window, div, point, px,
};

struct Host {
    around: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let column = div()
            .w(px(400.0))
            .child(MonoBlock::new("block", "one\ttwo\nthree four"));
        div().size_full().map(|d| {
            if self.around {
                d.child(text::area(0, column))
            } else {
                d.child(column)
            }
        })
    }
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) -> String {
    let none = Modifiers::default();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.simulate_keystrokes("cmd-c");
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default()
}

fn check(around: bool, cx: &mut TestAppContext) {
    cx.update(|cx| {
        theme::init(cx).expect("theme");
        text::init(cx).expect("fonts");
    });
    let (_, cx) = cx.add_window_view(|_, _| Host { around });
    cx.run_until_parked();
    // The text starts 13 by 11 pixels into the box, in lines of 18.6.
    let start = point(px(13.0), px(20.0));
    assert_eq!(
        drag(cx, start, point(px(390.0), px(38.0))),
        "one\ttwo\nthree four"
    );
    assert_eq!(drag(cx, start, point(px(390.0), px(20.0))), "one\ttwo");
}

#[gpui::test]
fn a_block_selects_and_copies(cx: &mut TestAppContext) {
    check(false, cx);
}

#[gpui::test]
fn a_block_inside_an_area_keeps_the_press(cx: &mut TestAppContext) {
    check(true, cx);
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        theme::init(cx).expect("theme");
        text::init(cx).expect("fonts");
    });
}

struct Shown<F: Fn() -> AnyElement>(F);

impl<F: Fn() -> AnyElement + 'static> Render for Shown<F> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        (self.0)()
    }
}

fn numbered(n: usize) -> String {
    (1..=n).map(|i| format!("     {i}\tline {i}\n")).collect()
}

#[gpui::test]
fn a_file_copies_its_lines_without_their_numbers(cx: &mut TestAppContext) {
    setup(cx);
    let doc = Arc::new(Doc::read(&numbered(3), "a.txt"));
    let (_, cx) = cx.add_window_view(|_, _| {
        Shown(move || {
            let block = FileBlock::new("file", doc.clone());
            div().w(px(500.0)).child(block).into_any_element()
        })
    });
    cx.run_until_parked();
    let got = drag(cx, point(px(2.0), px(14.0)), point(px(490.0), px(70.0)));
    assert_eq!(got, "line 1\nline 2\nline 3");
}

fn patch(lines: usize) -> Arc<Doc> {
    let hunk = GitHunk {
        old_start: 1,
        old_lines: 0,
        new_start: 1,
        new_lines: lines as i64,
        section: String::new(),
        lines: (1..=lines)
            .map(|i| DiffLine {
                kind: DiffKind::Added,
                text: format!("added {i}"),
            })
            .collect(),
    };
    Arc::new(Doc::diff(&[hunk], 0, "a.txt"))
}

/// A diff in a box of 200 pixels, as a list holds one.
fn held_diff(cx: &mut TestAppContext, lines: usize) -> (ScrollHandle, &mut VisualTestContext) {
    setup(cx);
    let doc = patch(lines);
    let handle = ScrollHandle::new();
    let held = handle.clone();
    let (_, cx) = cx.add_window_view(|_, _| {
        Shown(move || {
            div()
                .id("list")
                .w(px(500.0))
                .h(px(200.0))
                .overflow_y_scroll()
                .track_scroll(&held)
                .child(DiffBlock::new("diff", doc.clone()))
                .into_any_element()
        })
    });
    cx.run_until_parked();
    (handle, cx)
}

#[gpui::test]
fn a_drag_past_a_cut_off_diff_scrolls_and_keeps_selecting(cx: &mut TestAppContext) {
    let (handle, cx) = held_diff(cx, 100);
    let none = Modifiers::default();
    // Below the header row, at the start of the first line.
    cx.simulate_mouse_down(point(px(40.0), px(38.0)), MouseButton::Left, none);
    let below = point(px(490.0), px(300.0));
    cx.simulate_mouse_move(below, MouseButton::Left, none);
    for _ in 0..30 {
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
    }
    cx.run_until_parked();
    cx.simulate_mouse_up(below, MouseButton::Left, none);
    cx.simulate_keystrokes("cmd-c");
    let got = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default();
    assert!(handle.offset().y < px(-200.0), "{:?}", handle.offset());
    assert!(got.starts_with("added 1\nadded 2\n"), "{got:?}");
    assert!(got.lines().count() > 20, "{}", got.lines().count());
}

#[gpui::test]
fn a_drag_past_a_whole_diff_leaves_the_list_where_it_is(cx: &mut TestAppContext) {
    let (handle, cx) = held_diff(cx, 3);
    let none = Modifiers::default();
    cx.simulate_mouse_down(point(px(40.0), px(38.0)), MouseButton::Left, none);
    let below = point(px(490.0), px(190.0));
    cx.simulate_mouse_move(below, MouseButton::Left, none);
    for _ in 0..5 {
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
    }
    cx.simulate_mouse_up(below, MouseButton::Left, none);
    assert_eq!(handle.offset().y, px(0.0));
}

fn row(kind: Kind, text: &str) -> Row {
    Row {
        kind,
        number: None,
        text: text.into(),
    }
}

#[gpui::test]
fn a_logs_fold_row_opens_on_a_click_and_is_not_copied(cx: &mut TestAppContext) {
    setup(cx);
    let rows = vec![
        row(Kind::Fold, "Show the earlier lines"),
        row(Kind::Line, "one"),
        row(Kind::Line, "two"),
    ];
    let doc = Arc::new(Doc::from_rows(rows));
    let opened = Rc::new(Cell::new(0));
    let count = opened.clone();
    let (_, cx) = cx.add_window_view(|_, _| {
        Shown(move || {
            let count = count.clone();
            let log =
                LogView::new("log", doc.clone()).on_fold(move |_, _| count.set(count.get() + 1));
            div()
                .w(px(500.0))
                .h(px(200.0))
                .child(log)
                .into_any_element()
        })
    });
    cx.run_until_parked();
    cx.simulate_click(point(px(40.0), px(20.0)), Modifiers::default());
    assert_eq!(opened.get(), 1);
    let got = drag(cx, point(px(14.0), px(50.0)), point(px(490.0), px(190.0)));
    assert_eq!(got, "one\ntwo");
}
