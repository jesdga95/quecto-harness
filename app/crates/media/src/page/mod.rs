//! A model-written HTML page. While the source arrives, a shell of ours draws
//! its markup and styles with every script taken out. The page's scripts run
//! once, in a view of their own, when the source is complete.

mod gate;
pub(crate) mod web;

use std::{fs::File, io::Read as _, rc::Rc, time::Duration};

use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    Action, App, Context, FocusHandle, Focusable, IntoElement, NativeView, ParentElement, Pixels,
    Render, SharedString, Styled, Task, Window, canvas, div, rgb,
};
use objc2::MainThreadMarker;
use theme::{ActiveTheme, u};

use crate::document::{live_document, post_script, run_document};
use crate::markup::without_open_tag;
use crate::native::{Frame, framed};
use web::{Event, MEMORY_LIMIT, Web};

/// How long the old view covers a new one that never reports it has loaded.
const SWAP_LIMIT: Duration = Duration::from_secs(1);

/// How many times a page's colour is read after it changes.
const LOOKS: u8 = 3;

/// Why a page was taken down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    Left,
    Memory,
    Died,
    Unavailable(SharedString),
}

impl Stopped {
    pub fn message(&self) -> SharedString {
        match self {
            Self::Left => {
                "The page tried to open another address and was stopped. Reload to run it again."
                    .into()
            }
            Self::Memory => {
                "The page used too much memory and was stopped. Reload to run it again.".into()
            }
            Self::Died => "The page stopped working. Reload to run it again.".into(),
            Self::Unavailable(why) => why.clone(),
        }
    }
}

struct Surface {
    id: u64,
    web: Web,
    view: NativeView,
    /// The source the run document holds. `None` is the live shell.
    held: Option<SharedString>,
    load_requested: bool,
    loaded: bool,
    posted: Option<String>,
    /// The page's own colour, shown where it has not been drawn yet.
    colour: Option<u32>,
    /// How many more times to look at it.
    looks: u8,
}

pub struct PageView {
    source: SharedString,
    complete: bool,
    clip: bool,
    frame: Frame,
    surface: Option<Surface>,
    /// The view being replaced, which covers the new one until that has drawn.
    old: Option<Surface>,
    stopped: Option<Stopped>,
    ready: bool,
    next_id: u64,
    events: mpsc::UnboundedSender<(u64, Event)>,
    reserved: Vec<fn(&NativeView)>,
    swap: Option<Task<()>>,
    _tasks: [Task<()>; 3],
}

fn nonce() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn reserve<A: Action>(view: &NativeView) {
    view.reserve_action::<A>();
}

