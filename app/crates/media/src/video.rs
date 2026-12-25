//! A video, played by AVKit without controls of its own, and a frame of it for
//! a tile. It opens paused a tenth of the way in, at most three seconds.

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Once},
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow};
use futures::{
    channel::oneshot,
    future::{Either, select},
};
use gpui::{
    Action, App, Context, FocusHandle, Focusable, ImageSource, InteractiveElement as _,
    IntoElement, NativeView, ObjectFit, ParentElement, Render, RenderImage, SharedString,
    StatefulInteractiveElement as _, Styled, StyledImage as _, Task, Window, div, img,
};
use objc2::{
    AnyThread as _, MainThreadMarker, MainThreadOnly as _, rc::Retained, runtime::AnyObject,
};
use objc2_av_foundation::{
    AVAssetImageGenerator, AVAssetTrack, AVMediaTypeVideo, AVPlayer, AVPlayerItem,
    AVPlayerItemStatus, AVURLAsset, AVURLAssetReferenceRestrictionsKey,
};
use objc2_av_kit::{AVPlayerView, AVPlayerViewControlsStyle};
use objc2_core_graphics::{CGContext, CGImage};
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::{
    NSData, NSDataBase64EncodingOptions, NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString,
    NSURL,
};
use theme::{ActiveTheme, u};

use crate::document::video_document;
use crate::native::{Frame, framed};
use crate::page::web::{self, Web};

/// What is measured off a video once it loads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoFacts {
    pub width: u32,
    pub height: u32,
    /// Zero when the file reports none.
    pub seconds: f64,
}

impl VideoFacts {
    /// Where the frame shown before playing is taken.
    fn poster(&self) -> f64 {
        if self.seconds > 0.0 {
            (self.seconds * 0.1).min(3.0)
        } else {
            0.1
        }
    }

    /// `640 × 360 · 0:07`
    pub fn label(&self) -> String {
        let mut label = format!("{} × {}", self.width, self.height);
        if self.seconds > 0.0 {
            let s = self.seconds as u64;
            label += &format!(" · {}:{:02}", s / 60, s % 60);
        }
        label
    }
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    fn VTRegisterSupplementalVideoDecoderIfAvailable(codec: u32);
}

/// A file that may not send the player anywhere else for its media.
fn asset(path: &Path) -> Retained<AVURLAsset> {
    // VP9 is only decoded once it has been asked for.
    static VP9: Once = Once::new();
    // SAFETY: Takes a four character codec code.
    VP9.call_once(|| unsafe {
        VTRegisterSupplementalVideoDecoderIfAvailable(u32::from_be_bytes(*b"vp09"))
    });
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: The option takes a number of restriction bits; all are set.
    unsafe {
        let forbid = NSNumber::new_usize(0xffff);
        let forbid: &AnyObject = forbid.as_ref();
        let options = NSDictionary::from_slices(&[AVURLAssetReferenceRestrictionsKey], &[forbid]);
        AVURLAsset::URLAssetWithURL_options(&url, Some(&options))
    }
}

/// `None` when AVFoundation finds no video in the file that it can decode.
#[allow(deprecated)]
fn facts(asset: &AVURLAsset) -> Option<VideoFacts> {
    // SAFETY: Reads of a local file, which these calls wait for.
    unsafe {
        let kind = AVMediaTypeVideo?;
        let track: Retained<AVAssetTrack> = asset.tracksWithMediaType(kind).firstObject()?;
        if !track.isDecodable() {
            return None;
        }
        let size = track.naturalSize();
        let turn = track.preferredTransform();
        let width = (turn.a * size.width + turn.c * size.height).abs();
        let height = (turn.b * size.width + turn.d * size.height).abs();
        let seconds = asset.duration().seconds();
        Some(VideoFacts {
            width: width.round() as u32,
            height: height.round() as u32,
            seconds: if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            },
        })
    }
}

