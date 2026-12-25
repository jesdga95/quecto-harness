//! Drives the screen against a running server: a turn with a tool to allow, a
//! streamed reply, a question, a stop and a steer. Takes the server's address
//! and a folder for the captures. Needs the `parity/capture` feature.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use composer::Composer;
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Context, Entity, IntoElement, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Render, ScrollDelta, ScrollEvent,
    Window, WindowBounds, WindowOptions, point, px, size,
};
use root::{Options, Root, Slots};
use state::Store;
use state::client::{TranscriptItem as Item, TurnStatus};
use transcript::TranscriptView;

struct Frame {
    root: Entity<Root>,
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        shell::frame(self.root.clone(), window, cx)
    }
}

/// The frame with the transcript and the composer in it.
fn assemble(store: Store, window: &mut Window, cx: &mut App) -> Entity<Root> {
    cx.set_global(store.clone());
    let transcript = cx.new(|cx| TranscriptView::new(store.clone(), window, cx));
    let composer = cx.new(|cx| Composer::new(store.clone(), window, cx));
    let slots = Slots {
        transcript: Some(transcript.into()),
        composer: Some(composer.into()),
        ..Default::default()
    };
    let root = cx.new(|cx| Root::new(store.clone(), slots, Options::default(), window, cx));
    store.init(cx);
    root
}

struct Driver {
    window: AnyWindowHandle,
    store: Store,
    out: PathBuf,
    cx: AsyncApp,
}

impl Driver {
    async fn pause(&self, ms: u64) {
        self.cx
            .background_executor()
            .timer(Duration::from_millis(ms))
            .await;
    }

    async fn wait(&mut self, what: &str, done: impl Fn(&Store, &App) -> bool) -> bool {
        for _ in 0..600 {
            let store = self.store.clone();
            if self.cx.update(|cx| done(&store, cx)) {
                println!("ok    {what}");
                return true;
            }
            self.pause(50).await;
        }
        println!("FAIL  {what}");
        false
    }

