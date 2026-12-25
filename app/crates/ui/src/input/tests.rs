//! Composition, paste, undo and multi-line editing, driven through the same
//! input handler and actions the window uses.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    ClipboardEntry, ClipboardItem, Context, Entity, EntityInputHandler, ExternalPaths, Focusable,
    Image, ImageFormat, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};

use super::*;

/// A composer-like field over a single-line one, with the paste policy of the
/// composer: images, files and long text become attachments.
struct Host {
    area: Entity<TextareaState>,
    line: Entity<InputState>,
    taken: Rc<RefCell<Vec<String>>>,
    sent: Vec<(bool, bool)>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let taken = self.taken.clone();
        div()
            .w(px(400.0))
            .h(px(600.0))
            .child(TextField::new(&self.area).bare().on_paste(move |p, _, _| {
                let name = match p {
                    Pasted::Text(t) if t.len() <= 2048 => return false,
                    Pasted::Text(t) => format!("text {}", t.len()),
                    Pasted::Image(i) => format!("image {}", i.bytes.len()),
                    Pasted::Files(f) => format!("files {}", f.len()),
                };
                taken.borrow_mut().push(name);
                true
            }))
            .child(TextField::new(&self.line))
            .child(crate::overlays(window, cx))
    }
}

fn host(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        theme::init(cx).unwrap();
        crate::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let area = area_state("Message the agent", 1, 6, window, cx);
        area.update(cx, |s, cx| s.set_submit_on_enter(true, cx));
        let line = line_state("Name", window, cx);
        cx.subscribe(&area, |this: &mut Host, _, event, _| {
            if let InputEvent::PressEnter { secondary, shift } = event {
                this.sent.push((*secondary, *shift));
            }
        })
        .detach();
        Host {
            area,
            line,
            taken: Rc::default(),
            sent: Vec::new(),
        }
    });
    cx.update(|window, cx| {
        let focus = view.read(cx).area.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        window.activate_window();
    });
    cx.run_until_parked();
    (view, cx)
}

fn value(view: &Entity<Host>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| view.read(cx).area.read(cx).value().to_string())
}

fn area(view: &Entity<Host>, cx: &mut VisualTestContext) -> Entity<TextareaState> {
    cx.update(|_, cx| view.read(cx).area.clone())
}

/// What an input method does while composing.
fn mark(view: &Entity<Host>, text: &str, cx: &mut VisualTestContext) {
    let state = area(view, cx);
    let end = text.encode_utf16().count();
    cx.update(|window, cx| {
        state.update(cx, |s, cx| {
            EntityInputHandler::replace_and_mark_text_in_range(
                s,
                None,
                text,
                Some(end..end),
                window,
                cx,
            )
        })
    });
    cx.run_until_parked();
}

fn commit(view: &Entity<Host>, text: &str, cx: &mut VisualTestContext) {
    let state = area(view, cx);
    cx.update(|window, cx| {
        state.update(cx, |s, cx| {
            EntityInputHandler::replace_text_in_range(s, None, text, window, cx)
        })
    });
    cx.run_until_parked();
}

fn marked(view: &Entity<Host>, cx: &mut VisualTestContext) -> Option<std::ops::Range<usize>> {
    let state = area(view, cx);
    cx.update(|window, cx| {
        state.update(cx, |s, cx| {
            EntityInputHandler::marked_text_range(s, window, cx)
        })
    })
}

#[gpui::test]
fn ime_composition_replaces_its_own_text_and_commits(cx: &mut TestAppContext) {
    let (view, cx) = host(cx);
    cx.simulate_input("go ");
    mark(&view, "n", cx);
    mark(&view, "に", cx);
    mark(&view, "にほん", cx);
    assert_eq!(value(&view, cx), "go にほん");
    assert_eq!(marked(&view, cx), Some(3..6));
    let state = area(&view, cx);
    assert!(cx.update(|_, cx| state.read(cx).is_composing()));
    commit(&view, "日本", cx);
    assert_eq!(value(&view, cx), "go 日本");
    assert_eq!(marked(&view, cx), None);
    assert!(!cx.update(|_, cx| state.read(cx).is_composing()));
    // The whole composition undoes as one step, leaving what came before.
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(value(&view, cx), "go ");
    cx.simulate_keystrokes("cmd-shift-z");
    assert_eq!(value(&view, cx), "go 日本");
}

