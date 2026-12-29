//! Layout of hostile and ordinary input with the system's text shaping.

use gpui::{
    AnyWindowHandle, AppContext as _, AssetSource, Context, Entity, HeadlessAppContext,
    IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, PlatformInput, Point, Render, SharedString, Styled, TextSystem, Window,
    div, point, px, size,
};
use gpui_base::input::{Copy as MenuCopy, Input, InputState, SelectAll as MenuSelectAll};
use std::borrow::Cow;
use std::sync::Arc;
use text::{Params, Prose, ProseState, Variant};

struct NoAssets;

impl AssetSource for NoAssets {
    fn load(&self, _: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn system() -> (HeadlessAppContext, Arc<TextSystem>) {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(NoAssets),
        || Ok(None),
    );
    cx.update(|cx| {
        theme::init(cx).expect("theme");
        text::init(cx).expect("fonts");
    });
    let system = cx.update(|cx| cx.text_system().clone());
    (cx, system)
}

fn params(width: f32) -> Params {
    Params {
        width,
        zoom: 1.0,
        mono: "Menlo".into(),
        variant: Variant::Reply,
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn line_boxes_match_the_browser() {
    let (_cx, system) = system();
    let height = |s: &str| text::prepare(&system, s, true, params(772.0), None).height;
    // Values measured in Chrome at 772 px.
    for (source, want) in [
        ("hello", 24.296875),
        ("hello `code` y", 24.296875),
        ("- a `c`\n- b", 52.59375),
        ("```js\nconst a=1\nb\n```", 87.5625),
        ("```\nplain\n```", 43.375),
        ("| a | `c` |\n|--|--|\n| x | y |", 72.34375),
        ("[src/a.go](src/a.go) and `src/main.rs:12` text", 25.3125),
    ] {
        let got = height(source);
        assert!((got - want).abs() <= 0.1, "{source:?}: {got} want {want}");
    }
}

fn hostile_input_lays_out() {
    let (_cx, system) = system();
    let parts = [
        "a",
        " ",
        "\n",
        "\n\n",
        "`",
        "```",
        "$",
        "$$",
        "\\frac{",
        "}",
        "*",
        "|",
        "|---|",
        "- ",
        "> ",
        "# ",
        "[",
        "](x.rs)",
        "é",
        "中",
        "😀",
        "👨‍👩‍👧",
        "\u{301}",
        "\u{202e}",
        "\0",
        "\t",
        "http://a.io/",
        "<x>",
        "^",
        "_",
        "\\[",
        "\\]",
        "- [x] ",
    ];
    let mut rng = Rng(0x2545f4914f6cdd1d);
    for _ in 0..1_500 {
        let source: String = (0..rng.next(80))
            .map(|_| parts[rng.next(parts.len())])
            .collect();
        for width in [0.0, 1.0, 37.0, 772.0] {
            let layout = text::prepare(&system, &source, true, params(width), None);
            assert!(layout.height.is_finite(), "{source:?}");
        }
    }
    let huge = [
        format!(
            "|{}\n|{}\n{}",
            "a|".repeat(120),
            "-|".repeat(120),
            "|x\n".repeat(300)
        ),
        "> ".repeat(5_000) + "x",
        "word".repeat(20_000),
        "```\n".to_string() + &"x".repeat(100_000),
        "$".to_string() + &"\\frac{".repeat(5_000) + "$",
        "$$".to_string() + &"{".repeat(3_000) + &"}".repeat(3_000) + "$$",
        "$$\\rule{100000em}{100000em}$$".into(),
        "$$\\def\\a{\\a\\a}\\a$$".into(),
    ];
    for source in huge {
        let start = std::time::Instant::now();
        let layout = text::prepare(&system, &source, true, params(772.0), None);
        assert!(layout.height.is_finite());
        eprintln!(
            "{:?} {:?}",
            &source[..20.min(source.len())],
            start.elapsed()
        );
    }
}

struct Page(Vec<Entity<ProseState>>);

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        text::area(
            0,
            div()
                .w(px(772.0))
                .flex()
                .flex_col()
                .children(self.0.iter().map(Prose::new)),
        )
    }
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .expect("window");
    }
}

fn send(cx: &mut HeadlessAppContext, window: AnyWindowHandle, event: PlatformInput) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(event, cx);
    })
    .expect("window");
    draw(cx, window);
}