/// The poster frame, at most `side` pixels on its longer side.
#[allow(deprecated)]
pub fn video_thumbnail(path: &Path, side: u32) -> Result<(Arc<RenderImage>, VideoFacts)> {
    let asset = asset(path);
    let facts = facts(&asset).context("This video format is not supported.")?;
    // SAFETY: A generator for a live asset, used on this thread only.
    let image = unsafe {
        let generator =
            AVAssetImageGenerator::initWithAsset(AVAssetImageGenerator::alloc(), &asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(NSSize::new(side as f64, side as f64));
        let at = CMTime::with_seconds(facts.poster(), 600);
        generator
            .copyCGImageAtTime_actualTime_error(at, std::ptr::null_mut())
            .map_err(|e| anyhow!("No frame could be read: {}", e.localizedDescription()))?
    };
    let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    let picture = crate::bitmap::picture(w as u32, h as u32, |context| {
        let all = objc2_core_foundation::CGRect::new(
            objc2_core_foundation::CGPoint::new(0.0, 0.0),
            objc2_core_foundation::CGSize::new(w as f64, h as f64),
        );
        CGContext::draw_image(Some(context), all, Some(&image));
    })?;
    Ok((picture, facts))
}

struct Shown {
    view: NativeView,
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
}

pub struct VideoView {
    path: PathBuf,
    name: SharedString,
    shown: Option<Shown>,
    /// What plays a file AVFoundation refuses.
    web: Option<WebVideo>,
    refused: bool,
    facts: Option<VideoFacts>,
    failed: bool,
    frame: Frame,
    reserved: Vec<fn(&NativeView)>,
    wait: Option<Task<()>>,
    wait_web: Option<()>,
    /// Shown until the video is first played or sought.
    poster: Option<Arc<RenderImage>>,
    started: bool,
    muted: bool,
    ticking: Option<Task<()>>,
}

fn reserve<A: Action>(view: &NativeView) {
    view.reserve_action::<A>();
}

impl VideoView {
    /// `path` must outlive the view; see [`crate::TempMedia`]. `name` is what
    /// the file is called when it is opened in another app.
    pub fn new(path: impl Into<PathBuf>, name: impl Into<SharedString>) -> Self {
        Self {
            path: path.into(),
            name: name.into(),
            shown: None,
            web: None,
            refused: false,
            facts: None,
            failed: false,
            frame: Frame::default(),
            reserved: Vec::new(),
            wait: None,
            wait_web: None,
            poster: None,
            started: false,
            muted: false,
            ticking: None,
        }
    }

    pub fn set_frame(&mut self, frame: Frame) {
        self.frame = frame;
    }

    pub fn reserve_action<A: Action>(&mut self) {
        self.reserved.push(reserve::<A>);
        if let Some(view) = self.view() {
            reserve::<A>(view);
        }
    }

    /// Set once the video is ready to play.
    pub fn facts(&self) -> Option<VideoFacts> {
        self.facts
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    fn view(&self) -> Option<&NativeView> {
        self.shown
            .as_ref()
            .map(|s| &s.view)
            .or_else(|| self.web.as_ref().map(|w| &w.view))
    }

    pub fn playing(&self) -> bool {
        if let Some(web) = &self.web {
            return web.playing.get();
        }
        // SAFETY: A live player on the main thread.
        self.shown
            .as_ref()
            .is_some_and(|s| unsafe { s.player.rate() } != 0.0)
    }

    /// Where playback is and how long the video runs, in seconds.
    pub fn position(&self) -> (f64, f64) {
        let length = self.facts.map_or(0.0, |f| f.seconds);
        // The frame shown before playing is not a place reached.
        if !self.started {
            return (0.0, length);
        }
        let now = match (&self.web, &self.shown) {
            (Some(web), _) => web.now.get(),
            // SAFETY: A live player on the main thread.
            (None, Some(shown)) => unsafe { shown.player.currentTime().seconds() },
            _ => 0.0,
        };
        (if now.is_finite() { now.max(0.0) } else { 0.0 }, length)
    }

    /// Moves to a fraction of the length.
    pub fn seek(&mut self, fraction: f64, cx: &mut Context<Self>) {
        let at = fraction.clamp(0.0, 1.0) * self.position().1;
        self.started = true;
        self.jump(at);
        cx.notify();
    }

    fn jump(&self, at: f64) {
        if let Some(web) = &self.web {
            web.now.set(at);
            web.web
                .eval(&format!("document.querySelector('video').currentTime={at}"));
        } else if let Some(shown) = &self.shown {
            // SAFETY: A live player on the main thread.
            unsafe {
                shown.player.seekToTime_toleranceBefore_toleranceAfter(
                    CMTime::with_seconds(at, 600),
                    kCMTimeZero,
                    kCMTimeZero,
                );
            }
        }
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.muted = muted;
        if let Some(web) = &self.web {
            web.web
                .eval(&format!("document.querySelector('video').muted={muted}"));
        } else if let Some(shown) = &self.shown {
            // SAFETY: A live player on the main thread.
            unsafe { shown.player.setMuted(muted) };
        }
        cx.notify();
    }

    pub fn toggle(&mut self) {
        self.started = true;
        let (now, length) = self.position();
        let playing = self.playing();
        // Playing a finished video starts it over.
        if !playing && length > 0.0 && now >= length - 0.05 {
            self.jump(0.0);
        }
        if let Some(web) = &self.web {
            web.view_toggle();
            return;
        }
        if let Some(shown) = &self.shown {
            // SAFETY: A live player on the main thread.
            unsafe {
                if playing {
                    shown.player.pause();
                } else {
                    shown.player.play();
                }
            }
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<Shown> {
        let mtm = MainThreadMarker::new().ok_or_else(|| anyhow!("Not on the main thread."))?;
        let asset = asset(&self.path);
        let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1., 1.));
        // SAFETY: New objects configured on the main thread. The view is in no
        // hierarchy, and only GPUI places it.
        let shown = unsafe {
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            player.setAllowsExternalPlayback(false);
            let native = AVPlayerView::initWithFrame(AVPlayerView::alloc(mtm), frame);
            native.setPlayer(Some(&player));
            native.setControlsStyle(AVPlayerViewControlsStyle::None);
            let view = NativeView::new(std::ptr::NonNull::from(&*native).cast(), window, cx)?;
            for reserve in &self.reserved {
                reserve(&view);
            }
            Shown { view, player, item }
        };
        if let Some(facts) = self.facts {
            // SAFETY: A live player on the main thread.
            unsafe {
                shown.player.seekToTime_toleranceBefore_toleranceAfter(
                    CMTime::with_seconds(facts.poster(), 600),
                    kCMTimeZero,
                    kCMTimeZero,
                );
            }
        }
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move { video_thumbnail(&path, POSTER_SIDE) })
                .await;
            if let Ok((picture, _)) = made {
                this.update(cx, |this, cx| {
                    this.poster = Some(picture);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        self.wait = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let done = this.update(cx, |this, cx| this.check(&asset, cx));
                if done.unwrap_or(true) {
                    break;
                }
            }
        }));
        Ok(shown)
    }

    /// Whether the player has said yes or no.
    fn check(&mut self, asset: &AVURLAsset, cx: &mut Context<Self>) -> bool {
        let Some(shown) = &self.shown else {
            return true;
        };
        // SAFETY: A live item and player on the main thread.
        let status = unsafe { shown.item.status() };
        if status == AVPlayerItemStatus::Unknown {
            return false;
        }
        if status != AVPlayerItemStatus::ReadyToPlay || facts(asset).is_none() {
            (self.refused, self.shown, self.facts) = (true, None, None);
        }
        cx.notify();
        true
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        // SAFETY: A live player, dropped with its view on the main thread.
        unsafe { self.player.pause() };
    }
}

