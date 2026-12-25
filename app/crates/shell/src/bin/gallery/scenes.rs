//! Overlay scenes, each a fixed window, so that a picture of it can be
//! compared.

use gpui::{
    AnyElement, App, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    Pixels, Point, Render, SharedString, Styled, Window, div, point, px, size,
};
use theme::{ActiveTheme, u};
use ui::input::{LineState, line_state};
use ui::*;

/// Each scene and the window it is drawn in.
pub const SCENES: [(&str, f32, f32); 13] = [
    ("popovers", 900.0, 700.0),
    ("rows", 900.0, 700.0),
    ("long", 900.0, 700.0),
    ("context", 900.0, 700.0),
    ("rowmenu", 900.0, 700.0),
    ("dialog", 900.0, 700.0),
    ("modal", 900.0, 700.0),
    ("split", 900.0, 700.0),
    ("split-narrow", 600.0, 700.0),
    ("confirm", 900.0, 700.0),
    ("confirm-long", 520.0, 480.0),
    ("toasts", 900.0, 700.0),
    ("controls", 900.0, 700.0),
];

const LONG: &str = "A label that runs on well past the width of the box that holds it, and on";

/// The pointer action a scene needs before it is pictured.
pub fn action(scene: &str) -> Option<(Point<Pixels>, bool)> {
    match scene {
        "context" => Some((point(px(300.0), px(200.0)), true)),
        "rowmenu" => Some((point(px(211.0), px(211.0)), false)),
        _ => None,
    }
}

pub fn window_size(scene: &str) -> Option<gpui::Size<Pixels>> {
    SCENES
        .iter()
        .find(|s| s.0 == scene)
        .map(|s| size(px(s.1), px(s.2)))
}

pub struct Scene {
    name: String,
    field: gpui::Entity<LineState>,
}

impl Scene {
    pub fn new(name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = line_state("Name", window, cx);
        field.update(cx, |s, cx| s.set_value("GLM53", window, cx));
        Self { name, field }
    }

    /// Opens what a scene keeps in shared state rather than in its tree.
    pub fn start(&self, window: &mut Window, cx: &mut App) {
        match self.name.as_str() {
            "confirm" => ask(false, window, cx),
            "confirm-long" => ask(true, window, cx),
            "toasts" => {
                for (kind, text) in [
                    (ToastKind::Error, "The model server answered 500."),
                    (ToastKind::Warn, "The agent has no key set."),
                    (ToastKind::Connection, "Lost the connection to the server."),
                    (ToastKind::Info, "The session was compacted."),
                    (ToastKind::Ok, "Saved."),
                    (
                        ToastKind::Error,
                        "Could not write /Users/demo/app/internal/server/a_very_long_file_name_with_no_break_anywhere_in_it.go: permission denied. Check the permissions and try again.",
                    ),
                ] {
                    toast(cx, kind, text, true);
                }
            }
            _ => {}
        }
    }
}

fn ask(long: bool, window: &mut Window, cx: &mut App) {
    let request = if long {
        ConfirmRequest {
            title: "Delete the session with the very long title that has to wrap?".into(),
            body: Some(
                "Its transcript, attachments and artifacts are removed. "
                    .repeat(4)
                    .into(),
            ),
            confirm_label: Some("Delete".into()),
            ..Default::default()
        }
    } else {
        ConfirmRequest {
            title: "Remove the project?".into(),
            body: Some("Its sessions are deleted with it.".into()),
            confirm_label: Some("Remove and delete".into()),
            alternate_label: Some("Remove only".into()),
            ..Default::default()
        }
    };
    confirm(request, window, cx, |_, _, _| {});
}

fn named(name: impl Into<String>, child: impl IntoElement) -> Div {
    let name = name.into();
    div().debug_selector(move || name).child(child)
}

fn at(x: f32, y: f32, child: impl IntoElement) -> Div {
    div().absolute().left(u(x)).top(u(y)).child(child)
}

fn row(name: &str, icon: Icon, label: impl Into<SharedString>) -> impl IntoElement {
    named(
        format!("row:{name}"),
        MenuRow::new(ElementId::Name(name.to_string().into()), label).icon(icon),
    )
}