fn click(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    from: Point<Pixels>,
    to: Point<Pixels>,
    clicks: usize,
) {
    let modifiers = Modifiers::default();
    let button = MouseButton::Left;
    send(
        cx,
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position: from,
            pressed_button: None,
            modifiers,
        }),
    );
    send(
        cx,
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            position: from,
            button,
            modifiers,
            click_count: clicks,
            first_mouse: false,
        }),
    );
    send(
        cx,
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position: to,
            pressed_button: Some(button),
            modifiers,
        }),
    );
    send(
        cx,
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            position: to,
            button,
            modifiers,
            click_count: clicks,
        }),
    );
}

fn selection_and_copy() {
    let (mut cx, _) = system();
    let sources = [
        "Alpha **beta** `gamma`.\n\n```sh\nls -la\n```",
        "Second reply 😀 here.",
    ];
    let window: AnyWindowHandle = cx
        .open_window(size(px(772.0), px(400.0)), |_, cx| {
            let replies = sources
                .iter()
                .enumerate()
                .map(|(i, source)| {
                    cx.new(|cx| {
                        let mut state = ProseState::new(cx);
                        state.set_order(i as u64);
                        state.set_text(*source, false, cx);
                        state
                    })
                })
                .collect();
            cx.new(|_| Page(replies))
        })
        .expect("window")
        .into();
    draw(&mut cx, window);
    let selected = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| text::selection(window, cx))
            .expect("window")
    };

    // The first reply is a paragraph, a gap, then a code block: its code line
    // starts 10 + 1 + 11 px below the paragraph plus the label.
    let first = system_height(&mut cx, sources[0]);
    click(
        &mut cx,
        window,
        point(px(1.0), px(10.0)),
        point(px(770.0), px(first + 10.0)),
        1,
    );
    let (plain, html) = selected(&mut cx).expect("a selection across replies");
    println!("across: {plain:?}\n{html}");
    assert_eq!(
        plain,
        "Alpha beta gamma.\n\nls -la\n\nSecond reply 😀 here."
    );
    assert!(
        html.contains("<strong>beta</strong>")
            && html.contains("<code>gamma</code>")
            && html.contains("<pre")
    );

    click(
        &mut cx,
        window,
        point(px(65.0), px(10.0)),
        point(px(65.0), px(10.0)),
        2,
    );
    let word = selected(&mut cx).expect("a word").0;
    println!("double click: {word:?}");
    assert_eq!(word, "beta");

    click(
        &mut cx,
        window,
        point(px(65.0), px(10.0)),
        point(px(65.0), px(10.0)),
        3,
    );
    assert_eq!(selected(&mut cx).expect("a line").0, "Alpha beta gamma.");

    // The copy button sits 6 px in from the right and 4 px down the code box.
    let button = point(
        px(772.0 - 6.0 - 13.0 - 1.0),
        px(24.296875 + 10.0 + 1.0 + 4.0 + 13.0),
    );
    click(&mut cx, window, button, button, 1);
    let clip = cx
        .update(|cx| cx.read_from_clipboard())
        .and_then(|c| c.text());
    assert_eq!(clip.as_deref(), Some("ls -la"));
}

fn system_height(cx: &mut HeadlessAppContext, source: &str) -> f32 {
    let system = cx.update(|cx| cx.text_system().clone());
    text::prepare(&system, source, true, params(772.0), None).height
}

const ROWS: u64 = 2000;
const HEIGHT: f32 = 100.0;

struct Listed {
    list: gpui::ListState,
    rows: Vec<Option<Entity<ProseState>>>,
    width: f32,
    auto: bool,
}

/// A row drawn as a code block draws one, a line at a time.
fn code_row(id: text::TextId, text: &'static str) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let mut offset = 0;
            for (n, line) in text.split('\n').enumerate() {
                let run = gpui::TextRun {
                    len: line.len(),
                    font: gpui::font("Menlo"),
                    color: gpui::black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(line.into(), px(12.0), &[run], None);
                let origin = bounds.origin + point(px(0.0), px(20.0 * n as f32));
                text::paint_line(id, offset, &shaped, origin, px(20.0), window, cx);
                let _ = shaped.paint(origin, px(20.0), gpui::TextAlign::Left, None, window, cx);
                offset += line.len() + 1;
            }
        },
    )
    .size_full()
}

const CODE: &str = "let a = 1;\nlet b = 2;";

/// Every third row is painted by the caller, the others are replies of which
/// only the first few have a state.
fn kind(i: u64) -> u64 {
    if i % 3 == 2 {
        2
    } else {
        u64::from((31..1990).contains(&i))
    }
}