/// The longer side of the frame shown before playing.
const POSTER_SIDE: u32 = 1280;

/// Redraws while the video plays or has just stopped.
fn tick(cx: &mut Context<VideoView>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut was = false;
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let alive = this.update(cx, |this, cx| {
                let playing = this.playing();
                if playing || was {
                    cx.notify();
                }
                was = playing;
            });
            if alive.is_err() {
                break;
            }
        }
    })
}

/// The largest file handed to the web view, which holds all of it in memory.
const WEB_LIMIT: u64 = 64 << 20;

/// How long the web view has to show a first frame.
const WEB_WAIT: Duration = Duration::from_secs(8);

struct WebVideo {
    view: NativeView,
    web: Rc<Web>,
    playing: Rc<Cell<bool>>,
    sought: Cell<bool>,
    now: Cell<f64>,
}

impl WebVideo {
    fn view_toggle(&self) {
        let script = "{const v=document.querySelector('video'); v.paused ? v.play() : v.pause();}";
        self.web.eval(script);
        self.playing.set(!self.playing.get());
    }
}

/// The type WebKit is told, by the container the name says.
fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("webm") || e.eq_ignore_ascii_case("mkv") => "video/webm",
        _ => "video/mp4",
    }
}

fn encoded(path: &Path) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > WEB_LIMIT {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let data = NSData::with_bytes(&bytes);
    Some(
        data.base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty())
            .to_string(),
    )
}

