//! Every control in every state, in both schemes. The `core` page matches the
//! web gallery line for line.
//!
//!   gallery [--page core|more|overlays] [--open dialog|confirm] [--dark]
//!           [--scene NAME] [--plan] [--size WxH] [--shot FILE.png]

use gpui::prelude::FluentBuilder;
#[path = "gallery/scenes.rs"]
mod scenes;

use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, Styled, Window, div, px,
};
use theme::{ActiveTheme, FontExt, SchemePref, u};
use ui::input::{AreaState, LineState, area_state, line_state};
use ui::*;

const STATES: [(&str, Force, bool); 4] = [
    ("Rest", Force::None, false),
    ("Hover", Force::Hover, false),
    ("Focus", Force::Focus, false),
    ("Disabled", Force::None, true),
];

const LEVELS: [(&str, &str); 6] = [
    ("Auto", ""),
    ("Off", "Off"),
    ("Low", "Low"),
    ("Medium", "Med"),
    ("High", "High"),
    ("Extra high", "Max"),
];

const SECTIONS: [&str; 6] = [
    "button",
    "icon_button",
    "text_field",
    "time_field",
    "dropdown",
    "empty_state",
];

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Core,
    More,
    Overlays,
}

struct Gallery {
    page: Page,
    /// Draws only this card of the core page.
    section: Option<&'static str>,
    message: Entity<AreaState>,
    name: Entity<LineState>,
    focused: Entity<LineState>,
    disabled: Entity<LineState>,
    prompt: Entity<AreaState>,
    note: Entity<LineState>,
    empty_note: Entity<LineState>,
    level: usize,
    picked: usize,
    time: SharedString,
    pending: Option<SharedString>,
    on: bool,
    step: usize,
    popover: bool,
    dialog: bool,
    listing: bool,
}

impl Gallery {
    fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = line_state("Dependency check", window, cx);
        let focused = line_state("", window, cx);
        focused.update(cx, |s, cx| s.set_value("Focused", window, cx));
        let disabled = line_state("", window, cx);
        disabled.update(cx, |s, cx| {
            s.set_value("Disabled", window, cx);
            s.set_readonly(true, cx);
        });
        let message = area_state("Message the agent, @ to quote a file", 1, 9, window, cx);
        cx.observe(&message, |_, _, cx| cx.notify()).detach();
        Self {
            page,
            section: None,
            message,
            name,
            focused,
            disabled,
            prompt: area_state("Prompt", 3, 3, window, cx),
            note: line_state("Add a note", window, cx),
            empty_note: line_state("Add a note", window, cx),
            level: 5,
            picked: 0,
            time: "09:00".into(),
            pending: None,
            on: true,
            step: 2,
            popover: true,
            dialog: false,
            listing: true,
        }
    }
}

/// The core page cut down to one card, to compare that card alone.
pub fn section(name: &str, window: &mut Window, cx: &mut App) -> gpui::AnyView {
    let section = SECTIONS.into_iter().find(|s| *s == name);
    cx.new(|cx| Gallery {
        section,
        ..Gallery::new(Page::Core, window, cx)
    })
    .into()
}

/// A box whose bounds the screenshot run records under `name`.
fn tag(name: impl Into<String>) -> Div {
    let name = name.into();
    div().debug_selector(move || name)
}

fn head(name: &str) -> impl IntoElement {
    tag(format!("head-{name}"))
        .medium()
        .text_size(u(13.0))
        .line_height(u(19.5))
        .child(SharedString::from(name.to_string()))
}

fn field_card(name: &str, cx: &App) -> Div {
    tag(format!("card-{name}"))
        .flex()
        .flex_col()
        .gap(u(11.0))
        .px(u(16.0))
        .py(u(14.0))
        .border(u(1.0))
        .border_color(cx.theme().hair)
        .rounded(u(12.0))
}

/// A row of the state grid: 110px, then four equal columns 10.5px apart.
fn row(label: impl IntoElement, cells: [AnyElement; 4]) -> Div {
    div()
        .flex()
        .items_center()
        .gap(u(10.5))
        .child(div().w(u(110.0)).flex_shrink_0().child(label))
        .children(cells.map(|cell| {
            div()
                .flex()
                .flex_1()
                .flex_basis(px(0.))
                .min_w(px(0.))
                .child(cell)
        }))
}