    async fn shot(&mut self, name: &str) {
        self.pause(250).await;
        let path = self.out.join(format!("{name}.png"));
        let saved = self.cx.update_window(self.window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            window.render_to_image()
        });
        match saved {
            Ok(Ok(image)) => {
                if let Err(e) = image.save(&path) {
                    println!("FAIL  save {name}: {e}");
                }
            }
            other => println!("FAIL  capture {name}: {:?}", other.map(|r| r.map(|_| ()))),
        }
    }

    fn bounds(&mut self, prefix: &str) -> Option<(String, gpui::Bounds<gpui::Pixels>)> {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.debug_bounds_all()
            })
            .ok()?
            .into_iter()
            .rfind(|(n, _)| n.starts_with(prefix))
    }

    async fn click(&mut self, prefix: &str) {
        self.pause(200).await;
        let Some((name, bounds)) = self.bounds(prefix) else {
            println!("FAIL  no element {prefix}");
            return;
        };
        let position = bounds.center();
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        ] {
            let _ = self.cx.update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            });
            self.pause(50).await;
        }
        println!("click {name}");
    }

    async fn wheel(&mut self, dy: f32) {
        let _ = self.cx.update_window(self.window, |_, window, cx| {
            let across = window.viewport_size().width * 0.55;
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: point(across, px(400.0)),
                    delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
                    ..Default::default()
                }),
                cx,
            );
        });
        self.pause(100).await;
    }

    async fn send(&mut self, text: &str) {
        let store = self.store.clone();
        drop(
            self.cx
                .update(|cx| store.send(text.to_owned(), Vec::new(), cx)),
        );
        self.pause(100).await;
    }

    async fn key(&mut self, key: &str) {
        let key =
            gpui::Keystroke::parse_with_os(key, gpui::OperatingSystem::Mac).expect("a keystroke");
        let _ = self.cx.update_window(self.window, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_keystroke(key, cx);
        });
        self.pause(60).await;
    }

    async fn write(&mut self, text: &str) {
        for c in text.chars() {
            let key = if c == ' ' {
                "space".to_owned()
            } else {
                c.to_string()
            };
            self.key(&key).await;
        }
    }

    fn open(&mut self) -> Vec<String> {
        let store = self.store.clone();
        self.cx.update(|cx| {
            let session = store.session.read(cx);
            session.open_permissions().map(|p| p.id.clone()).collect()
        })
    }

    async fn idle(&mut self, what: &str) -> bool {
        self.pause(300).await;
        self.wait(what, |s, cx| s.session.read(cx).status == TurnStatus::Idle)
            .await
    }

    async fn asked(&mut self, what: &str) -> bool {
        self.wait(what, |s, cx| {
            s.session.read(cx).open_permissions().next().is_some()
        })
        .await
    }

    /// Scrolls up until a message's bubble sits near the top, then checks it
    /// stays there through a change of width.
    fn top_of(&mut self, name: &str) -> Option<f32> {
        self.bounds(name).map(|(_, b)| f32::from(b.origin.y))
    }

    async fn resize(&mut self, width: f32) {
        let _ = self.cx.update_window(self.window, |_, window, _| {
            window.resize(size(px(width), px(860.0)));
        });
        self.pause(700).await;
    }

    async fn cards(&mut self) {
        self.wait("server state loaded", |s, cx| s.app.read(cx).ready)
            .await;
        for n in 1..=4 {
            self.send(&format!("Question number {n}")).await;
            self.idle("earlier turn").await;
        }

        self.send("Run both").await;
        self.asked("first of two cards").await;
        self.pause(600).await;
        println!("note  cards open at once: {}", self.open().len());
        self.shot("c1-two-cards").await;
        self.click("permission.allow:").await;
        self.pause(600).await;
        if self.asked("second card").await {
            self.click("permission.allow:").await;
        }
        self.idle("both calls ran").await;

        self.send("Deny with a reason").await;
        self.asked("card").await;
        self.click("permission.deny:").await;
        self.click("permission.reason:").await;
        self.write("not now").await;
        self.shot("c2-reason").await;
        self.key("enter").await;
        self.idle("denied with a reason").await;

        self.send("Deny without one").await;
        self.asked("card").await;
        self.click("permission.deny:").await;
        self.click("permission.deny:").await;
        self.idle("denied without a reason").await;

        self.send("Allow by key").await;
        self.asked("card").await;
        self.shot("c3-before-keys").await;
        // The Tab binding asks for the active window, which this one is not.
        self.click("permission.prefix:").await;
        for (n, back) in [true, true, false, false, false].into_iter().enumerate() {
            let _ = self.cx.update_window(self.window, |_, window, cx| {
                window.draw(cx).clear(cx);
                if back {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            });
            self.pause(100).await;
            // A key that does nothing, so the focus ring is drawn.
            self.key("f13").await;
            self.shot(&format!("c3-tab{n}")).await;
        }
        self.click("permission.prefix:").await;
        self.key("escape").await;
        self.pause(300).await;
        let held = !self.open().is_empty();
        self.check("escape in the prefix field leaves the card", held);
        self.key("enter").await;
        self.pause(300).await;
        let held = !self.open().is_empty();
        self.check("enter in the prefix field leaves the card", held);
        self.click("transcript.scroller").await;
        self.key("enter").await;
        self.pause(600).await;
        let gone = self.open().is_empty();
        self.check("enter allows with nothing focused", gone);
        self.idle("allowed by key").await;

        self.send("Deny by key").await;
        self.asked("card").await;
        self.click("composer.input").await;
        self.write("hold").await;
        self.key("escape").await;
        self.idle("escape denies with an empty composer").await;

        self.send("Run something slow").await;
        self.asked("card").await;
        self.click("permission.allow:").await;
        self.pause(1500).await;
        self.shot("c4-tool-running").await;
        let store = self.store.clone();
        self.cx.update(|cx| store.stop(cx));
        self.idle("stop while a tool runs").await;
        self.shot("c5-stopped").await;

        self.send("This one fails").await;
        self.idle("the turn fails").await;
        self.shot("c6-failed").await;
        self.click("transcript.resend:").await;
        self.pause(800).await;
        self.idle("send again").await;
        self.shot("c7-resent").await;
        self.click("transcript.edit:").await;
        self.pause(300).await;
        self.shot("c8-editing").await;
        self.write(" once more").await;
        self.key("enter").await;
        self.pause(800).await;
        self.idle("edit and send").await;
        self.shot("c9-edited").await;

        // Reading further up while the width changes and the dock opens.
        let mut row = None;
        for _ in 0..12 {
            self.wheel(260.0).await;
            row = self
                .cx
                .update_window(self.window, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    window.debug_bounds_all()
                })
                .ok()
                .and_then(|all| {
                    all.into_iter().find(|(n, b)| {
                        n.starts_with("transcript.item:u")
                            && (90.0..300.0).contains(&f32::from(b.origin.y))
                    })
                })
                .map(|(n, _)| n);
            if row.is_some() {
                break;
            }
        }
        let Some(row) = row else {
            println!("FAIL  no message to read");
            return;
        };
        self.shot("r1-reading").await;
        let start = self.top_of(&row);
        for (what, width) in [("narrower", 900.0), ("wider", 1500.0), ("back", 1280.0)] {
            self.resize(width).await;
            println!("note  {what}: {start:?} -> {:?}", self.top_of(&row));
            self.shot(&format!("r2-{what}")).await;
        }
        let store = self.store.clone();
        self.cx
            .update(|cx| store.show_section(state::dock::Section::Files, cx));
        self.pause(900).await;
        println!("note  dock open: {start:?} -> {:?}", self.top_of(&row));
        self.shot("r3-dock").await;
        // The narrowest window: a fold above the end can be reached and opened.
        let store = self.store.clone();
        self.cx.update(|cx| store.close_panel(cx));
        self.pause(500).await;
        self.click("transcript.to_end").await;
        self.resize(480.0).await;
        let mut reached = false;
        for _ in 0..40 {
            let fold = self.top_of("transcript.fold:");
            if fold.is_some_and(|y| (90.0..500.0).contains(&y)) {
                reached = true;
                break;
            }
            self.wheel(250.0).await;
        }
        self.check("a fold is reachable in a narrow window", reached);
        self.click("transcript.fold:").await;
        self.shot("r4-narrow-fold").await;
        self.resize(1280.0).await;

        self.click("transcript.to_end").await;
        let store = self.store.clone();
        self.cx
            .update(|cx| store.set_work_mode(client::protocol::WorkMode::Plan, cx));
        self.pause(500).await;
        self.send("Plan the change").await;
        self.wait("plan card", |s, cx| {
            s.session.read(cx).pending_question().is_some()
        })
        .await;
        self.pause(800).await;
        self.shot("p1-plan").await;
        self.click("plan.open").await;
        self.pause(800).await;
        self.shot("p2-plan-open").await;
        self.click("plan.revise").await;
        self.write("also log it").await;
        self.shot("p3-revising").await;
        self.key("enter").await;
        self.pause(1500).await;
        self.wait("plan asked again", |s, cx| {
            s.session.read(cx).pending_question().is_some()
        })
        .await;
        self.pause(800).await;
        self.click("plan.approve").await;
        self.pause(1500).await;
        self.idle("approved and carried out").await;
        self.shot("p4-approved").await;

        let quoted = state::quote::with_quotes(
            &[state::quote::Quote {
                text:
                    "The hub keeps one channel per session, so the second tab replaces the first."
                        .into(),
                note: "Is this still true?".into(),
            }],
            "And this is the question about it.",
        );
        self.send(&quoted).await;
        self.idle("quoted message answered").await;
        let Some((_, from)) = self.bounds("transcript.quoted:") else {
            println!("FAIL  no quoted block");
            return;
        };
        let start = from.origin + point(px(40.0), px(16.0));
        let end = point(from.right() - px(60.0), from.bottom() + px(22.0));
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        ] {
            let _ = self.cx.update_window(self.window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.dispatch_event(event, cx);
            });
            self.pause(120).await;
        }
        self.shot("q1-selected").await;
        let copied = self
            .cx
            .update_window(self.window, |_, window, cx| text::selection(window, cx))
            .ok()
            .flatten();
        println!("note  copied: {:?}", copied.map(|c| c.0));
    }

    fn check(&mut self, what: &str, holds: bool) {
        println!("{}  {what}", if holds { "ok  " } else { "FAIL" });
    }

    async fn run(&mut self) {
        let idle = |s: &Store, cx: &App| s.session.read(cx).status == TurnStatus::Idle;
        let asks = |s: &Store, cx: &App| s.session.read(cx).open_permissions().next().is_some();
        let replying = |s: &Store, cx: &App| {
            let session = s.session.read(cx);
            matches!(session.items.last(), Some(Item::Assistant(a)) if a.streaming && a.text.len() > 150)
        };
        self.wait("server state loaded", |s, cx| s.app.read(cx).ready)
            .await;

        self.send("Fix the hub").await;
        self.wait("permission card", asks).await;
        self.shot("1-permission").await;
        self.click("permission.allow:").await;
        self.wait("reply streaming", replying).await;
        self.shot("2-streaming").await;
        self.wait("reply overflows", |s, cx| {
            matches!(s.session.read(cx).items.last(), Some(Item::Assistant(a)) if a.text.len() > 1700)
        })
        .await;
        self.pause(300).await;
        self.wheel(300.0).await;
        let away = self.bounds("transcript.to_end").is_some();
        self.check("scrolling up lets go of the end", away);
        self.shot("3-scrolled-up").await;
        self.click("transcript.to_end").await;
        self.pause(200).await;
        let back = self.bounds("transcript.to_end").is_none();
        self.check("jump to end follows again", back);
        self.wait("turn ends", idle).await;
        self.shot("4-done").await;
        self.click("transcript.fold:").await;
        self.shot("5-fold-open").await;

        self.send("Ask me which parts need tests").await;
        self.wait("question card", |s, cx| {
            s.session.read(cx).pending_question().is_some()
        })
        .await;
        self.shot("6-question").await;
        self.click("question.option:0").await;
        if self.bounds("question.send").is_some() {
            self.click("question.send").await;
        }
        self.wait("answer ends the turn", idle).await;
        self.shot("7-answered").await;

        self.send("Go on until I stop you").await;
        self.wait("reply streaming", replying).await;
        let store = self.store.clone();
        self.cx.update(|cx| store.stop(cx));
        self.wait("stop ends the turn", idle).await;
        self.shot("8-stopped").await;

        self.send("Work through the list").await;
        self.wait("reply streaming", replying).await;
        self.send("Also check the store").await;
        self.pause(300).await;
        self.shot("9-steer-queued").await;
        self.wait("second permission card", asks).await;
        self.click("permission.allow:").await;
        self.wait("steered turn ends", idle).await;
        self.shot("10-steered").await;
    }
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(url), Some(out)) = (args.next(), args.next()) else {
        anyhow::bail!("Give the server's address and a folder for the captures");
    };
    let cards = args.next().is_some_and(|s| s == "cards");
    let http = client::http::Http::from_url(&url)?;
    let client = client::Client::new(Arc::new(http));
    let out = PathBuf::from(out);
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx: &mut App| {
            shell::init(cx).expect("the fonts and theme load");
            text::init(cx).expect("the text faces load");
            let store = Store::new(client, None, cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    None,
                    size(px(1280.0), px(860.0)),
                    cx,
                )),
                ..Default::default()
            };
            let held = store.clone();
            let window = cx.open_window(options, |window, cx| {
                let root = assemble(held, window, cx);
                cx.new(|_| Frame { root })
            });
            cx.spawn(async move |cx| {
                match window.await {
                    Ok(window) => {
                        let mut driver = Driver {
                            window: window.into(),
                            store,
                            out,
                            cx: cx.clone(),
                        };
                        if cards {
                            driver.cards().await;
                        } else {
                            driver.run().await;
                        }
                    }
                    Err(e) => eprintln!("A window could not be opened: {e:#}"),
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}