impl VideoView {
    /// Hands a file AVFoundation refused to WebKit, which reads WebM.
    fn try_web(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let handle = window.window_handle();
        self.wait = Some(cx.spawn(async move |this, cx| {
            let made = async {
                let mtm = MainThreadMarker::new()?;
                web::rules(mtm).await.ok()?.ok()?;
                let html = cx
                    .background_executor()
                    .spawn(async move { Some(video_document(mime(&path), &encoded(&path)?)) })
                    .await?;
                handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.create_web(mtm, &html, window, cx))
                            .ok()
                            .flatten()
                    })
                    .ok()
                    .flatten()
            }
            .await;
            let started = std::time::Instant::now();
            let Some((web, playing)) = made else {
                this.update(cx, |this, cx| this.give_up(cx)).ok();
                return;
            };
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let (tx, rx) = oneshot::channel();
                let tx = Cell::new(Some(tx));
                web.query(PROBE, move |answer| {
                    if let Some(tx) = tx.take() {
                        tx.send(answer).ok();
                    }
                });
                // A page whose process has gone may never answer.
                let limit = cx.background_executor().timer(Duration::from_secs(1));
                let answer = match select(rx, limit).await {
                    Either::Left((Ok(answer), _)) => answer,
                    _ => String::new(),
                };
                let late = started.elapsed() > WEB_WAIT;
                let done = this.update(cx, |this, cx| this.probed(&answer, late, &playing, cx));
                if done.unwrap_or(true) {
                    break;
                }
            }
        }));
    }

    fn create_web(
        &mut self,
        mtm: MainThreadMarker,
        html: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Rc<Web>, Rc<Cell<bool>>)> {
        let web = Rc::new(Web::new(mtm, false, Rc::new(|_| {})).ok()?);
        // SAFETY: A new `NSView` in no hierarchy, which only GPUI places.
        let view = unsafe { NativeView::new(web.view(), window, cx) }.ok()?;
        for reserve in &self.reserved {
            reserve(&view);
        }
        view.set_background(gpui::black(), cx);
        web.load(html);
        let playing = Rc::new(Cell::new(false));
        self.web = Some(WebVideo {
            view,
            web: web.clone(),
            playing: playing.clone(),
            sought: Cell::new(false),
            now: Cell::new(0.0),
        });
        cx.notify();
        Some((web, playing))
    }

    /// `false` to ask again. Once the video is up this keeps following whether
    /// it plays.
    fn probed(
        &mut self,
        answer: &str,
        late: bool,
        playing: &Cell<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        let values: Vec<f64> = answer
            .split(',')
            .map(|v| v.parse().unwrap_or(f64::NAN))
            .collect();
        let [error, ready, width, height, seconds, paused, now] = values[..] else {
            if late && self.facts.is_none() {
                self.give_up(cx);
                return true;
            }
            return false;
        };
        let shows = ready >= 2.0 && width > 0.0 && height > 0.0;
        if error > 0.0 || (self.facts.is_none() && late && !shows) {
            self.give_up(cx);
            return true;
        }
        playing.set(paused == 0.0);
        if let Some(web) = &self.web
            && now.is_finite()
        {
            web.now.set(now);
        }
        // A frame may only be decoded once one is asked for.
        if ready >= 1.0
            && self.facts.is_none()
            && let Some(web) = &self.web
            && !web.sought.replace(true)
        {
            let at = if seconds.is_finite() {
                (seconds * 0.1).clamp(0.1, 3.0)
            } else {
                0.1
            };
            web.web
                .eval(&format!("document.querySelector('video').currentTime={at}"));
        }
        if self.facts.is_none() && shows {
            let facts = VideoFacts {
                width: width as u32,
                height: height as u32,
                seconds: if seconds.is_finite() { seconds } else { 0.0 },
            };
            self.facts = Some(facts);
            cx.notify();
        }
        false
    }

    fn give_up(&mut self, cx: &mut Context<Self>) {
        (self.failed, self.web, self.facts) = (true, None, None);
        cx.notify();
    }

    /// Gives the file to whichever app the system opens it with. The copy is
    /// left behind, since that app may read it after this view has gone.
    fn open_elsewhere(&self, cx: &mut App) {
        match copy_to_open(&self.path, &self.name) {
            Ok(copy) => cx.open_with_system(&copy),
            Err(_) => cx.open_with_system(&self.path),
        }
    }

    #[cfg(feature = "gate")]
    pub fn by_web(&self) -> bool {
        self.web.is_some()
    }

    /// The process of the web view that plays the file, or 0.
    #[cfg(feature = "gate")]
    pub fn web_pid(&self) -> i32 {
        self.web.as_ref().map_or(0, |w| w.web.pid())
    }

    /// Runs a script in the web view that plays the file, if one does.
    #[cfg(feature = "gate")]
    pub fn query(&self, script: &str, done: impl Fn(String) + 'static) {
        match &self.web {
            Some(web) => web.web.query(script, done),
            None => done("no web view".into()),
        }
    }
}