fn columns(cx: &App) -> Div {
    row(div(), STATES.map(|(name, ..)| name.into_any_element()))
        .text_size(u(11.5))
        .line_height(u(17.25))
        .text_color(cx.theme().muted)
}

fn small(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(u(11.5))
        .line_height(u(17.25))
        .text_color(cx.theme().muted)
        .child(text.into())
}

fn kind(text: &'static str, cx: &App) -> Div {
    div()
        .text_size(u(12.0))
        .line_height(u(18.0))
        .text_color(cx.theme().muted)
        .child(text)
}

fn word(level: usize, cx: &App) -> Option<Div> {
    let short = LEVELS[level].1;
    (!short.is_empty()).then(|| small(short, cx).sans())
}

fn ask(window: &mut Window, cx: &mut App) {
    confirm(
        ConfirmRequest {
            title: "Remove the project?".into(),
            body: Some("Its sessions are deleted with it.".into()),
            confirm_label: Some("Remove and delete".into()),
            alternate_label: Some("Remove only".into()),
            ..Default::default()
        },
        window,
        cx,
        |_, _, _| {},
    );
}

impl Gallery {
    fn composer(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.message.read(cx).value().trim().is_empty();
        let ink = cx.theme().text;
        let focused = self.message.focus_handle(cx).is_focused(window);
        let surface = composer_surface("composer", focused, window, cx);
        let level = self.level;
        div()
            .flex()
            .flex_col()
            .gap(u(10.5))
            .child(head("Composer"))
            .child(
                surface
                    .debug_selector(|| "composer".into())
                    .gap(u(8.75))
                    .p(u(10.0))
                    .child(
                        tag("composer-field")
                            .mx(u(8.75))
                            .mt(u(5.25))
                            .py(u(6.0))
                            .text_size(u(14.0))
                            .line_height(u(22.0))
                            .text_color(ink)
                            .child(TextField::new(&self.message).bare()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(5.25))
                            .children(
                                [
                                    ("add", Icon::Plus, "Add"),
                                    ("mode", Icon::TerminalWindow, "Mode: Execute"),
                                    ("perm", Icon::RocketLaunch, "Permissions: Full auto"),
                                ]
                                .map(|(id, icon, label)| {
                                    tag(format!("composer-{id}")).child(
                                        IconButton::new(id, icon, label).style(IconStyle::Composer),
                                    )
                                }),
                            )
                            .child(div().flex_1())
                            .child(
                                tag("composer-agent").child(
                                    Button::new("agent")
                                        .variant(Variant::ChipBare)
                                        .label("GLM53")
                                        .children(word(level, cx))
                                        .tooltip(format!("GLM53, effort: {}", LEVELS[level].0))
                                        .on_click(cx.listener(|g, _, _, cx| {
                                            g.level = (g.level + 1) % LEVELS.len();
                                            cx.notify();
                                        })),
                                ),
                            )
                            .child(
                                tag("composer-send").child(
                                    IconButton::new("send", Icon::ArrowRight, "Send")
                                        .style(IconStyle::Send)
                                        .disabled(empty),
                                ),
                            ),
                    ),
            )
            .child(small(
                "Click the agent to step through the effort levels.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(7.0))
                    .text_size(u(13.0))
                    .line_height(u(19.5))
                    .text_color(cx.theme().text_2)
                    .child(div().flex().children(
                        LEVELS.map(|(name, _)| {
                            div().flex_1().flex_basis(px(0.)).child(small(name, cx))
                        }),
                    ))
                    .child(div().flex().children((0..LEVELS.len()).map(|i| {
                        div()
                            .flex()
                            .flex_1()
                            .flex_basis(px(0.))
                            .items_center()
                            .gap(u(5.25))
                            .child("GLM53")
                            .children(word(i, cx))
                    }))),
            )
    }

    fn core(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let variants = [
            ("primary", Variant::Primary),
            ("ghost", Variant::Ghost),
            ("plain", Variant::Plain),
            ("danger", Variant::Danger),
            ("toolbar", Variant::Toolbar),
        ];
        let buttons = field_card("Button", cx)
            .child(head("Button"))
            .child(columns(cx))
            .children(variants.map(|(name, variant)| {
                row(
                    kind(name, cx),
                    STATES.map(|(state, force, off)| {
                        tag(format!("button-{name}-{state}"))
                            .child(
                                Button::new(SharedString::from(format!("{name}-{state}")))
                                    .variant(variant)
                                    .label(if variant == Variant::Danger {
                                        "Delete"
                                    } else {
                                        "Save"
                                    })
                                    .force(force)
                                    .disabled(off),
                            )
                            .into_any_element()
                    }),
                )
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.5))
                    .child(kind("small", cx).w(u(98.0)))
                    .child(
                        tag("button-small-add").child(
                            Button::new("small-add")
                                .small()
                                .variant(Variant::Primary)
                                .label("Add project"),
                        ),
                    )
                    .child(
                        tag("button-small-cancel")
                            .child(Button::new("small-cancel").small().label("Cancel")),
                    ),
            );

        let styles = [
            ("plain", IconStyle::Plain, Icon::ShieldCheck),
            ("danger", IconStyle::Danger, Icon::X),
            ("outline", IconStyle::Outline, Icon::Plus),
            ("send", IconStyle::Send, Icon::ArrowRight),
        ];
        let icons = field_card("Icon button", cx)
            .child(head("Icon button"))
            .child(columns(cx))
            .children(styles.map(|(name, style, icon)| {
                // This row is a pixel taller than the others.
                let lead = if style == IconStyle::Outline {
                    1.0
                } else {
                    0.0
                };
                row(
                    kind(name, cx),
                    STATES.map(|(state, force, off)| {
                        tag(format!("icon-{name}-{state}"))
                            .child(
                                IconButton::new(
                                    SharedString::from(format!("i-{name}-{state}")),
                                    icon,
                                    name,
                                )
                                .style(style)
                                .when(style == IconStyle::Send, |b| b.size(32.0))
                                .force(force)
                                .disabled(off),
                            )
                            .into_any_element()
                    }),
                )
                .pt(u(lead))
            }));

        let fields = field_card("Text field", cx)
            .child(head("Text field"))
            .child(
                tag("field-name").child(
                    TextField::new(&self.name)
                        .label("Name")
                        .hint("A hint under the field."),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap(u(10.5))
                    .child(
                        tag("field-focus").flex_1().child(
                            TextField::new(&self.focused)
                                .label("Focus")
                                .forced_focus(true),
                        ),
                    )
                    .child(
                        tag("field-disabled").flex_1().child(
                            TextField::new(&self.disabled)
                                .label("Disabled")
                                .disabled(true),
                        ),
                    ),
            )
            .child(tag("field-multi").child(TextField::new(&self.prompt).label("Multiline")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.0))
                    .child(
                        tag("field-note")
                            .flex_1()
                            .child(TextField::new(&self.note).row()),
                    )
                    .child(tag("field-add").child(Button::new("add-note").tall().label("Add"))),
            );

        let time = field_card("Time field", cx)
            .child(head("Time field"))
            .child(
                tag("time").child(
                    TimeField::new("time", self.time.clone())
                        .pending(
                            self.pending.clone(),
                            cx.processor(|g, p: Option<String>, _, cx| {
                                g.pending = p.map(Into::into);
                                cx.notify();
                            }),
                        )
                        .on_change(cx.processor(|g, v: String, _, cx| {
                            g.time = v.into();
                            cx.notify();
                        })),
                ),
            );

        let dropdown = field_card("Dropdown", cx).child(head("Dropdown")).child(
            tag("picker").max_w(u(320.0)).child(
                OptionPicker::new(
                    "repeats",
                    "Repeats",
                    vec![
                        Choose::new("Every day"),
                        Choose::new("Every week").hint("On one day of the week."),
                        Choose::new("Once"),
                    ],
                    self.picked,
                )
                .on_pick(cx.processor(|g, i, _, cx| {
                    g.picked = i;
                    cx.notify();
                })),
            ),
        );

        let empty = field_card("Empty state", cx)
            .child(head("Empty state"))
            .child(
                tag("empty").child(
                    EmptyState::new(
                        Icon::NotePencil,
                        "No notes yet",
                        "Notes here start every new conversation.",
                    )
                    .compact()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(8.0))
                            .mt(u(10.5))
                            .w_full()
                            .max_w(u(380.0))
                            .child(div().flex_1().child(TextField::new(&self.empty_note).row()))
                            .child(Button::new("add-empty").tall().label("Add")),
                    ),
                ),
            );