fn source(i: u64) -> String {
    match kind(i) {
        2 => CODE.into(),
        _ => format!("row {i} has **bold** and `code`"),
    }
}

fn plain(i: u64) -> String {
    match kind(i) {
        2 => CODE.into(),
        _ => format!("row {i} has bold and code"),
    }
}

fn all(rows: impl Iterator<Item = u64>) -> String {
    rows.map(plain).collect::<Vec<_>>().join("\n\n")
}

impl Render for Listed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        let list = gpui::list(self.list.clone(), move |i, _, _| {
            let row = div().h(px(HEIGHT)).w_full();
            match &rows[i] {
                Some(state) => row.child(Prose::new(state)),
                None if kind(i as u64) == 2 => row.child(code_row(text::TextId(i as u64), CODE)),
                None => row.child(format!("row {i} unseen")),
            }
            .into_any_element()
        })
        .size_full();
        let area = text::area(0, div().w(px(self.width)).h(px(400.0)).child(list));
        if self.auto { area.autoscroll() } else { area }
    }
}

fn selection_in_a_list() {
    let (mut cx, _) = system();
    let list = gpui::ListState::new(ROWS as usize, gpui::ListAlignment::Top, px(0.0));
    let scroller = list.clone();
    let view: std::rc::Rc<std::cell::RefCell<Option<Entity<Listed>>>> = Default::default();
    let held = view.clone();
    let window: AnyWindowHandle = cx
        .open_window(size(px(772.0), px(400.0)), |_, cx| {
            let rows = (0..ROWS)
                .map(|i| {
                    let place = text::Place {
                        scope: 0,
                        order: i * 10,
                        quotable: true,
                    };
                    let id = text::TextId(i);
                    match kind(i) {
                        0 => Some(cx.new(|cx| {
                            let mut state = ProseState::new(cx);
                            state.set_id(id);
                            state.set_order(place.order);
                            state.set_quotable(true);
                            state.set_text(source(i), false, cx);
                            state
                        })),
                        2 => {
                            text::set_row(cx, id, place, text::Row::Text(CODE.into()));
                            None
                        }
                        _ => {
                            let row = text::Row::Markdown {
                                source: source(i).into(),
                                files: true,
                            };
                            text::set_row(cx, id, place, row);
                            None
                        }
                    }
                })
                .collect();
            let page = cx.new(|_| Listed {
                list,
                rows,
                width: 772.0,
                auto: false,
            });
            *held.borrow_mut() = Some(page.clone());
            page
        })
        .expect("window")
        .into();
    let view = view.borrow().clone().expect("a view");
    draw(&mut cx, window);
    let selected = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| text::selection(window, cx))
            .expect("window")
    };
    let words = |cx: &mut HeadlessAppContext| selected(cx).map(|s| s.0);
    let scroll = |cx: &mut HeadlessAppContext, to: usize| {
        scroller.scroll_to(gpui::ListOffset {
            item_ix: to,
            offset_in_item: px(0.0),
        });
        draw(cx, window);
        draw(cx, window);
    };
    let modifiers = Modifiers::default();
    let button = MouseButton::Left;
    let down = |at, shift: bool, clicks| {
        PlatformInput::MouseDown(MouseDownEvent {
            position: at,
            button,
            modifiers: Modifiers {
                shift,
                ..Modifiers::default()
            },
            click_count: clicks,
            first_mouse: false,
        })
    };
    let moved = |at| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: at,
            pressed_button: Some(button),
            modifiers,
        })
    };
    let up = |at| {
        PlatformInput::MouseUp(MouseUpEvent {
            position: at,
            button,
            modifiers,
            click_count: 1,
        })
    };

    // Drag from the first row to the bottom edge, scroll to the end while held,
    // and let go on the last row.
    let start = point(px(0.0), px(10.0));
    let end = point(px(760.0), px(390.0));
    send(&mut cx, window, down(start, false, 1));
    send(&mut cx, window, moved(end));
    scroll(&mut cx, 1996);
    send(&mut cx, window, up(end));
    let whole = all(0..ROWS);
    let got = selected(&mut cx).expect("everything");
    assert_eq!(got.0, whole);
    assert!(
        got.1
            .contains("<p>row 1000 has <strong>bold</strong> and <code>code</code></p>")
    );
    assert!(
        got.1
            .contains("<pre><code>let a = 1;\nlet b = 2;</code></pre>")
    );

    // Both ends far out of view.
    scroll(&mut cx, 900);
    assert_eq!(words(&mut cx).as_deref(), Some(whole.as_str()));
    // A width change and a theme change.
    cx.update(|cx| {
        view.update(cx, |v, cx| {
            v.width = 300.0;
            cx.notify();
        });
        theme::set_pref(cx, theme::SchemePref::Dark);
    });
    draw(&mut cx, window);
    assert_eq!(words(&mut cx).as_deref(), Some(whole.as_str()));
    cx.update(|cx| {
        view.update(cx, |v, cx| {
            v.width = 772.0;
            cx.notify();
        })
    });

    // Select from row 3 to row 4 with shift, then stream into a later row and
    // add a row above.
    scroll(&mut cx, 3);
    send(&mut cx, window, down(point(px(0.0), px(10.0)), false, 1));
    send(&mut cx, window, up(point(px(0.0), px(10.0))));
    assert_eq!(words(&mut cx), None);
    let far = point(px(760.0), px(110.0));
    send(&mut cx, window, down(far, true, 1));
    send(&mut cx, window, up(far));
    let two = all(3..5);
    assert_eq!(words(&mut cx), Some(two.clone()));
    let grow = cx.update(|cx| view.read(cx).rows.to_vec());
    cx.update(|cx| {
        grow[21]
            .clone()
            .expect("a state")
            .update(cx, |s, cx| s.set_text("row 21 grew", true, cx))
    });
    cx.update(|cx| {
        let row = text::Row::Text("above".into());
        text::set_row(
            cx,
            text::TextId(9000),
            text::Place {
                order: 5,
                ..Default::default()
            },
            row,
        );
    });
    draw(&mut cx, window);
    assert_eq!(words(&mut cx), Some(two.clone()));
    // A fold that leaves a row between the ends out, then opens again.
    let visible: Vec<_> = (0..ROWS).filter(|&i| i != 2).map(text::TextId).collect();
    cx.update(|cx| text::set_document(cx, 0, visible));
    assert_eq!(words(&mut cx), Some(two.clone()));

    // Words and lines.
    let in_bold = point(px(10.0), px(10.0));
    send(&mut cx, window, down(in_bold, false, 2));
    send(&mut cx, window, up(in_bold));
    let word = words(&mut cx).expect("a word");
    assert_eq!(word, "row");
    send(&mut cx, window, down(in_bold, false, 3));
    send(&mut cx, window, up(in_bold));
    assert_eq!(words(&mut cx), Some(plain(3)));

    // The text under an end changes: nothing is copied.
    scroll(&mut cx, 0);
    send(&mut cx, window, down(point(px(0.0), px(10.0)), false, 1));
    send(&mut cx, window, moved(point(px(760.0), px(110.0))));
    send(&mut cx, window, up(point(px(760.0), px(110.0))));
    assert_eq!(words(&mut cx), Some(all(0..2)));
    cx.update(|cx| {
        grow[1]
            .clone()
            .expect("a state")
            .update(cx, |s, cx| s.set_text("something else", false, cx))
    });
    draw(&mut cx, window);
    assert_eq!(words(&mut cx), None);

    // The row of an end goes away.
    send(&mut cx, window, down(point(px(0.0), px(210.0)), false, 3));
    send(&mut cx, window, up(point(px(0.0), px(210.0))));
    scroll(&mut cx, 3);
    cx.update(|cx| text::remove_row(cx, text::TextId(2)));
    assert_eq!(words(&mut cx), None);

    cx.update(|cx| {
        text::set_document(
            cx,
            0,
            (0..ROWS).filter(|&i| i != 2).map(text::TextId).collect(),
        )
    });
    let started = std::time::Instant::now();
    cx.update_window(window, |_, window, cx| text::select_all(window, cx, 0))
        .expect("window");
    let everything = words(&mut cx).expect("all");
    println!("select all and copy 2,000 rows: {:?}", started.elapsed());
    assert!(everything.ends_with(&all(1998..2000)));
    draw(&mut cx, window);
    let anchor = cx
        .update_window(window, |_, window, cx| text::selection_anchor(window, cx))
        .expect("window")
        .expect("an anchor");
    assert_eq!((anchor.replies, anchor.text.as_str()), (1999, ""));
    cx.update_window(window, |_, window, cx| text::clear_selection(window, cx))
        .expect("window");
    assert_eq!(words(&mut cx), None);

    // Select all by key, once a press has given the area focus. Copying is not
    // pressed: it would write to the system pasteboard.
    scroll(&mut cx, 0);
    send(&mut cx, window, down(point(px(0.0), px(10.0)), false, 1));
    send(&mut cx, window, up(point(px(0.0), px(10.0))));
    cx.update(text::init).expect("fonts");
    cx.update_window(window, |_, window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("cmd-a").expect("a key"), cx);
    })
    .expect("window");
    assert!(words(&mut cx).is_some_and(|c| c.ends_with(&all(1998..2000))));
    cx.update_window(window, |_, window, cx| text::clear_selection(window, cx))
        .expect("window");

    // A drag held under the list scrolls it and keeps extending.
    cx.update(|cx| view.update(cx, |v, _| v.auto = true));
    draw(&mut cx, window);
    send(&mut cx, window, down(point(px(0.0), px(10.0)), false, 1));
    send(&mut cx, window, moved(point(px(760.0), px(460.0))));
    for _ in 0..8 {
        cx.update_window(window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("window");
        draw(&mut cx, window);
    }
    send(&mut cx, window, up(point(px(760.0), px(460.0))));
    let top = scroller.logical_scroll_top().item_ix;
    assert!((3..20).contains(&top), "scrolled to {top}");
    let held = words(&mut cx).expect("a selection");
    assert!(held.starts_with("row 0 has bold and code\n\nsomething else"));
    assert!(held.contains(&plain(top as u64 + 2)), "{top}: {held}");
}