fn controls(cx: &App) -> Vec<AnyElement> {
    let chips = [
        ("chip", Variant::Chip),
        ("plain", Variant::ChipPlain),
        ("solid", Variant::ChipSolid),
        ("mode", Variant::ChipMode),
        ("brand", Variant::ChipBrand),
        ("bare", Variant::ChipBare),
        ("answer", Variant::AnswerNow),
    ];
    let states = [
        ("rest", Force::None, false),
        ("hover", Force::Hover, false),
        ("off", Force::None, true),
    ];
    let mut out = Vec::new();
    for (row, (state, force, off)) in states.into_iter().enumerate() {
        for (column, (name, variant)) in chips.into_iter().enumerate() {
            let id = format!("chip:{name}-{state}");
            let button = Button::new(SharedString::from(id.clone()))
                .variant(variant)
                .label(name)
                .force(force)
                .disabled(off);
            let x = 40.0 + 100.0 * column as f32;
            out.push(at(x, 40.0 + 50.0 * row as f32, named(id, button)).into_any_element());
        }
    }
    for (i, (name, on, off)) in [
        ("off", false, false),
        ("on", true, false),
        ("dead", false, true),
        ("dead-on", true, true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("switch:{name}");
        let switch = Switch::new(SharedString::from(id.clone()), on, name).disabled(off);
        out.push(at(40.0 + 60.0 * i as f32, 200.0, named(id, switch)).into_any_element());
    }
    let slider = Slider::new("slider", 5, 2, "Temperature");
    out.push(
        at(
            40.0,
            240.0,
            named(
                "slider",
                SamplingSlider::new(
                    slider,
                    "Temperature",
                    "0.50",
                    "Higher values vary the reply more.",
                ),
            ),
        )
        .w(u(300.0))
        .into_any_element(),
    );
    let marks = [
        ("working", MarkKind::Working),
        ("needs", MarkKind::NeedsYou),
        ("background", MarkKind::Background),
        ("finished", MarkKind::Finished),
    ];
    for (i, (name, kind)) in marks.into_iter().enumerate() {
        let mark = named(format!("mark:{name}"), Mark::new(kind));
        out.push(at(400.0 + 30.0 * i as f32, 200.0, mark).into_any_element());
    }
    out.push(at(540.0, 199.0, named("spinner", Spinner::new("spin"))).into_any_element());
    for (i, (name, tone, text)) in [
        ("ok", Tone::Ok, "Ready"),
        ("warn", Tone::Warn, "Waiting"),
        ("crit", Tone::Crit, "Failed"),
        ("mute", Tone::Mute, "Off"),
    ]
    .into_iter()
    .enumerate()
    {
        let pill = named(format!("pill:{name}"), Pill::new(tone, text));
        out.push(at(400.0 + 80.0 * i as f32, 240.0, pill).into_any_element());
    }
    for (i, (name, ok, text)) in [("ok", true, "exit 0"), ("bad", false, "exit 1")]
        .into_iter()
        .enumerate()
    {
        let badge = named(format!("code:{name}"), CodeBadge::new(ok, text));
        out.push(at(400.0 + 80.0 * i as f32, 280.0, badge).into_any_element());
    }
    out.push(
        at(
            600.0,
            276.0,
            named("copy", CopyButton::new("copy", "text", "Copy")),
        )
        .into_any_element(),
    );
    out.push(
        at(
            640.0,
            278.0,
            named("rowmenu", RowMenu::new("rm", |_, _| {})),
        )
        .into_any_element(),
    );
    out.push(at(40.0, 340.0, named("logo:26", Logo::new(26.0))).into_any_element());
    out.push(at(220.0, 340.0, named("logo:40", Logo::new(40.0))).into_any_element());
    let panel = div()
        .p(u(14.0))
        .rounded(u(12.0))
        .bg(cx.theme().onboard_bg)
        .child(Logo::new(84.0).panel().wordmark(false));
    out.push(at(480.0, 330.0, named("logo:panel", panel)).into_any_element());
    for (i, icon) in Icon::ALL.iter().enumerate() {
        let (column, row) = ((i % 26) as f32, (i / 26) as f32);
        let cell = named(format!("icon:{i}"), icon.size(16.0));
        out.push(at(40.0 + 31.0 * column, 450.0 + 26.0 * row, cell).into_any_element());
    }
    out
}

fn popovers() -> Vec<AnyElement> {
    use Placement::*;
    [
        ("down", Down, Align::Left, 40.0, 40.0, 100.0, 180.0),
        ("down-right", Down, Align::Right, 760.0, 40.0, 100.0, 180.0),
        ("fill", Fill, Align::Left, 300.0, 40.0, 220.0, 180.0),
        (
            "floatfill",
            FloatFill,
            Align::Left,
            560.0,
            200.0,
            100.0,
            220.0,
        ),
        ("up", Up, Align::Left, 40.0, 600.0, 100.0, 180.0),
        ("beside", Beside, Align::Left, 300.0, 600.0, 100.0, 180.0),
        ("float", Float, Align::Left, 560.0, 640.0, 100.0, 180.0),
        ("floatup", FloatUp, Align::Right, 760.0, 400.0, 100.0, 180.0),
    ]
    .into_iter()
    .map(|(name, placement, align, x, y, anchor_width, width)| {
        let anchor = div().w(u(anchor_width)).h(u(34.0)).flex().child(
            div().flex_1().child(named(
                format!("anchor:{name}"),
                Button::new(SharedString::from(format!("anchor-{name}")))
                    .tall()
                    .label(name),
            )),
        );
        at(
            x,
            y,
            Popover::new(name, anchor)
                .open(true)
                .placement(placement)
                .align(align)
                .width(width)
                .child(row(&format!("{name}-1"), Icon::PencilSimple, "Rename"))
                .child(row(&format!("{name}-2"), Icon::Copy, "Copy")),
        )
        .w(u(anchor_width))
        .into_any_element()
    })
    .collect()
}

fn rows(cx: &App) -> Vec<AnyElement> {
    let popover = Popover::new("rows", div().w(u(100.0)).h(u(34.0)))
        .open(true)
        .width(300.0)
        .child(Label::popover_head("Message"))
        .child(named(
            "row:attach",
            MenuRow::new("attach", "Attach a file")
                .tile(Icon::Paperclip)
                .hint("Up to 5 files, images or video"),
        ))
        .child(separator(cx))
        .child(Label::popover_head("Tools"))
        .child(named(
            "row:web",
            MenuRow::new("web", "Web search")
                .tile(Icon::Globe)
                .hint("Searches with Exa")
                .meta(Icon::Check.size(14.0).color(cx.theme().mode)),
        ))
        .child(named(
            "row:switch",
            MenuRow::new("switch", "Plan first")
                .icon(Icon::ListChecks)
                .meta(Switch::new("s", true, "Plan first")),
        ))
        .child(named(
            "row:off",
            MenuRow::new("off", "MCP servers")
                .icon(Icon::PlugsConnected)
                .disabled(true),
        ))
        .child(named(
            "row:delete",
            MenuRow::new("delete", "Delete").icon(Icon::Trash).danger(),
        ));
    vec![at(40.0, 40.0, popover).into_any_element()]
}

fn long() -> Vec<AnyElement> {
    let mut list = Popover::new("list", div().w(u(100.0)).h(u(34.0)))
        .open(true)
        .width(240.0)
        .child(row("long", Icon::File, LONG));
    for i in 0..30 {
        list = list.child(row(&format!("n{i}"), Icon::File, format!("File {i}.rs")));
    }
    let empty = Popover::new("empty", div().w(u(100.0)).h(u(34.0)))
        .open(true)
        .width(200.0);
    vec![
        at(40.0, 40.0, list).into_any_element(),
        at(360.0, 40.0, empty).into_any_element(),
        at(
            360.0,
            200.0,
            named("button-long", Button::new("long-button").label(LONG)),
        )
        .into_any_element(),
    ]
}

impl Render for Scene {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = |t: &'static str| {
            div()
                .text_size(u(13.0))
                .line_height(u(19.5))
                .child(SharedString::from(t))
        };
        let body: Vec<AnyElement> = match self.name.as_str() {
            "controls" => controls(cx),
            "popovers" => popovers(),
            "rows" => rows(cx),
            "long" => long(),
            "context" => vec![
                div()
                    .size_full()
                    .context_items(|_, _| {
                        vec![
                            MenuItem::new("Copy", Icon::Copy, |_, _| {}),
                            MenuItem::new("Download", Icon::DownloadSimple, |_, _| {}),
                            MenuItem::new("Delete", Icon::Trash, |_, _| {}).danger(),
                        ]
                    })
                    .into_any_element(),
            ],
            "rowmenu" => vec![
                at(
                    200.0,
                    200.0,
                    RowMenu::new("rm", |_, _| {}).on_rename(|_, _| {}),
                )
                .into_any_element(),
            ],
            "dialog" => vec![
                Dialog::new("d", "Plain dialog", |_, _| {})
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(10.5))
                            .p(u(17.5))
                            .child(text("A dialog as tall as what is in it."))
                            .child(named("field", TextField::new(&self.field).label("Name"))),
                    )
                    .into_any_element(),
            ],
            "modal" => vec![
                Modal::new("m", "Modal title", |_, _| {})
                    .width(540.0)
                    .height(360.0)
                    .child(div().p(u(17.5)).child(text("The body of the modal.")))
                    .into_any_element(),
            ],
            "split" | "split-narrow" => {
                let detail = div()
                    .flex()
                    .flex_col()
                    .gap(u(10.5))
                    .p(u(21.0))
                    .child(text("The record."));
                vec![
                    SplitDialog::new("s", "Agents", "Agents", detail, |_, _| {})
                        .summary("2 agents, 1 enabled")
                        .rail(
                            RailGroup::new()
                                .child(
                                    RailRow::new("r1", "GLM53")
                                        .narrow_icon(Icon::Robot)
                                        .subtitle("glm-5.3")
                                        .selector("rail:1")
                                        .active(true),
                                )
                                .child(
                                    RailRow::new("r2", LONG)
                                        .narrow_icon(Icon::Robot)
                                        .subtitle("local")
                                        .selector("rail:2"),
                                ),
                        )
                        .add(RailRow::add("ra", "New agent").selector("rail:add"))
                        .into_any_element(),
                ]
            }
            _ => Vec::new(),
        };
        let content = div()
            .relative()
            .size_full()
            .children(body)
            .child(ui::overlays(window, cx));
        shell::frame(content, window, cx)
    }
}