#[gpui::test]
fn ime_composes_in_the_middle_and_can_be_abandoned(cx: &mut TestAppContext) {
    let (view, cx) = host(cx);
    cx.simulate_input("ab");
    cx.simulate_keystrokes("left");
    mark(&view, "´", cx);
    assert_eq!(value(&view, cx), "a´b");
    commit(&view, "é", cx);
    assert_eq!(value(&view, cx), "aéb");
    mark(&view, "x", cx);
    mark(&view, "", cx);
    assert_eq!(value(&view, cx), "aéb");
    assert_eq!(marked(&view, cx), None);
}

#[gpui::test]
fn shift_enter_breaks_the_line_and_enter_sends(cx: &mut TestAppContext) {
    let (view, cx) = host(cx);
    cx.simulate_input("one");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("two");
    assert_eq!(value(&view, cx), "one\ntwo");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).sent.clone()),
        [(false, true)]
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(value(&view, cx), "one\ntwo");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).sent.last().copied()),
        Some((false, false))
    );
    // Up goes to the line above at the same column.
    cx.simulate_keystrokes("up");
    cx.simulate_input("!");
    assert_eq!(value(&view, cx), "one!\ntwo");
}

#[gpui::test]
fn the_field_grows_to_six_lines_then_scrolls(cx: &mut TestAppContext) {
    let (view, cx) = host(cx);
    let state = area(&view, cx);
    let height = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = state.read(cx);
            f32::from(s.input_bounds().size.height) / f32::from(s.line_height().unwrap())
        })
    };
    assert_eq!(height(cx).round(), 1.0);
    for _ in 0..3 {
        cx.simulate_keystrokes("shift-enter");
    }
    assert_eq!(height(cx).round(), 4.0);
    for _ in 0..6 {
        cx.simulate_keystrokes("shift-enter");
    }
    assert_eq!(height(cx).round(), 6.0);
}

#[gpui::test]
fn text_paste_keeps_line_breaks_and_undoes_in_one_step(cx: &mut TestAppContext) {
    let (view, cx) = host(cx);
    cx.simulate_input("abc");
    cx.simulate_keystrokes("shift-left shift-left");
    cx.write_to_clipboard(ClipboardItem::new_string("1\n2".into()));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(value(&view, cx), "a1\n2");
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(value(&view, cx), "abc");
    assert!(cx.update(|_, cx| view.read(cx).taken.borrow().is_empty()));
}

#[gpui::test]
fn images_files_and_long_text_go_to_the_owner(cx: &mut TestAppContext) {
    let (view, cx) = host(cx);
    cx.simulate_input("x");
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    cx.write_to_clipboard(ClipboardItem::new_image(&image));
    cx.simulate_keystrokes("cmd-v");
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            vec!["/tmp/a".into(), "/tmp/b".into()].into(),
        ))],
    });
    cx.simulate_keystrokes("cmd-v");
    cx.write_to_clipboard(ClipboardItem::new_string("y".repeat(3000)));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(value(&view, cx), "x");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).taken.borrow().clone()),
        ["image 3", "files 2", "text 3000"]
    );
}

#[gpui::test]
fn a_single_line_field_joins_pasted_lines_and_takes_tab(cx: &mut TestAppContext) {
    let (view, cx) = host(cx);
    let line = cx.update(|_, cx| view.read(cx).line.clone());
    cx.update(|window, cx| {
        let focus = line.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    cx.write_to_clipboard(ClipboardItem::new_string("a\nb".into()));
    cx.simulate_keystrokes("cmd-v");
    let text = cx.update(|_, cx| line.read(cx).value().to_string());
    assert!(!text.contains('\n'), "{text:?}");
    cx.simulate_keystrokes("shift-tab");
    let area = area(&view, cx);
    assert!(cx.update(|window, cx| area.read(cx).focus_handle(cx).is_focused(window)));
}