struct Composed {
    list: gpui::ListState,
    rows: Vec<Entity<ProseState>>,
    input: Entity<InputState>,
}

impl Render for Composed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        let list = gpui::list(self.list.clone(), move |i, _, _| {
            div()
                .h(px(HEIGHT))
                .w_full()
                .child(Prose::new(&rows[i]))
                .into_any_element()
        })
        .size_full();
        div()
            .w(px(772.0))
            .child(text::area(0, div().h(px(400.0)).child(list)))
            .child(div().h(px(40.0)).child(Input::new(&self.input)))
    }
}

/// What `simulate_keystrokes` does, for a context that lacks it.
fn keys(cx: &mut HeadlessAppContext, window: AnyWindowHandle, strokes: &'static str) {
    for stroke in strokes.split_whitespace() {
        let stroke = gpui::Keystroke::parse(stroke).expect("a key");
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(stroke, cx);
        })
        .expect("window");
        draw(cx, window);
    }
}

fn keys_and_menu() {
    let (mut cx, _) = system();
    cx.update(gpui_base::init);
    let list = gpui::ListState::new(60, gpui::ListAlignment::Top, px(0.0));
    let scroller = list.clone();
    let input: std::rc::Rc<std::cell::RefCell<Option<Entity<InputState>>>> = Default::default();
    let held = input.clone();
    let window: AnyWindowHandle = cx
        .open_window(size(px(772.0), px(440.0)), |window, cx| {
            let rows = (0..60)
                .map(|i| {
                    cx.new(|cx| {
                        let mut state = ProseState::new(cx);
                        state.set_order(i);
                        state.set_text(format!("row {i}"), false, cx);
                        state
                    })
                })
                .collect();
            let input = cx.new(|cx| InputState::new(window, cx));
            *held.borrow_mut() = Some(input.clone());
            cx.new(|_| Composed { list, rows, input })
        })
        .expect("window")
        .into();
    let input = input.borrow().clone().expect("an input");
    draw(&mut cx, window);
    let rows = |to: u64| {
        (0..to)
            .map(|i| format!("row {i}"))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let modifiers = Modifiers::default();
    let button = MouseButton::Left;
    let drag = |cx: &mut HeadlessAppContext, from, to| {
        send(
            cx,
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                position: from,
                button,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
        );
        send(
            cx,
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: to,
                pressed_button: Some(button),
                modifiers,
            }),
        );
        send(
            cx,
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                position: to,
                button,
                modifiers,
                click_count: 1,
            }),
        );
    };
    let menu = |cx: &mut HeadlessAppContext, action: Box<dyn gpui::Action>| {
        cx.update_window(window, |_, window, cx| window.dispatch_action(action, cx))
            .expect("window");
        draw(cx, window);
    };
    let clip = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .unwrap_or_default()
    };
    let mark = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into())));
    };
    let scroll = |cx: &mut HeadlessAppContext, to: usize| {
        scroller.scroll_to(gpui::ListOffset {
            item_ix: to,
            offset_in_item: px(0.0),
        });
        draw(cx, window);
    };
    let (start, second) = (point(px(0.0), px(10.0)), point(px(760.0), px(110.0)));

    // A click alone selects nothing, and neither key nor menu writes.
    mark(&mut cx);
    drag(&mut cx, start, start);
    keys(&mut cx, window, "cmd-c");
    menu(&mut cx, Box::new(MenuCopy));
    assert_eq!(clip(&mut cx), "kept");

    // Rows that have scrolled away, by key and by menu.
    drag(&mut cx, start, second);
    scroll(&mut cx, 40);
    keys(&mut cx, window, "cmd-c");
    assert_eq!(clip(&mut cx), rows(2));
    mark(&mut cx);
    menu(&mut cx, Box::new(MenuCopy));
    assert_eq!(clip(&mut cx), rows(2));
    keys(&mut cx, window, "cmd-a cmd-c");
    assert_eq!(clip(&mut cx), rows(60));
    scroll(&mut cx, 0);
    drag(&mut cx, start, second);
    menu(&mut cx, Box::new(MenuSelectAll));
    menu(&mut cx, Box::new(MenuCopy));
    assert_eq!(clip(&mut cx), rows(60));

    // Focus in the composer while the transcript holds a selection.
    cx.update_window(window, |_, window, cx| {
        input.update(cx, |input, cx| input.focus(window, cx));
    })
    .expect("window");
    draw(&mut cx, window);
    mark(&mut cx);
    keys(&mut cx, window, "cmd-c");
    menu(&mut cx, Box::new(MenuCopy));
    let taken = cx
        .update_window(window, |_, window, cx| text::copy_selection(window, cx))
        .expect("window");
    assert!(!taken);
    assert_eq!(clip(&mut cx), "kept");
    cx.update_window(window, |_, window, cx| {
        input.update(cx, |input, cx| input.set_value("typed", window, cx));
    })
    .expect("window");
    draw(&mut cx, window);
    keys(&mut cx, window, "cmd-a cmd-c");
    assert_eq!(clip(&mut cx), "typed");
    let held = cx
        .update_window(window, |_, window, cx| text::selection(window, cx))
        .expect("window");
    assert_eq!(held.map(|s| s.0), Some(rows(60)));
}