impl PageView {
    /// `clip` draws only what fits and never scrolls.
    pub fn new(clip: bool, cx: &mut Context<Self>) -> Self {
        let (events, mut received) = mpsc::unbounded::<(u64, Event)>();
        let listen = cx.spawn(async move |this, cx| {
            while let Some((id, event)) = received.next().await {
                if this
                    .update(cx, |this, cx| this.on_event(id, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let prepare = cx.spawn(async move |this, cx| {
            let result = match MainThreadMarker::new() {
                Some(mtm) => web::rules(mtm)
                    .await
                    .unwrap_or_else(|_| Err("The page could not be isolated.".into())),
                None => Err("The page could not be isolated.".into()),
            };
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.ready = true,
                    Err(why) => this.stopped = Some(Stopped::Unavailable(why.into())),
                }
                cx.notify();
            })
            .ok();
        });
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                if this.update(cx, |this, cx| this.watch(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            source: SharedString::default(),
            complete: false,
            clip,
            frame: Frame::default(),
            surface: None,
            old: None,
            stopped: None,
            ready: false,
            next_id: 0,
            events,
            reserved: Vec::new(),
            swap: None,
            _tasks: [listen, prepare, watch],
        }
    }

    pub fn set_source(
        &mut self,
        source: impl Into<SharedString>,
        complete: bool,
        cx: &mut Context<Self>,
    ) {
        let source = source.into();
        if source == self.source && complete == self.complete {
            return;
        }
        // Different text is a new page, loaded on purpose.
        if !matches!(self.stopped, Some(Stopped::Unavailable(_))) {
            self.stopped = None;
        }
        (self.source, self.complete) = (source, complete);
        cx.notify();
    }

    /// Runs the page's scripts again from the start.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        (self.surface, self.old, self.stopped) = (None, None, None);
        cx.notify();
    }

    pub fn set_frame(&mut self, frame: Frame) {
        self.frame = frame;
    }

    pub fn stopped(&self) -> Option<&Stopped> {
        self.stopped.as_ref()
    }

    /// Makes key bindings for `A` apply while the page has the keyboard.
    pub fn reserve_action<A: Action>(&mut self) {
        self.reserved.push(reserve::<A>);
        for surface in self.surface.iter().chain(&self.old) {
            reserve::<A>(&surface.view);
        }
    }

    fn stop(&mut self, why: Stopped, cx: &mut Context<Self>) {
        (self.surface, self.old, self.swap) = (None, None, None);
        self.stopped = Some(why);
        cx.notify();
    }

    fn on_event(&mut self, id: u64, event: Event, cx: &mut Context<Self>) {
        let Some(surface) = self.surface.as_mut().filter(|s| s.id == id) else {
            return;
        };
        match event {
            Event::Loaded => {
                surface.loaded = true;
                surface.looks = LOOKS;
                (self.old, self.swap) = (None, None);
                cx.notify();
            }
            // The live shell runs nothing of the page's, so it stays up.
            Event::Left(_) if surface.held.is_none() => {}
            Event::Left(_) => self.stop(Stopped::Left, cx),
            Event::Died => self.stop(Stopped::Died, cx),
            Event::Colour(colour) => {
                if surface.colour.replace(colour) != Some(colour) {
                    cx.notify();
                }
            }
        }
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        if let Some(surface) = self.surface.as_mut().filter(|s| s.looks > 0) {
            surface.looks -= 1;
            surface.web.ask_colour();
        }
        if let Some(surface) = self
            .surface
            .as_ref()
            .filter(|s| s.held.is_some() && s.loaded)
        {
            surface.web.ask_left();
        }
        let over = self
            .surface
            .iter()
            .chain(&self.old)
            .any(|s| s.web.footprint().is_some_and(|bytes| bytes > MEMORY_LIMIT));
        if over {
            self.stop(Stopped::Memory, cx);
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<Surface> {
        let mtm =
            MainThreadMarker::new().ok_or_else(|| anyhow::anyhow!("Not on the main thread."))?;
        self.next_id += 1;
        let (id, events) = (self.next_id, self.events.clone());
        let web = Web::new(
            mtm,
            true,
            Rc::new(move |event| {
                events.unbounded_send((id, event)).ok();
            }),
        )?;
        // SAFETY: A new `NSView` in no hierarchy, which only GPUI places.
        let view = unsafe { NativeView::new(web.view(), window, cx) }?;
        for reserve in &self.reserved {
            reserve(&view);
        }
        Ok(Surface {
            id,
            web,
            view,
            held: self.complete.then(|| self.source.clone()),
            load_requested: false,
            loaded: false,
            posted: None,
            colour: None,
            looks: 0,
        })
    }

    /// Makes the view match the source. The same text arriving again leaves a
    /// running page alone.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready || self.stopped.is_some() {
            return;
        }
        let wanted = self.complete.then_some(&self.source);
        if self
            .surface
            .as_ref()
            .is_none_or(|s| s.held.as_ref() != wanted)
        {
            match self.create(window, cx) {
                Ok(new) => {
                    let replaced = self.surface.replace(new);
                    if let Some(replaced) = replaced.filter(|s| s.loaded) {
                        if replaced.view.focus_handle(cx).is_focused(window)
                            && let Some(new) = &self.surface
                        {
                            window.focus(&new.view.focus_handle(cx), cx);
                        }
                        self.old = Some(replaced);
                    }
                }
                Err(error) => return self.stop(Stopped::Unavailable(error.to_string().into()), cx),
            }
        }
        let zoom = cx.theme().zoom();
        let paper = cx.theme().paper;
        let Some(surface) = &mut self.surface else {
            return;
        };
        surface.web.set_zoom(zoom);
        surface
            .view
            .set_background(surface.colour.map_or(paper, |c| rgb(c).into()), cx);
        if surface.held.is_none() && surface.loaded {
            let markup = without_open_tag(&self.source);
            if surface.posted.as_deref() != Some(markup) {
                surface.web.eval(&post_script(markup));
                surface.posted = Some(markup.to_string());
                surface.looks = LOOKS;
            }
        }
    }

    /// Loads the document once the view has a size, so that a script sizing a
    /// canvas as it starts does not find a window of nothing.
    fn load(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(surface) = self
            .surface
            .as_mut()
            .filter(|s| s.id == id && !s.load_requested)
        else {
            return;
        };
        surface.load_requested = true;
        let html = match &surface.held {
            Some(source) => run_document(source, self.clip),
            None => match nonce() {
                Ok(nonce) => live_document(&nonce),
                Err(error) => return self.stop(Stopped::Unavailable(error.to_string().into()), cx),
            },
        };
        surface.web.load(&html);
        if self.old.is_some() {
            self.swap = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SWAP_LIMIT).await;
                this.update(cx, |this, cx| {
                    this.old = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }
}

/// Looks into a running page, for the isolation checks.
#[cfg(feature = "gate")]
impl PageView {
    /// Runs a script in the host document, which the page cannot reach into.
    pub fn query(&self, script: &str, done: impl Fn(String) + 'static) {
        match &self.surface {
            Some(surface) => surface.web.query(script, done),
            None => done("no view".into()),
        }
    }

    /// Loads a document with no policy or frame of ours around it, to check
    /// what the web view refuses on its own.
    pub fn load_raw(&self, html: &str) {
        if let Some(surface) = &self.surface {
            surface.web.load(html);
        }
    }

    pub fn pid(&self) -> i32 {
        self.surface.as_ref().map_or(0, |s| s.web.pid())
    }

    pub fn loaded(&self) -> bool {
        self.surface.as_ref().is_some_and(|s| s.loaded)
    }

    pub fn footprint(&self) -> Option<u64> {
        self.surface.as_ref().and_then(|s| s.web.footprint())
    }
}

/// The handle of the view on screen, for giving it the keyboard.
impl Focusable for PageView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.surface {
            Some(surface) => surface.view.focus_handle(cx),
            None => cx.focus_handle(),
        }
    }
}

impl Render for PageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        let t = cx.theme();
        let root = div().relative().size_full().bg(t.page);
        if let Some(stopped) = &self.stopped {
            return root.child(
                div()
                    .p(u(20.0))
                    .text_size(u(13.0))
                    .text_color(t.muted)
                    .child(stopped.message()),
            );
        }
        let Some(surface) = &self.surface else {
            return root;
        };
        // The paper is the web view's own, so nothing is painted under it here.
        let mut root = div()
            .relative()
            .size_full()
            .child(framed(&surface.view, self.frame));
        if let Some(old) = &self.old {
            root = root.child(framed(&old.view, self.frame));
        }
        if !surface.load_requested {
            let (id, this) = (surface.id, cx.entity());
            root = root.child(
                canvas(
                    move |bounds, window, _| {
                        if bounds.size.width > Pixels::ZERO && bounds.size.height > Pixels::ZERO {
                            // The view is placed when this frame is drawn.
                            window.on_next_frame(move |_, cx| {
                                this.update(cx, |this, cx| this.load(id, cx));
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        }
        root
    }
}
