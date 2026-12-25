//! An opened step's body selects and copies, a note and its output alike, with
//! the transcript's selection around it.

use client::{ReasoningItem, ToolItem, TranscriptItem, tools};
use gpui::prelude::*;
use gpui::{
    Context, Modifiers, MouseButton, TestAppContext, VisualTestContext, Window, div, point, px,
};

struct Host {
    item: TranscriptItem,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = steps::StepRow::new(self.item.clone()).opened(true);
        div()
            .size_full()
            .child(text::area(0, div().w(px(600.0)).child(row)))
    }
}

/// Drags across the body, below the row's own line, and copies.
fn copied(item: TranscriptItem, cx: &mut TestAppContext) -> String {
    cx.update(|cx| {
        theme::init(cx).expect("theme");
        text::init(cx).expect("fonts");
    });
    let (_, cx): (_, &mut VisualTestContext) = cx.add_window_view(|_, _| Host { item });
    cx.run_until_parked();
    let none = Modifiers::default();
    let (from, to) = (point(px(24.0), px(45.0)), point(px(590.0), px(500.0)));
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.simulate_keystrokes("cmd-c");
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default()
}

#[gpui::test]
fn a_thought_is_selectable(cx: &mut TestAppContext) {
    let item = ReasoningItem {
        id: "r1".into(),
        text: "Weigh the second option.".into(),
        ..Default::default()
    };
    let got = copied(TranscriptItem::Reasoning(item), cx);
    assert!(got.contains("the second option."), "{got:?}");
}

#[gpui::test]
fn a_commands_output_is_selectable(cx: &mut TestAppContext) {
    let item = ToolItem {
        id: "t1".into(),
        name: tools::BASH.into(),
        args: serde_json::from_str(r#"{"command": "ls"}"#).expect("an object"),
        output: "alpha\nbeta".into(),
        ..Default::default()
    };
    let got = copied(TranscriptItem::Tool(item), cx);
    assert!(got.contains("beta"), "{got:?}");
}