fn tab_stops_and_record() {
    let (mut cx, _) = system();
    let source = "See [one](https://example.com/1) and [two](https://example.com/2).\n\n\
                  ```sh\nls -la\n```\n\n| a |\n|---|\n| cell |\n\nThe area $x$.";
    let opened: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
    struct Linked(
        Entity<ProseState>,
        std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    );
    impl Render for Linked {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opened = self.1.clone();
            let prose = Prose::new(&self.0).on_action(move |action, _, _| {
                if let text::Action::Link(url) = action {
                    opened.borrow_mut().push(url.to_string());
                }
            });
            text::area(0, div().w(px(772.0)).child(prose))
        }
    }
    let held = opened.clone();
    let window: AnyWindowHandle = cx
        .open_window(size(px(772.0), px(600.0)), |_, cx| {
            let state = cx.new(|cx| {
                let mut state = ProseState::new(cx);
                state.set_text(source, false, cx);
                state
            });
            cx.new(|_| Linked(state, held))
        })
        .expect("window")
        .into();
    draw(&mut cx, window);
    let (painted, styles) = cx
        .update_window(window, |_, window, _| {
            (window.painted_text(), window.painted_text_styles())
        })
        .expect("window");
    let lines: Vec<&str> = painted.iter().map(|l| l.0.as_str()).collect();
    for wanted in ["ls", "cell", "x", "See "] {
        assert!(
            lines.iter().any(|l| l.contains(wanted)),
            "{wanted}: {lines:?}"
        );
    }
    assert_eq!(painted.len(), styles.len());
    assert!(styles.iter().all(|s| s.0 > px(0.0)));

    let press = |cx: &mut HeadlessAppContext, key: &'static str| {
        let stroke = gpui::Keystroke::parse(key).expect("a key");
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(stroke.clone(), cx);
            window.dispatch_event(
                PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: stroke }),
                cx,
            );
        })
        .expect("window");
        draw(cx, window);
    };
    let tab = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| window.focus_next(cx))
            .expect("window");
        draw(cx, window);
    };
    tab(&mut cx);
    press(&mut cx, "enter");
    press(&mut cx, "space");
    tab(&mut cx);
    press(&mut cx, "enter");
    assert_eq!(
        *opened.borrow(),
        ["https://example.com/1", "https://example.com/2"]
    );
    tab(&mut cx);
    press(&mut cx, "space");
    let clip = cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(clip.as_deref(), Some("ls -la"));
}