        vec![
            self.composer(window, cx).into_any_element(),
            buttons.into_any_element(),
            icons.into_any_element(),
            fields.into_any_element(),
            time.into_any_element(),
            dropdown.into_any_element(),
            empty.into_any_element(),
        ]
    }

    fn more(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let line = || div().flex().flex_wrap().items_center().gap(u(10.5));
        let chips = [
            ("Chip", Variant::Chip),
            ("Plain", Variant::ChipPlain),
            ("Solid", Variant::ChipSolid),
            ("Mode", Variant::ChipMode),
            ("Brand", Variant::ChipBrand),
            ("Bare", Variant::ChipBare),
            ("Answer now", Variant::AnswerNow),
            ("Run it", Variant::Mode),
        ];
        let chip_rows = STATES.map(|(state, force, off)| {
            line()
                .child(kind(state, cx).w(u(70.0)))
                .children(chips.map(|(name, v)| {
                    Button::new(SharedString::from(format!("c-{name}-{state}")))
                        .variant(v)
                        .label(name)
                        .force(force)
                        .disabled(off)
                }))
        });
        let switches = line().children(STATES.iter().flat_map(|(state, force, off)| {
            [false, true].map(|on| {
                Switch::new(SharedString::from(format!("s-{state}-{on}")), on, *state)
                    .force(*force)
                    .disabled(*off)
            })
        }));
        let marks = line()
            .child(Spinner::new("spin"))
            .child(Mark::new(MarkKind::Working))
            .child(Mark::new(MarkKind::NeedsYou))
            .child(Mark::new(MarkKind::Background))
            .child(Mark::new(MarkKind::Finished))
            .child(Pill::new(Tone::Ok, "Ready"))
            .child(Pill::new(Tone::Warn, "Waiting"))
            .child(Pill::new(Tone::Crit, "Failed"))
            .child(Pill::new(Tone::Mute, "Off"))
            .child(CodeBadge::new(true, "exit 0"))
            .child(CodeBadge::new(false, "exit 1"))
            .child(CopyButton::new("copy", "Copied text", "Copy"))
            .child(Button::new("loading").label("Loading").loading(true))
            .child(RowMenu::new("row-menu", |_, _| {}).on_rename(|_, _| {}));
        let logos = line()
            .gap(u(21.0))
            .child(Logo::new(26.0))
            .child(Logo::new(40.0))
            .child(
                div()
                    .p(u(14.0))
                    .rounded(u(12.0))
                    .bg(cx.theme().onboard_bg)
                    .child(Logo::new(84.0).panel().wordmark(false)),
            );
        let slider = Slider::new("slider", 5, self.step, "Temperature").on_change(cx.processor(
            |g, i, _, cx| {
                g.step = i;
                cx.notify();
            },
        ));
        let value = ["Auto", "0.20", "0.50", "0.80", "1"][self.step];
        let toggle =
            Switch::new("toggle", self.on, "Web search").on_change(cx.processor(|g, on, _, cx| {
                g.on = on;
                cx.notify();
            }));
        let icons = line()
            .gap(u(10.5))
            .children(Icon::ALL.iter().map(|i| i.size(16.0)));
        let toasts = [
            (ToastKind::Error, "The model server answered 500."),
            (ToastKind::Warn, "The agent has no key set."),
            (ToastKind::Connection, "Lost the connection to the server."),
            (ToastKind::Info, "The session was compacted."),
            (ToastKind::Ok, "Saved."),
        ];
        let toast_list = div().flex().flex_col().gap(u(8.0)).w(u(380.0)).children(
            toasts.iter().enumerate().map(|(id, (kind, text))| {
                ToastCard::new(Toast {
                    id,
                    kind: *kind,
                    text: (*text).into(),
                })
            }),
        );

        vec![
            field_card("Chips", cx)
                .child(head("Chips"))
                .children(chip_rows)
                .into_any_element(),
            field_card("Switch", cx)
                .child(head("Switch"))
                .child(switches)
                .child(line().child(toggle).child("Click to slide"))
                .into_any_element(),
            field_card("Slider", cx)
                .child(head("Slider"))
                .child(SamplingSlider::new(
                    slider,
                    "Temperature",
                    value,
                    "Higher values vary the reply more.",
                ))
                .into_any_element(),
            field_card("Marks", cx)
                .child(head("Marks and badges"))
                .child(marks)
                .into_any_element(),
            field_card("Logo", cx)
                .child(head("Logo"))
                .child(logos)
                .into_any_element(),
            field_card("Icons", cx)
                .child(head("Icons"))
                .child(icons)
                .into_any_element(),
            field_card("Toasts", cx)
                .child(head("Toasts"))
                .child(toast_list)
                .into_any_element(),
        ]
    }

    fn overlay_page(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let close = cx.processor(|g, _: (), _, cx| {
            g.popover = false;
            cx.notify();
        });
        let toggle = cx.listener(|g, _, _, cx| {
            g.popover = !g.popover;
            cx.notify();
        });
        let popover = Popover::new(
            "add-menu",
            Button::new("open-popover")
                .variant(Variant::Chip)
                .icon(Icon::Plus)
                .label("Add")
                .on_click(toggle),
        )
        .open(self.popover)
        .width(250.0)
        .on_close(move |w, cx| close((), w, cx))
        .child(
            MenuRow::new("attach", "Attach a file")
                .tile(Icon::Paperclip)
                .hint("Up to five."),
        )
        .child(separator(cx))
        .child(Label::popover_head("Tools"))
        .child(
            MenuRow::new("web", "Web search")
                .icon(Icon::Globe)
                .meta(Switch::new("web-switch", self.on, "Web search")),
        )
        .child(
            MenuRow::new("plan", "Plan first")
                .icon(Icon::ListChecks)
                .checked(true),
        )
        .child(
            MenuRow::new("gone", "Disabled row")
                .icon(Icon::Plug)
                .disabled(true),
        )
        .child(MenuRow::new("del", "Delete").icon(Icon::Trash).danger());

        let right_click = tag("context")
            .id("context-area")
            .p(u(14.0))
            .rounded(u(12.0))
            .border(u(1.0))
            .border_color(cx.theme().hair)
            .child("Right click here for the context menu.")
            .context_items(|_, _| {
                vec![
                    MenuItem::new("Copy", Icon::Copy, |_, _| {}),
                    MenuItem::new("Download", Icon::DownloadSimple, |_, _| {}),
                    MenuItem::new("Delete", Icon::Trash, |_, _| {}).danger(),
                ]
            });

        let actions = div()
            .flex()
            .gap(u(7.0))
            .child(
                Button::new("open-dialog")
                    .label("Dialog")
                    .on_click(cx.listener(|g, _, _, cx| {
                        g.dialog = true;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("open-confirm")
                    .label("Confirm")
                    .on_click(|_, window, cx| {
                        ask(window, cx);
                    }),
            )
            .child(Button::new("toast").label("Toast").on_click(|_, _, cx| {
                toast(cx, ToastKind::Ok, "Saved.", false);
            }));

        let mut out = vec![
            div()
                .flex()
                .items_start()
                .child(popover)
                .h(u(300.0))
                .into_any_element(),
            right_click.into_any_element(),
            actions.into_any_element(),
        ];
        if self.dialog {
            let close = cx.processor(|g, _: (), _, cx| {
                g.dialog = false;
                cx.notify();
            });
            let listed = cx.processor(|g, _: (), _, cx| {
                g.listing = true;
                cx.notify();
            });
            let detail = div()
                .flex()
                .flex_col()
                .gap(u(11.0))
                .p(u(20.0))
                .child(head("Agent"))
                .child(TextField::new(&self.name).label("Name"));
            out.push(
                SplitDialog::new("agents", "Agents", "Agents", detail, move |w, cx| {
                    close((), w, cx)
                })
                .listing(self.listing, move |w, cx| listed((), w, cx))
                .rail(RailRow::new("r1", "GLM53").icon(Icon::Robot).active(true))
                .rail(RailRow::new("r2", "Local").icon(Icon::Robot))
                .rail(RailRow::add("radd", "New agent"))
                .into_any_element(),
            );
        }
        out
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut sections = match self.page {
            Page::Core => self.core(window, cx),
            Page::More => self.more(cx),
            Page::Overlays => self.overlay_page(cx),
        };
        if let Some(name) = self.section {
            // The order of the core page, after the composer.
            let at = SECTIONS
                .iter()
                .position(|s| *s == name)
                .map_or(0, |i| i + 1);
            let card = sections.swap_remove(at);
            sections = vec![
                tag(format!("gallery.{name}"))
                    .flex()
                    .flex_col()
                    .child(card)
                    .into_any_element(),
            ];
        }
        let hair = cx.theme().hair;
        let header = tag("header")
            .flex_shrink_0()
            .border_b(u(1.0))
            .border_color(hair)
            .px(u(21.0))
            .py(u(10.5))
            .medium()
            .text_size(u(16.0))
            .line_height(u(24.0))
            .child("Components");
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(header)
            .child(
                div().flex_1().min_h(px(0.)).child(
                    Scroll::new("page").child(
                        div().flex().justify_center().flex_shrink_0().child(
                            tag("main")
                                .flex()
                                .flex_col()
                                .w_full()
                                .max_w(u(820.0))
                                .gap(u(28.0))
                                .px(u(21.0))
                                .pt(u(28.0))
                                .pb(u(140.0))
                                .children(sections),
                        ),
                    ),
                ),
            );
        let body = div()
            .size_full()
            .child(body)
            .child(ui::overlays(window, cx));
        shell::frame(body, window, cx)
    }
}

struct Options {
    page: Page,
    dark: bool,
    plan: bool,
    shot: Option<String>,
    open: Option<String>,
    scene: Option<String>,
    size: (f32, f32),
}

fn options() -> Options {
    let mut args = std::env::args().skip(1);
    let mut o = Options {
        page: Page::Core,
        dark: false,
        plan: false,
        shot: None,
        open: None,
        scene: None,
        size: (900.0, 1900.0),
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dark" => o.dark = true,
            "--plan" => o.plan = true,
            "--shot" => o.shot = args.next(),
            "--open" => o.open = args.next(),
            "--scene" => o.scene = args.next(),
            "--page" => {
                o.page = match args.next().as_deref() {
                    Some("more") => Page::More,
                    Some("overlays") => Page::Overlays,
                    _ => Page::Core,
                }
            }
            "--size" => {
                if let Some((w, h)) = args.next().as_deref().and_then(|s| s.split_once('x')) {
                    o.size = (w.parse().unwrap_or(900.0), h.parse().unwrap_or(1900.0));
                }
            }
            other => eprintln!("Unknown argument: {other}"),
        }
    }
    o
}

fn setup(o: &Options, cx: &mut App) {
    shell::init(cx).expect("the bundled fonts load");
    if o.plan {
        theme::set_plan(cx, true);
    }
}

fn main() {
    let o = options();
    if o.shot.is_some() {
        shot(o);
        return;
    }
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx: &mut App| {
            setup(&o, cx);
            let mut options = shell::window_options(cx);
            options.titlebar = None;
            let (page, dark, scene) = (o.page, o.dark, o.scene.clone());
            let appear = move |window: &mut Window, cx: &mut App| {
                theme::follow_system(window, cx).detach();
                if dark {
                    theme::set_pref(cx, SchemePref::Dark);
                }
            };
            match scene {
                Some(name) => {
                    cx.open_window(options, move |window, cx| {
                        appear(window, cx);
                        let view = cx.new(|cx| scenes::Scene::new(name, window, cx));
                        view.update(cx, |s, cx| s.start(window, cx));
                        view
                    })
                    .detach();
                }
                None => {
                    cx.open_window(options, move |window, cx| {
                        appear(window, cx);
                        cx.new(|cx| Gallery::new(page, window, cx))
                    })
                    .detach();
                }
            }
            cx.activate(true);
        });
}