const PROBE: &str = "(()=>{const v=document.querySelector('video'); return v ? \
    [v.error?v.error.code:0, v.readyState, v.videoWidth, v.videoHeight, v.duration, \
    +v.paused, v.currentTime].join(',') : ''})()";

fn copy_to_open(path: &Path, name: &str) -> std::io::Result<PathBuf> {
    let name = Path::new(name)
        .file_name()
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    let folder = path.with_extension("open");
    std::fs::create_dir_all(&folder)?;
    let copy = folder.join(name);
    std::fs::copy(path, &copy)?;
    Ok(copy)
}

impl Focusable for VideoView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.view() {
            Some(view) => view.focus_handle(cx),
            None => cx.focus_handle(),
        }
    }
}

impl Render for VideoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shown.is_none() && !self.refused && !self.failed {
            // A file AVFoundation finds nothing to decode in never reaches it.
            self.facts = facts(&asset(&self.path));
            match self.facts.map(|_| self.create(window, cx)) {
                Some(Ok(shown)) => self.shown = Some(shown),
                _ => (self.refused, self.facts) = (true, None),
            }
        }
        if self.refused && !self.failed && self.web.is_none() && self.wait_web.is_none() {
            self.wait_web = Some(());
            self.try_web(window, cx);
        }
        let t = cx.theme();
        if self.failed {
            return div()
                .flex()
                .flex_col()
                .items_start()
                .gap(u(12.0))
                .p(u(20.0))
                .text_size(u(13.0))
                .text_color(t.muted)
                .child("This video cannot be played here.")
                .child(
                    div()
                        .id("open-video")
                        .debug_selector(|| "attachments.open_video".into())
                        .px(u(12.0))
                        .py(u(6.0))
                        .rounded(u(8.0))
                        .border_1()
                        .border_color(t.hair)
                        .text_color(t.text)
                        .cursor_pointer()
                        .child("Open in default app")
                        .on_click(cx.listener(|this, _, _, cx| this.open_elsewhere(cx))),
                );
        }
        if self.ticking.is_none() {
            self.ticking = Some(tick(cx));
        }
        match (&self.poster, self.view()) {
            (Some(poster), _) if !self.started && self.web.is_none() => div().size_full().child(
                img(ImageSource::Render(poster.clone()))
                    .size_full()
                    .rounded(self.frame.radii.top_left)
                    .object_fit(ObjectFit::Contain),
            ),
            (_, Some(view)) => div().relative().size_full().child(framed(view, self.frame)),
            _ => div().size_full().bg(gpui::black()),
        }
    }
}