fn typed_messages() {
    let (mut cx, system) = system();
    let message = |s: &str| {
        let params = Params {
            variant: Variant::Message,
            ..params(772.0)
        };
        text::prepare_plain(&system, s, true, params)
    };
    assert_eq!(message("a").height, 21.0);
    assert_eq!(message("a\nb\n").height, 42.0);
    assert_eq!(message("a\n\n  b").height, 63.0);
    assert_eq!(message(&"x".repeat(300)).height % 21.0, 0.0);
    let chip = message("look at @src/main.rs, please");
    assert_eq!(chip.text(0, usize::MAX), "look at main.rs, please");
    assert!(chip.text_width() < 300.0);
    cx.update(|_| {});
}

/// A first code block is drawn plain at its final height, then coloured.
fn code_colours_in_place() {
    let (mut cx, _) = system();
    let source = "Before\n\n```rust\n// note\nfn main() {}\n```\n\nAfter";
    let window = cx
        .open_window(size(px(600.), px(400.)), |_, cx| {
            let state = cx.new(ProseState::new);
            state.update(cx, |s, cx| s.set_text(source, false, cx));
            cx.new(|_| Page(vec![state]))
        })
        .expect("window");
    let height = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| {
            let state = window.read(cx).expect("view").0[0].read(cx);
            state.layout().expect("drawn").height
        })
    };
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .expect("draw");
    let plain = height(&mut cx);
    let started = std::time::Instant::now();
    draw(&mut cx, window.into());
    println!("first code block coloured after {:?}", started.elapsed());
    assert_eq!(plain, height(&mut cx));
}