#[cfg(not(feature = "shot"))]
fn shot(_: Options) {
    eprintln!("Build with --features shot to write screenshots");
    std::process::exit(2);
}

/// Renders offscreen at 2x, and writes the layout beside the image in the
/// comparison tool's format.
#[cfg(feature = "shot")]
fn shot(o: Options) {
    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
        PlatformInput,
    };
    use std::sync::Arc;

    let out = o.shot.clone().expect("a file to write");
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(ui::Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        setup(&o, cx);
        cx.set_reduce_motion(true);
        if o.dark {
            theme::set_pref(cx, SchemePref::Dark);
        }
    });
    let mut size_ = gpui::size(px(o.size.0), px(o.size.1));
    let window: AnyWindowHandle = match o.scene.clone() {
        Some(name) => {
            size_ = scenes::window_size(&name).expect("a scene of that name");
            let window = cx
                .open_window(size_, |window, cx| {
                    cx.new(|cx| scenes::Scene::new(name, window, cx))
                })
                .expect("a headless window");
            cx.update_window(window.into(), |view, window, cx| {
                let scene = view.downcast::<scenes::Scene>().expect("the root view");
                scene.update(cx, |s, cx| s.start(window, cx));
            })
            .expect("the window is open");
            window.into()
        }
        None => {
            let page = o.page;
            cx.open_window(size_, |window, cx| {
                cx.new(|cx| Gallery::new(page, window, cx))
            })
            .expect("a headless window")
            .into()
        }
    };
    let draw = |cx: &mut HeadlessAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, w, _| w.refresh()).unwrap();
    };
    draw(&mut cx);
    cx.capture_screenshot(window).expect("a frame");
    if let Some((position, right)) = o.scene.as_deref().and_then(scenes::action) {
        let button = if right {
            MouseButton::Right
        } else {
            MouseButton::Left
        };
        let modifiers = Modifiers::default();
        let events = [
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button,
                modifiers,
                click_count: 1,
            }),
        ];
        for event in events {
            cx.update_window(window, |_, w, cx| {
                w.dispatch_event(event, cx);
            })
            .unwrap();
            draw(&mut cx);
        }
    }
    // Icons rasterise on background tasks, so draw until settled.
    let mut image = None;
    for _ in 0..5 {
        cx.advance_clock(std::time::Duration::from_millis(400));
        draw(&mut cx);
        image = Some(cx.capture_screenshot(window).expect("a frame"));
    }
    let image = image.expect("drawn");
    let (width, height) = image.dimensions();
    image_file(&out, width, height, image.as_raw());
    let (boxes, lines) = cx
        .update_window(window, |_, w, _| (w.debug_bounds_all(), w.painted_text()))
        .unwrap();
    let marks: Vec<_> = boxes
        .into_iter()
        .map(|(name, b)| {
            let rect = [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from);
            serde_json::json!({ "name": name, "box": rect })
        })
        .collect();
    let lines: Vec<_> = lines
        .into_iter()
        .map(|(text, origin, width)| {
            (text, f32::from(origin.x), f32::from(origin.y), f32::from(width))
        })
        .filter(|(text, x, base, _)| {
            !text.trim().is_empty()
                && *base > 0.0
                && *base < f32::from(size_.height) + 4.0
                && *x < f32::from(size_.width)
        })
        .map(|(text, x, base, w)| {
            serde_json::json!({ "text": text.trim_end(), "x": x, "w": w, "base": base })
        })
        .collect();
    let dump = serde_json::json!({
        "width": f32::from(size_.width),
        "height": f32::from(size_.height),
        "scale": 2,
        "marks": marks,
        "lines": lines,
    });
    std::fs::write(
        std::path::Path::new(&out).with_extension("json"),
        dump.to_string(),
    )
    .expect("written");
    println!("{out} {width}x{height}");
}

#[cfg(feature = "shot")]
fn image_file(path: &str, width: u32, height: u32, rgba: &[u8]) {
    let file = std::fs::File::create(path).expect("writable");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(rgba))
        .expect("written");
}