/// A tab is recorded with the text it leads inside one token, and with none
/// when it is a token of its own.
fn tabs_in_the_record() {
    let (mut cx, _) = system();
    let source = "```rust\nfn\tmain\n```\n\n```rust\nfn  main\n```\n\n\
                  ```\n\tword\n```\n\n```\nword\n```";
    let window: AnyWindowHandle = cx
        .open_window(size(px(600.), px(500.)), |_, cx| {
            let state = cx.new(ProseState::new);
            state.update(cx, |s, cx| s.set_text(source, false, cx));
            cx.new(|_| Page(vec![state]))
        })
        .expect("window")
        .into();
    draw(&mut cx, window);
    let painted = cx
        .update_window(window, |_, window, _| window.painted_text())
        .expect("window");
    let found = |text: &str| {
        let found: Vec<_> = painted.iter().filter(|l| l.0 == text).collect();
        assert_eq!(found.len(), 2, "{text}: {painted:?}");
        (found[0].clone(), found[1].clone())
    };
    let (tabbed, spaced) = found("main");
    assert_eq!(tabbed.1.x, spaced.1.x);
    assert_eq!(tabbed.2, spaced.2);
    let (led, bare) = found("word");
    assert_eq!(led.1.x, bare.1.x);
    assert!(led.2 > bare.2);
}
/// Text added to a streaming block is drawn plain, then coloured in place.
fn streamed_code_colours_in_place() {
    let (mut cx, _) = system();
    let window: AnyWindowHandle = cx
        .open_window(size(px(600.), px(400.)), |_, cx| {
            cx.new(|cx| Page(vec![cx.new(ProseState::new)]))
        })
        .expect("window")
        .into();
    let state = cx
        .update_window(window, |view, _, cx| {
            view.downcast::<Page>().expect("page").read(cx).0[0].clone()
        })
        .expect("window");
    // The reveal is paced by the clock.
    let grow = |cx: &mut HeadlessAppContext, source: &'static str| {
        cx.update(|cx| state.update(cx, |s, cx| s.set_text(source, true, cx)));
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(16));
            cx.update_window(window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .expect("window");
        }
    };
    let seen = |cx: &mut HeadlessAppContext| {
        let height = cx.update(|cx| state.read(cx).layout().expect("drawn").height);
        let styles = cx
            .update_window(window, |_, window, _| {
                let text = window.painted_text();
                // One run with the rest of its line while plain, its own once coloured.
                let at = text.iter().rposition(|l| l.0.starts_with("return"));
                at.map(|at| window.painted_text_styles()[at].1)
            })
            .expect("window");
        (height, styles.expect("the keyword is drawn"))
    };
    grow(&mut cx, "```rust\nfn a() {}\n");
    draw(&mut cx, window);
    grow(&mut cx, "```rust\nfn a() {}\nreturn 1;\n");
    let plain = seen(&mut cx);
    draw(&mut cx, window);
    let coloured = seen(&mut cx);
    assert_eq!(plain.0, coloured.0);
    assert_ne!(plain.1, coloured.1);
}

/// Words that stream in only ever get darker. One drawn solid before its fade
/// begins would lighten the page again.
fn streamed_words_never_flash() {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(NoAssets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        theme::init(cx).expect("theme");
        theme::set_pref(cx, theme::SchemePref::Light);
        text::init(cx).expect("fonts");
    });
    let window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(200.)), |_, cx| {
            cx.new(|cx| Page(vec![cx.new(ProseState::new)]))
        })
        .expect("window")
        .into();
    let state = cx
        .update_window(window, |view, _, cx| {
            view.downcast::<Page>().expect("page").read(cx).0[0].clone()
        })
        .expect("window");
    let words = "Herons wade in the shallows and wait for a fish to pass by them. ".repeat(3);
    let ends: Vec<usize> = words.match_indices(' ').map(|(i, _)| i + 1).collect();
    let shots = std::env::var_os("STREAM_SHOTS").map(std::path::PathBuf::from);
    let mut ink = Vec::new();
    for frame in 0..120 {
        // Five words at a time, as a server sends them.
        let arrived = ends[(frame / 8 * 5 + 4).min(ends.len() - 1)];
        cx.update(|cx| {
            state.update(cx, |s, cx| {
                s.set_text(words[..arrived].to_owned(), true, cx)
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(8));
        let image = cx.capture_screenshot(window).expect("a frame");
        if let Some(folder) = &shots {
            image
                .save(folder.join(format!("{frame:03}.png")))
                .expect("saved");
        }
        let back = image.get_pixel(0, image.height() - 1).0;
        let dark = |p: &image::Rgba<u8>| {
            u64::from(back[1].saturating_sub(p.0[1])) + u64::from(p.0[1].saturating_sub(back[1]))
        };
        ink.push(image.pixels().map(dark).sum::<u64>());
    }
    let whole = *ink.last().expect("frames") as f64;
    assert!(whole > 0.0);
    let drop = ink.windows(2).map(|w| w[0] as f64 - w[1] as f64);
    let worst = drop.fold(0.0, f64::max) / whole;
    let steps = ink.windows(2).filter(|w| w[1] > w[0]).count();
    println!("frames that grew: {steps}, worst loss: {worst:.4}");
    assert!(worst < 0.005, "{ink:?}");
}

/// An area that is no longer painted keeps no layout, and so no grammar, alive.
fn hidden_area_keeps_no_layout() {
    let (mut cx, _) = system();
    struct Shown(Option<Entity<ProseState>>);
    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children(
                self.0
                    .as_ref()
                    .map(|s| text::area(0, div().child(Prose::new(s)))),
            )
        }
    }
    let state = cx.update(|cx| cx.new(ProseState::new));
    cx.update(|cx| state.update(cx, |s, cx| s.set_text("Alpha", false, cx)));
    let held = state.clone();
    let window = cx
        .open_window(size(px(400.), px(200.)), |_, cx| {
            cx.new(|_| Shown(Some(held)))
        })
        .expect("window");
    draw(&mut cx, window.into());
    let layout = cx.update(|cx| std::sync::Arc::downgrade(state.read(cx).layout().expect("drawn")));
    cx.update(|cx| {
        window
            .update(cx, |v, _, cx| (v.0 = None, cx.notify()))
            .expect("window")
    });
    drop(state);
    draw(&mut cx, window.into());
    assert!(layout.upgrade().is_none());
}

fn main() {
    // First, before any other check has readied a grammar.
    code_colours_in_place();
    println!("code_colours_in_place: ok");
    tabs_in_the_record();
    println!("tabs_in_the_record: ok");
    streamed_code_colours_in_place();
    println!("streamed_code_colours_in_place: ok");
    streamed_words_never_flash();
    println!("streamed_words_never_flash: ok");
    hidden_area_keeps_no_layout();
    println!("hidden_area_keeps_no_layout: ok");
    typed_messages();
    println!("typed_messages: ok");
    selection_in_a_list();
    println!("selection_in_a_list: ok");
    keys_and_menu();
    println!("keys_and_menu: ok");
    tab_stops_and_record();
    println!("tab_stops_and_record: ok");
    selection_and_copy();
    println!("selection_and_copy: ok");
    line_boxes_match_the_browser();
    println!("line_boxes_match_the_browser: ok");
    hostile_input_lays_out();
    println!("hostile_input_lays_out: ok");
}
